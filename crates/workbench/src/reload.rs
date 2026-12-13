//! Live settings: polls the user's settings file and system text scale, applying what changed to the running editor.
use crate::app::{ContributionsGlobal, UserSettingsJson, install_icons, load_theme};
use crate::colors::ThemeGlobal;
use crate::editor_view::{EditorFont, Syntax, SyntaxGlobal};
use crate::keymap::Keymap;
use crate::scale::{UiScale, system_scale, ui_scale};
use crate::settings::{
    EditorFontSettings, Reloaded, Settings, parse_workbench_settings, reload, user_keybindings_path,
    user_settings_path,
};
use edoctsur_extensions::Contributions;
use gpui::{App, px};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_secs(1);

/// Modified time and length; `None` for no file, so a file appearing or disappearing is a change too.
fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    std::fs::metadata(path).ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
}

/// Re-reads the settings file, keybindings file and Windows TextScaleFactor whenever any changes and applies the difference.
/// `current` is what the startup code loaded.
pub fn watch(cx: &mut App, mut current: Settings) {
    let path = user_settings_path();
    let kb_path = user_keybindings_path();
    let mut last_scale = ui_scale(cx);
    cx.spawn(async move |cx| {
        let mut last = path.as_deref().and_then(stamp);
        let mut last_kb = kb_path.as_deref().and_then(stamp);
        let mut last_ws_path: Option<std::path::PathBuf> = None;
        let mut last_ws_stamp: Option<(SystemTime, u64)> = None;
        loop {
            cx.background_executor().timer(POLL).await;
            let scale_now = system_scale();
            let scale_changed = scale_now != last_scale;
            if scale_changed {
                last_scale = scale_now;
            }
            let now = path.as_deref().and_then(stamp);
            let file_changed = now != last;
            let kb_now = kb_path.as_deref().and_then(stamp);
            let kb_changed = kb_now != last_kb;
            let ws_path = cx.update(|cx| {
                cx.try_global::<crate::exthost::ExtHostGlobal>()
                    .and_then(|g| g.0.read(cx).folder().map(|f| f.join(".vscode").join("settings.json")))
            });
            let ws_now = ws_path.as_deref().and_then(stamp);
            let ws_changed = ws_path != last_ws_path || ws_now != last_ws_stamp;
            if ws_changed {
                last_ws_path = ws_path;
                last_ws_stamp = ws_now;
            }
            let next_policy = cx
                .update(|cx| cx.try_global::<crate::policy::PolicySourceGlobal>().map(|g| g.0.clone()))
                .map(|src| crate::policy::PolicyValues::load(src.as_ref()));
            let policy_changed = next_policy.as_ref().is_some_and(|next| {
                cx.update(|cx| cx.try_global::<crate::policy::PolicyValues>() != Some(next))
            });
            if !scale_changed && !file_changed && !kb_changed && !ws_changed && !policy_changed {
                continue;
            }
            let mut reloaded = None;
            let mut reloaded_user_json: Option<serde_json::Map<String, serde_json::Value>> = None;
            if file_changed {
                last = now;
                if let Some(p) = &path {
                    match std::fs::read_to_string(p) {
                        Ok(t) => {
                            let r = reload(Some(&t), &current);
                            if r.warning.is_none() {
                                reloaded_user_json = Some(
                                    crate::settings::parse_settings_json(&t)
                                        .as_object()
                                        .cloned()
                                        .unwrap_or_default(),
                                );
                            }
                            reloaded = Some(r);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            reloaded = Some(reload(None, &current));
                            reloaded_user_json = Some(serde_json::Map::new());
                        }
                        Err(e) => eprintln!("edoctsur: can't read {}: {e}", p.display()),
                    }
                }
            }
            // `Some(None)` when the keybindings file is gone.
            let mut keys_text: Option<Option<String>> = None;
            if kb_changed {
                last_kb = kb_now;
                if let Some(p) = &kb_path {
                    match std::fs::read_to_string(p) {
                        Ok(t) => keys_text = Some(Some(t)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => keys_text = Some(None),
                        Err(e) => eprintln!("edoctsur: can't read {}: {e}", p.display()),
                    }
                }
            }
            if let Some(r) = &reloaded {
                if let Some(w) = &r.warning
                    && let Some(p) = &path
                {
                    eprintln!("edoctsur: keeping the current settings, ignoring {}: {w}", p.display());
                }
                current = r.settings.clone();
            }
            let font_settings = current.font.clone();
            cx.update(|cx| {
                // Read each time: installing or disabling an extension changes them.
                let contribs = cx
                    .try_global::<ContributionsGlobal>()
                    .map(|g| g.0.clone())
                    .unwrap_or_default();
                if scale_changed {
                    apply_scale(cx, scale_now, &font_settings);
                }
                if let Some(r) = &reloaded {
                    apply(cx, &contribs, r);
                }
                if policy_changed
                    && let Some(next_policy) = next_policy
                {
                    let old_policy = cx.try_global::<crate::policy::PolicyValues>().cloned().unwrap_or_default();
                    let allowed_changed = old_policy.get("extensions.allowed") != next_policy.get("extensions.allowed");
                    let updates_changed = ["extensions.autoUpdate", "extensions.autoUpdateDelay"]
                        .iter()
                        .any(|k| old_policy.get(k) != next_policy.get(k));
                    cx.set_global(next_policy);
                    if allowed_changed {
                        crate::extensions::apply_change(cx);
                    }
                    if updates_changed {
                        crate::extensions::check_for_updates(cx);
                    }
                    if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>().map(|g| g.0.clone()) {
                        eh.update(cx, |svc, cx| svc.notify_configuration_changed(cx));
                    }
                }
                if let Some(user_json) = reloaded_user_json {
                    let updates_changed = cx.try_global::<UserSettingsJson>().is_some_and(|old| {
                        ["extensions.autoUpdate", "extensions.autoCheckUpdates"]
                            .iter()
                            .any(|key| old.0.get(*key) != user_json.get(*key))
                    });
                    let allowed_changed = cx
                        .try_global::<UserSettingsJson>()
                        .is_some_and(|old| old.0.get("extensions.allowed") != user_json.get("extensions.allowed"));
                    let val = serde_json::Value::Object(user_json.clone());
                    let next_term = crate::settings::terminal_settings_from_json(&val);
                    let profiles_changed = cx
                        .try_global::<crate::settings::TerminalSettings>()
                        .is_none_or(|prev| {
                            prev.default_profile != next_term.default_profile
                                || prev.profiles != next_term.profiles
                                || prev.use_wsl_profiles != next_term.use_wsl_profiles
                        });
                    if profiles_changed && next_term.use_wsl_profiles {
                        // Code-OSS `terminalProfileService.ts:96-105`: refresh profiles on config change.
                        edoctsur_terminal::refresh_wsl_distros();
                    }
                    cx.set_global(next_term);
                    cx.set_global(UserSettingsJson(user_json));
                    if allowed_changed {
                        crate::extensions::apply_change(cx);
                    }
                    if updates_changed {
                        crate::extensions::check_for_updates(cx);
                    }
                    let next_syntax = cx
                        .try_global::<SyntaxGlobal>()
                        .map(|s| s.0.with_theme_and_settings(&cx.global::<ThemeGlobal>().0, &val));
                    if let Some(s) = next_syntax {
                        cx.set_global(SyntaxGlobal(Arc::new(s)));
                    }
                    if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>().map(|g| g.0.clone()) {
                        eh.update(cx, |svc, cx| svc.notify_configuration_changed(cx));
                    }
                } else if ws_changed
                    && let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>().map(|g| g.0.clone())
                {
                    eh.update(cx, |svc, cx| svc.notify_configuration_changed(cx));
                }
                if let Some(text) = keys_text {
                    let current_keymap = cx.try_global::<Keymap>().cloned().unwrap_or_default();
                    let commands: Vec<&str> = contribs.commands.iter().map(|c| c.command.as_str()).collect();
                    let (keymap, warnings) = crate::keybindings::reload_with_commands(text.as_deref(), &current_keymap, &commands);
                    for w in warnings {
                        eprintln!("edoctsur: keybindings.json: {w}");
                    }
                    cx.set_global(keymap);
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}

/// Reapplies the themes, icons, grammars, languages and keybindings after extensions changed.
pub(crate) fn apply_contributions(cx: &mut App) {
    let Some(contribs) = cx.try_global::<ContributionsGlobal>().map(|g| g.0.clone()) else {
        return;
    };
    let user = cx
        .try_global::<UserSettingsJson>()
        .map(|u| serde_json::Value::Object(u.0.clone()))
        .unwrap_or(serde_json::Value::Null);
    // The settings file is left as it is: a theme that is gone falls back to the default.
    let wb = parse_workbench_settings(&user.to_string()).unwrap_or_default();
    let theme = load_theme(&contribs.themes, &wb.color_theme);
    install_icons(cx, &contribs, wb.icon_theme.as_deref(), theme.kind);
    cx.set_global(SyntaxGlobal(Arc::new(Syntax::new_with_settings(&contribs, &theme, &user))));
    cx.set_global(ThemeGlobal(theme));
    let bindings = crate::keybindings::from_contributions(&contribs.keybindings);
    let commands: Vec<&str> = contribs.commands.iter().map(|c| c.command.as_str()).collect();
    cx.set_global(crate::keybindings::load_user_keymap_with_extensions(bindings, &commands));
    cx.refresh_windows();
}

/// Updates the UI scale global, re-resolves the editor font at the new scale, updates each window's rem size, and refreshes.
pub(crate) fn apply_scale(cx: &mut App, scale: f32, font: &EditorFontSettings) {
    cx.set_global(UiScale(scale));
    cx.set_global(EditorFont::resolve(font, &cx.text_system().all_font_names(), scale));
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.set_rem_size(px(16.0 * scale)));
    }
    cx.refresh_windows();
}

/// Rebuilds the globals behind what `r` says changed. Open editors observe `SyntaxGlobal` and `EditorFont` and update themselves.
pub(crate) fn apply(cx: &mut App, contribs: &Contributions, r: &Reloaded) {
    let wb = &r.settings.workbench;
    if r.theme {
        let theme = load_theme(&contribs.themes, &wb.color_theme);
        let user_val = cx
            .try_global::<UserSettingsJson>()
            .map(|u| serde_json::Value::Object(u.0.clone()))
            .unwrap_or(serde_json::Value::Null);
        let syntax = cx
            .try_global::<SyntaxGlobal>()
            .map(|s| s.0.with_theme_and_settings(&theme, &user_val));
        if let Some(s) = syntax {
            cx.set_global(SyntaxGlobal(Arc::new(s)));
        }
        cx.set_global(ThemeGlobal(theme));
    }
    if r.icons {
        install_icons(cx, contribs, wb.icon_theme.as_deref(), cx.global::<ThemeGlobal>().0.kind);
    }
    if r.font {
        cx.set_global(EditorFont::resolve(&r.settings.font, &cx.text_system().all_font_names(), ui_scale(cx)));
    }
    cx.refresh_windows();
}
