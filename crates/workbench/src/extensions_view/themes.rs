//! "Set Color Theme" and "Set File Icon Theme" of a theme extension, previewed as Code-OSS does.
use super::installed_global;
use crate::app::{ContributionsGlobal, UserSettingsJson, Workbench};
use crate::quick_input::{QuickAction, QuickItem};
use gpui::{App, Context, Window};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Theming {
    Color,
    FileIcon,
}

impl Theming {
    pub(super) fn title(self) -> &'static str {
        match self {
            Theming::Color => "Set Color Theme",
            Theming::FileIcon => "Set File Icon Theme",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Theming::Color => "Select Color Theme",
            Theming::FileIcon => "Select File Icon Theme",
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Theming::Color => "workbench.colorTheme",
            Theming::FileIcon => "workbench.iconTheme",
        }
    }

    /// `(setting value, label, file)` of every contributed theme of this kind.
    fn all(self, cx: &App) -> Vec<(String, String, std::path::PathBuf)> {
        let Some(contribs) = cx.try_global::<ContributionsGlobal>().map(|g| &g.0) else { return Vec::new() };
        match self {
            Theming::Color => contribs.themes.iter().map(|t| (t.id.clone(), t.label.clone(), t.path.clone())).collect(),
            Theming::FileIcon => contribs.icon_themes.iter().map(|t| (t.id.clone(), t.label.clone(), t.path.clone())).collect(),
        }
    }
}

/// The themes of `kind` that extension `id` contributes, as `(setting value, label)`.
fn contributed(id: &str, kind: Theming, cx: &App) -> Vec<(String, String)> {
    let Some(installed) = installed_global(cx) else { return Vec::new() };
    let Some(dir) = installed.read(cx).all().iter().find(|e| e.id == id).map(|e| e.dir.clone()) else { return Vec::new() };
    kind.all(cx).into_iter().filter(|(_, _, path)| path.starts_with(&dir)).map(|(value, label, _)| (value, label)).collect()
}

/// The kinds of themes extension `id` contributes.
pub(super) fn kinds(id: &str, cx: &App) -> Vec<Theming> {
    [Theming::Color, Theming::FileIcon].into_iter().filter(|&kind| !contributed(id, kind, cx).is_empty()).collect()
}

fn user_settings(cx: &App) -> serde_json::Map<String, Value> {
    cx.try_global::<UserSettingsJson>().map(|u| u.0.clone()).unwrap_or_default()
}

fn show_with(settings: serde_json::Map<String, Value>, cx: &mut App) {
    cx.set_global(UserSettingsJson(settings));
    crate::reload::apply_contributions(cx);
}

impl Workbench {
    /// The quick pick of an extension's themes; the focused one is applied until it closes.
    pub(crate) fn pick_theme(&mut self, id: &str, kind: Theming, window: &mut Window, cx: &mut Context<Self>) {
        let user = Value::Object(user_settings(cx)).to_string();
        let settings = crate::settings::parse_workbench_settings(&user).unwrap_or_default();
        let current = match kind {
            Theming::Color => Some(settings.color_theme),
            Theming::FileIcon => settings.icon_theme,
        };
        let all = kind.all(cx);
        let now = current.as_ref().and_then(|c| all.iter().find(|(value, label, _)| value == c || label == c));
        let item = |value: Value, label: String, separator: Option<&'static str>| QuickItem {
            label,
            label_hits: Vec::new(),
            description: None,
            description_hits: Vec::new(),
            keybinding: None,
            icon: None,
            action: QuickAction::SetTheme { key: kind.setting(), value },
            separator: separator.map(Into::into),
        };
        let mut items: Vec<QuickItem> = contributed(id, kind, cx)
            .into_iter()
            .filter(|(value, _)| Some(value) != now.map(|(value, _, _)| value))
            .map(|(value, label)| item(value.into(), label, None))
            .collect();
        items.push(match now {
            Some((value, label, _)) => item(value.clone().into(), label.clone(), Some("current")),
            None => item(Value::Null, "None".into(), Some("current")),
        });
        self.open_pick(kind.placeholder(), items, window, cx);
        self.quick_notify_focus(cx);
    }

    pub(crate) fn preview_theme(&mut self, key: &str, value: &Value, cx: &mut Context<Self>) {
        let mut settings = user_settings(cx);
        self.extensions.before_preview.get_or_insert_with(|| settings.clone());
        settings.insert(key.to_string(), value.clone());
        show_with(settings, cx);
    }

    /// Puts back what a preview replaced.
    pub(crate) fn end_theme_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = self.extensions.before_preview.take() {
            show_with(settings, cx);
        }
    }

    pub(crate) fn accept_theme(&mut self, key: &str, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_theme(key, &value, cx);
        if self.write_setting(None, key, Some(&value), window, cx) {
            self.extensions.before_preview = None;
        } else {
            self.end_theme_preview(cx);
        }
    }
}
