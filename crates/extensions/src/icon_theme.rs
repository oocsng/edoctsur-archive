use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use edoctsur_theme::{Rgba, ThemeKind};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    Glyph {
        font_family: String,
        ch: char,
        color: Option<Rgba>,
        size: Option<String>,
    },
    Image(PathBuf),
}

type IconMap = HashMap<String, Icon>;

/// A parsed VS Code file icon theme, already specialised for one `ThemeKind`.
#[derive(Debug, Default)]
pub struct IconTheme {
    fonts: Vec<PathBuf>,
    hides_arrows: bool,
    file: Option<Icon>,
    folder: Option<Icon>,
    folder_expanded: Option<Icon>,
    root_folder: Option<Icon>,
    root_folder_expanded: Option<Icon>,
    file_names: IconMap,
    file_extensions: IconMap,
    language_ids: IconMap,
    folder_names: IconMap,
    folder_names_expanded: IconMap,
    root_folder_names: IconMap,
    root_folder_names_expanded: IconMap,
}

struct Resolver<'a> {
    base: &'a Path,
    defs: &'a serde_json::Map<String, Value>,
    /// (id, font file, size)
    fonts: Vec<(String, Option<String>)>,
}

impl Resolver<'_> {
    fn icon(&self, id: &str) -> Option<Icon> {
        let def = self.defs.get(id)?;
        if let Some(p) = def.get("iconPath").and_then(Value::as_str) {
            return Some(Icon::Image(self.base.join(p)));
        }
        let ch = def.get("fontCharacter").and_then(Value::as_str)?;
        let ch = match ch.strip_prefix('\\') {
            Some(hex) => char::from_u32(u32::from_str_radix(hex, 16).ok()?)?,
            None => ch.chars().next()?,
        };
        let font_id = def.get("fontId").and_then(Value::as_str);
        let (family, font_size) = match font_id {
            Some(id) => self.fonts.iter().find(|(f, _)| f == id)?,
            None => self.fonts.first()?,
        };
        Some(Icon::Glyph {
            font_family: family.clone(),
            ch,
            color: def.get("fontColor").and_then(Value::as_str).and_then(Rgba::parse),
            size: def
                .get("fontSize")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| font_size.clone()),
        })
    }

    fn single(&self, doc: &Value, key: &str, slot: &mut Option<Icon>) {
        if let Some(id) = doc.get(key).and_then(Value::as_str) {
            match self.icon(id) {
                Some(icon) => *slot = Some(icon),
                None => eprintln!("icon theme: `{key}` uses unknown icon definition `{id}`"),
            }
        }
    }

    fn map(&self, doc: &Value, key: &str, slot: &mut IconMap) {
        let Some(entries) = doc.get(key).and_then(Value::as_object) else { return };
        for (name, id) in entries {
            match id.as_str().and_then(|id| self.icon(id)) {
                Some(icon) => {
                    slot.insert(name.to_lowercase(), icon);
                }
                None => eprintln!("icon theme: `{key}.{name}` uses an unknown icon definition"),
            }
        }
    }

    /// Applies the base document or one of its `light` / `highContrast` sections over `theme`.
    fn apply(&self, doc: &Value, theme: &mut IconTheme) {
        self.single(doc, "file", &mut theme.file);
        self.single(doc, "folder", &mut theme.folder);
        self.single(doc, "folderExpanded", &mut theme.folder_expanded);
        self.single(doc, "rootFolder", &mut theme.root_folder);
        self.single(doc, "rootFolderExpanded", &mut theme.root_folder_expanded);
        self.map(doc, "fileNames", &mut theme.file_names);
        self.map(doc, "fileExtensions", &mut theme.file_extensions);
        self.map(doc, "languageIds", &mut theme.language_ids);
        self.map(doc, "folderNames", &mut theme.folder_names);
        self.map(doc, "folderNamesExpanded", &mut theme.folder_names_expanded);
        self.map(doc, "rootFolderNames", &mut theme.root_folder_names);
        self.map(doc, "rootFolderNamesExpanded", &mut theme.root_folder_names_expanded);
    }
}

impl IconTheme {
    /// Parses the icon theme JSON(C) at `path`. `kind` selects the `light` / `highContrast`
    /// sections that override the base definitions. Bad entries are skipped with a warning.
    pub fn load(path: &Path, kind: ThemeKind) -> anyhow::Result<IconTheme> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let doc: Value = jsonc_parser::parse_to_serde_value(&text, &Default::default())
            .with_context(|| format!("parsing {}", path.display()))?;
        if !doc.is_object() {
            bail!("{}: icon theme must be a JSON object", path.display());
        }
        let base = path.parent().unwrap_or(Path::new(""));

        let mut theme = IconTheme::default();
        let mut font_ids = Vec::new();
        for font in doc.get("fonts").and_then(Value::as_array).into_iter().flatten() {
            let Some(id) = font.get("id").and_then(Value::as_str) else { continue };
            let Some(src) = font.pointer("/src/0/path").and_then(Value::as_str) else { continue };
            theme.fonts.push(base.join(src));
            font_ids.push((id.to_owned(), font.get("size").and_then(Value::as_str).map(str::to_owned)));
        }
        theme.hides_arrows = doc.get("hidesExplorerArrows").and_then(Value::as_bool).unwrap_or(false);

        let empty = serde_json::Map::new();
        let defs = doc.get("iconDefinitions").and_then(Value::as_object).unwrap_or(&empty);
        let resolver = Resolver { base, defs, fonts: font_ids };
        resolver.apply(&doc, &mut theme);
        if matches!(kind, ThemeKind::Light | ThemeKind::HcLight)
            && let Some(section) = doc.get("light")
        {
            resolver.apply(section, &mut theme);
        }
        if matches!(kind, ThemeKind::HcDark | ThemeKind::HcLight)
            && let Some(section) = doc.get("highContrast")
        {
            resolver.apply(section, &mut theme);
        }
        Ok(theme)
    }

    pub fn fonts(&self) -> &[PathBuf] {
        &self.fonts
    }

    /// Precedence: file name, then extensions (longest compound first), then language id, then `file`.
    pub fn file_icon(&self, file_name: &str, language_id: &str) -> Option<Icon> {
        let name = file_name.to_lowercase();
        if let Some(icon) = self.file_names.get(&name) {
            return Some(icon.clone());
        }
        // "x.d.ts" tries "d.ts" then "ts".
        for (i, _) in name.match_indices('.') {
            if let Some(icon) = self.file_extensions.get(&name[i + 1..]) {
                return Some(icon.clone());
            }
        }
        self.language_ids.get(&language_id.to_lowercase()).or(self.file.as_ref()).cloned()
    }

    pub fn folder_icon(&self, name: &str, expanded: bool, root: bool) -> Option<Icon> {
        let name = name.to_lowercase();
        let pick = |names: &IconMap, names_expanded: &IconMap, plain: &Option<Icon>, plain_expanded: &Option<Icon>| {
            if expanded { names_expanded.get(&name).or(plain_expanded.as_ref()) } else { names.get(&name).or(plain.as_ref()) }.cloned()
        };
        if root {
            let found = pick(&self.root_folder_names, &self.root_folder_names_expanded, &self.root_folder, &self.root_folder_expanded);
            if found.is_some() {
                return found;
            }
        }
        pick(&self.folder_names, &self.folder_names_expanded, &self.folder, &self.folder_expanded)
    }

    pub fn hides_explorer_arrows(&self) -> bool {
        self.hides_arrows
    }

    /// VS Code's `hasFileIcons`: the theme gives files any icon.
    pub fn has_file_icons(&self) -> bool {
        self.file.is_some() || !(self.file_names.is_empty() && self.file_extensions.is_empty() && self.language_ids.is_empty())
    }

    /// VS Code's `hasFolderIcons`: the theme gives folders any icon.
    pub fn has_folder_icons(&self) -> bool {
        [&self.folder, &self.folder_expanded, &self.root_folder, &self.root_folder_expanded].iter().any(|i| i.is_some())
            || [&self.folder_names, &self.folder_names_expanded, &self.root_folder_names, &self.root_folder_names_expanded].iter().any(|m| !m.is_empty())
    }
}
