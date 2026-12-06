//! Live settings: polls the user's settings file and applies what changed to the running editor.
use crate::app::{install_icons, load_theme};
use crate::colors::ThemeGlobal;
use crate::editor_view::{EditorFont, SyntaxGlobal};
use crate::settings::{Reloaded, Settings, reload, user_settings_path};
use edoctsur_extensions::Contributions;
use gpui::App;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_secs(1);

/// Modified time and length; `None` for no file, so a file appearing or disappearing is a change too.
fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    std::fs::metadata(path).ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
}

/// Re-reads the settings file whenever it changes (polled: no watcher crate is installed) and applies the difference.
/// `current` is what the startup code loaded.
pub fn watch(cx: &mut App, contribs: Contributions, mut current: Settings) {
    let Some(path) = user_settings_path() else { return };
    cx.spawn(async move |cx| {
        let mut last = stamp(&path);
        loop {
            cx.background_executor().timer(POLL).await;
            let now = stamp(&path);
            if now == last {
                continue;
            }
            last = now;
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => Some(t),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    eprintln!("edoctsur: can't read {}: {e}", path.display());
                    continue;
                }
            };
            let r = reload(text.as_deref(), &current);
            if let Some(w) = &r.warning {
                eprintln!("edoctsur: keeping the current settings, ignoring {}: {w}", path.display());
            }
            cx.update(|cx| apply(cx, &contribs, &r));
            current = r.settings;
        }
    })
    .detach();
}

/// Rebuilds the globals behind what `r` says changed. Open editors observe `SyntaxGlobal` and `EditorFont` and update themselves.
pub(crate) fn apply(cx: &mut App, contribs: &Contributions, r: &Reloaded) {
    let wb = &r.settings.workbench;
    if r.theme {
        let theme = load_theme(&contribs.themes, &wb.color_theme);
        let syntax = cx.try_global::<SyntaxGlobal>().map(|s| s.0.with_theme(&theme));
        if let Some(s) = syntax {
            cx.set_global(SyntaxGlobal(Arc::new(s)));
        }
        cx.set_global(ThemeGlobal(theme));
    }
    if r.icons {
        install_icons(cx, contribs, wb.icon_theme.as_deref(), cx.global::<ThemeGlobal>().0.kind);
    }
    if r.font {
        cx.set_global(EditorFont::resolve(&r.settings.font, &cx.text_system().all_font_names()));
    }
    cx.refresh_windows();
}
