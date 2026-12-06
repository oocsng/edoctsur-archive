//! File icons from the chosen icon theme (`workbench.iconTheme`), for the explorer and the tabs.
use crate::icons::glyph;
use crate::scale::ui_scale;
use edoctsur_extensions::{Contributions, Icon, IconTheme, LanguageRegistry};
use edoctsur_theme::ThemeKind;
use gpui::{AnyElement, App, Global, Hsla, IntoElement, ParentElement, Styled, div, img, px, rgba};

/// Width and height of an icon slot, in px.
pub const ICON_SLOT: f32 = 16.0;
/// VS Code's default icon theme, used when the chosen one is unknown or broken.
const DEFAULT_THEME: &str = "vs-seti";
/// What a font size in percent is relative to: the 13 px UI text.
const TEXT_SIZE: f32 = 13.0;

pub struct FileIcons {
    theme: Option<IconTheme>,
    languages: LanguageRegistry,
}

impl Global for FileIcons {}

impl FileIcons {
    /// Loads the icon theme called `name` (an id from an extension's `iconThemes`). An unknown or broken
    /// theme falls back to VS Code's default (Seti), with a warning. `None` gives no icons.
    pub fn load(contribs: &Contributions, name: Option<&str>, kind: ThemeKind) -> FileIcons {
        let languages = LanguageRegistry::new(&contribs.languages);
        let theme = name.and_then(|name| {
            Self::theme(contribs, name, kind).or_else(|| {
                eprintln!("edoctsur: using the default icon theme {DEFAULT_THEME:?} instead");
                (name != DEFAULT_THEME).then(|| Self::theme(contribs, DEFAULT_THEME, kind)).flatten()
            })
        });
        FileIcons { theme, languages }
    }

    fn theme(contribs: &Contributions, name: &str, kind: ThemeKind) -> Option<IconTheme> {
        let Some(c) = contribs.icon_themes.iter().find(|t| t.id == name) else {
            eprintln!("edoctsur: unknown workbench.iconTheme {name:?}");
            return None;
        };
        IconTheme::load(&c.path, kind).map_err(|e| eprintln!("edoctsur: can't load icon theme {name:?} ({}): {e:#}", c.path.display())).ok()
    }

    /// Font files the theme draws with; register them with gpui before painting.
    pub fn fonts(&self) -> &[std::path::PathBuf] {
        self.theme.as_ref().map_or(&[], |t| t.fonts())
    }

    pub fn hides_explorer_arrows(&self) -> bool {
        self.theme.as_ref().is_some_and(|t| t.hides_explorer_arrows())
    }

    pub fn for_file(&self, file_name: &str) -> Option<Icon> {
        self.theme.as_ref()?.file_icon(file_name, self.languages.detect(file_name, ""))
    }

    pub fn for_folder(&self, name: &str, expanded: bool) -> Option<Icon> {
        self.theme.as_ref()?.folder_icon(name, expanded, false)
    }
}

/// True when the chosen theme asks for the explorer's chevrons to be left out.
pub fn hides_explorer_arrows(cx: &App) -> bool {
    cx.try_global::<FileIcons>().is_some_and(FileIcons::hides_explorer_arrows)
}

/// VS Code's `align-icons-and-twisties`: with file icons but no folder icons, a file's icon takes the place of the chevron.
pub fn aligns_icons_and_twisties(cx: &App) -> bool {
    cx.try_global::<FileIcons>().and_then(|f| f.theme.as_ref()).is_some_and(|t| t.has_file_icons() && !t.has_folder_icons())
}

/// The file's icon in a 16 px slot, or nothing when there is no theme or no match. `fg` paints glyphs the theme gives no colour.
pub fn file_icon(cx: &App, file_name: &str, fg: Hsla) -> Option<AnyElement> {
    render(cx.try_global::<FileIcons>()?.for_file(file_name)?, fg, ui_scale(cx))
}

pub fn folder_icon(cx: &App, name: &str, expanded: bool, fg: Hsla) -> Option<AnyElement> {
    render(cx.try_global::<FileIcons>()?.for_folder(name, expanded)?, fg, ui_scale(cx))
}

fn render(icon: Icon, fg: Hsla, s: f32) -> Option<AnyElement> {
    let slot_size = ICON_SLOT * s;
    let slot = div().w(px(slot_size)).h(px(slot_size)).flex_none().flex().items_center().justify_center();
    Some(match icon {
        // gpui::img draws SVG files in their own colours; gpui::svg() would paint a one-colour mask.
        Icon::Image(path) => slot.child(img(path).w(px(slot_size)).h(px(slot_size))).into_any_element(),
        Icon::Glyph { font_family, ch, color: c, size } => {
            let c = c.map_or(fg, |c| rgba(u32::from_be_bytes([c.r, c.g, c.b, c.a])).into());
            let px_size = size.as_deref().map_or(ICON_SLOT, font_px) * s;
            slot.child(glyph(font_family, Some(ch), px_size, c).flex_none()).into_any_element()
        }
    })
}

/// A theme font size: a percentage of the UI text, or px. Anything else draws at the slot size.
fn font_px(size: &str) -> f32 {
    let size = size.trim();
    if let Some(p) = size.strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()) {
        return TEXT_SIZE * p / 100.0;
    }
    size.strip_suffix("px").and_then(|n| n.trim().parse().ok()).unwrap_or(ICON_SLOT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled(name: Option<&str>) -> FileIcons {
        let (exts, _) = edoctsur_extensions::scan(&[(crate::resources::resources_dir().join("extensions"), true)]);
        FileIcons::load(&edoctsur_extensions::contributions(&exts), name, ThemeKind::Dark)
    }

    #[test]
    fn default_vs_seti_gives_rust_glyph_unknown_falls_back_and_no_theme_gives_nothing() {
        let seti = bundled(Some("vs-seti"));
        assert_eq!(seti.fonts().len(), 1);
        assert!(matches!(seti.for_file("main.rs"), Some(Icon::Glyph { ch: '\u{E082}', .. })));
        let none = bundled(None);
        assert!(none.fonts().is_empty() && none.for_file("main.rs").is_none());
        assert!(matches!(bundled(Some("no-such-theme")).for_file("main.rs"), Some(Icon::Glyph { ch: '\u{E082}', .. })));
    }

    #[test]
    fn seti_aligns_file_icons_with_twisties() {
        let t = bundled(Some("vs-seti")).theme.unwrap();
        assert!(t.has_file_icons() && !t.has_folder_icons());
    }

    #[test]
    fn font_sizes() {
        assert_eq!(font_px("150%"), 19.5);
        assert_eq!(font_px("20px"), 20.0);
        assert_eq!(font_px("1.2em"), ICON_SLOT);
    }
}
