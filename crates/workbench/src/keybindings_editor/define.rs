//! Keybinding file edits (`edit_ops`), define-keybinding widget state, and clipboard formatting.
use crate::json_edit::{Seg, detect_format, set_property};
use crate::keybinding_rows::{KeybindingRow, Source, user_settings_label};
use jsonc_parser::{ParseOptions, parse_to_serde_value};
use serde::Serialize;
use serde_json::{Map, Value};

pub(crate) const DEFINE_MESSAGE: &str = "Press desired key combination and then press ENTER.";

const JSONC_OPTIONS: ParseOptions = ParseOptions {
    allow_comments: true,
    allow_trailing_commas: true,
    allow_loose_object_property_names: false,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Define,
    Add,
    Remove,
    Reset,
    SetWhen,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DefineWidget {
    pub(crate) row: KeybindingRow,
    pub(crate) add: bool,
    pub(crate) keys: Vec<String>,
    pub(crate) existing: usize,
    /// The last chord is modifiers only ("ctrl-shift"); the next key replaces it.
    pub(crate) incomplete: bool,
    /// Modifiers held at the last change, to tell a press from a release.
    pub(crate) held: gpui::Modifiers,
}

impl DefineWidget {
    pub(crate) fn new(row: KeybindingRow, add: bool) -> Self {
        Self { row, add, keys: Vec::new(), existing: 0, incomplete: false, held: gpui::Modifiers::default() }
    }

    pub(crate) fn record_key(&mut self, key: String, incomplete: bool, rows: &[KeybindingRow]) {
        if self.incomplete {
            self.keys.pop();
        } else if self.keys.len() >= 2 {
            self.keys.clear();
        }
        self.keys.push(key);
        self.incomplete = incomplete;
        let combo = self.keys.join(" ");
        self.existing =
            if incomplete { 0 } else { rows.iter().filter(|r| r.keys.as_deref() == Some(combo.as_str())).count() };
    }

    /// The box text: every recorded chord, an unfinished one too ("ctrl+shift").
    pub(crate) fn label(&self) -> String {
        user_settings_label(&self.keys.join(" "))
    }

    /// shortcut: Enter on a modifier-only chord saves nothing (keybindings.json has no modifier-only keys); revisit if the parser accepts them.
    pub(crate) fn user_key(&self) -> Option<String> {
        (!self.keys.is_empty() && !self.incomplete).then(|| user_settings_label(&self.keys.join(" ")))
    }

    pub(crate) fn existing_message(&self) -> Option<String> {
        match self.existing {
            0 => None,
            1 => Some("1 existing command has this keybinding".to_string()),
            n => Some(format!("{n} existing commands have this keybinding")),
        }
    }
}

#[derive(Serialize)]
struct CopyEntry<'a> {
    key: String,
    command: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    when: Option<&'a str>,
}

/// Formats a row for the "Copy" action: `JSON.stringify({key, command, when?}, null, "  ")`.
pub(crate) fn format_copy_json(row: &KeybindingRow) -> String {
    let key = row.keys.as_deref().map(user_settings_label).unwrap_or_default();
    let when = row.when.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let entry = CopyEntry { key, command: &row.command, when };
    serde_json::to_string_pretty(&entry).expect("CopyEntry serialization cannot fail")
}

fn norm_when(w: Option<&str>) -> Option<&str> {
    w.map(str::trim).filter(|s| !s.is_empty())
}

fn entry_command(v: &Value) -> Option<&str> {
    v.as_object()?.get("command")?.as_str()
}

fn entry_key(v: &Value) -> Option<&str> {
    v.as_object()?.get("key")?.as_str()
}

fn entry_when(v: &Value) -> Option<&str> {
    norm_when(v.as_object()?.get("when")?.as_str())
}

fn key_matches(entry_raw: Option<&str>, target_user_key: Option<&str>) -> bool {
    match (entry_raw, target_user_key) {
        (Some(a), Some(b)) => a.trim().eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

fn make_entry(key: &str, command: &str, when: Option<&str>) -> Value {
    let mut map = Map::new();
    map.insert("key".to_string(), Value::String(key.to_string()));
    map.insert("command".to_string(), Value::String(command.to_string()));
    if let Some(w) = norm_when(when) {
        map.insert("when".to_string(), Value::String(w.to_string()));
    }
    Value::Object(map)
}

fn parse_entries(file_text: &str) -> Result<Vec<Value>, String> {
    let parsed = parse_to_serde_value(file_text, &JSONC_OPTIONS).map_err(|e| e.to_string())?;
    match parsed {
        None => Ok(Vec::new()),
        Some(Value::Array(arr)) => Ok(arr),
        Some(_) => Err("expected array".to_string()),
    }
}

fn find_user_entry(entries: &[Value], row: &KeybindingRow) -> Option<usize> {
    let row_when = norm_when(row.when.as_deref());
    let row_key = row.keys.as_deref().map(user_settings_label);
    // Prefer an exact match on command + key + when (important when multiple user bindings exist for one command).
    if let Some(rk) = row_key.as_deref()
        && let Some(idx) = entries.iter().position(|e| {
            entry_command(e) == Some(row.command.as_str())
                && entry_when(e) == row_when
                && key_matches(entry_key(e), Some(rk))
        })
    {
        return Some(idx);
    }
    entries
        .iter()
        .position(|e| entry_command(e) == Some(row.command.as_str()) && entry_when(e) == row_when)
}

fn has_removal_entry(entries: &[Value], remove_cmd: &str, old_key: &str, when: Option<&str>) -> bool {
    let target_when = norm_when(when);
    entries.iter().any(|e| {
        entry_command(e) == Some(remove_cmd)
            && key_matches(entry_key(e), Some(old_key))
            && entry_when(e) == target_when
    })
}

/// Pure text -> text edit of `keybindings.json` following Code-OSS `keybindingEditing` rules.
pub(crate) fn edit_ops(
    file_text: &str,
    row: &KeybindingRow,
    new_key: Option<&str>,
    new_when: Option<Option<&str>>,
    op: Op,
) -> Result<String, String> {
    let entries = parse_entries(file_text)?;
    let fmt = detect_format(file_text);
    let mut text = file_text.to_string();

    match op {
        Op::Define => {
            let key = new_key.ok_or_else(|| "missing key".to_string())?;
            let key_label = user_settings_label(key);
            let row_when = norm_when(row.when.as_deref());
            if let Some(idx) = find_user_entry(&entries, row) {
                text = set_property(
                    &text,
                    &[Seg::Index(idx as i64), Seg::Key("key")],
                    Some(&Value::String(key_label)),
                    fmt,
                )?;
            } else {
                let entry = make_entry(&key_label, &row.command, row_when);
                text = set_property(&text, &[Seg::Index(-1)], Some(&entry), fmt)?;
            }
            if row.source == Source::System
                && let Some(old_key) = row.keys.as_deref()
            {
                let old_label = user_settings_label(old_key);
                let remove_cmd = format!("-{}", row.command);
                if !has_removal_entry(&entries, &remove_cmd, &old_label, row_when) {
                    let rem = make_entry(&old_label, &remove_cmd, row_when);
                    text = set_property(&text, &[Seg::Index(-1)], Some(&rem), fmt)?;
                }
            }
        }
        Op::Add => {
            let key = new_key.ok_or_else(|| "missing key".to_string())?;
            let key_label = user_settings_label(key);
            let entry = make_entry(&key_label, &row.command, row.when.as_deref());
            text = set_property(&text, &[Seg::Index(-1)], Some(&entry), fmt)?;
        }
        Op::Remove => match row.source {
            Source::System => {
                if let Some(old_key) = row.keys.as_deref() {
                    let old_label = user_settings_label(old_key);
                    let remove_cmd = format!("-{}", row.command);
                    let row_when = norm_when(row.when.as_deref());
                    if !has_removal_entry(&entries, &remove_cmd, &old_label, row_when) {
                        let rem = make_entry(&old_label, &remove_cmd, row_when);
                        text = set_property(&text, &[Seg::Index(-1)], Some(&rem), fmt)?;
                    }
                }
            }
            Source::User => {
                if let Some(idx) = find_user_entry(&entries, row) {
                    text = set_property(&text, &[Seg::Index(idx as i64)], None, fmt)?;
                }
            }
        },
        Op::Reset => {
            if row.source != Source::User {
                return Ok(text);
            }
            let remove_cmd = format!("-{}", row.command);
            let user_idx = find_user_entry(&entries, row);
            let mut to_delete: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    if Some(i) == user_idx || entry_command(e) == Some(remove_cmd.as_str()) {
                        Some(i)
                    } else {
                        None
                    }
                })
                .collect();
            to_delete.sort_unstable();
            to_delete.dedup();
            for idx in to_delete.into_iter().rev() {
                text = set_property(&text, &[Seg::Index(idx as i64)], None, fmt)?;
            }
        }
        Op::SetWhen => {
            let target_when = norm_when(new_when.flatten());
            let row_when = norm_when(row.when.as_deref());
            if let Some(idx) = find_user_entry(&entries, row) {
                let val = target_when.map(|w| Value::String(w.to_string()));
                text = set_property(&text, &[Seg::Index(idx as i64), Seg::Key("when")], val.as_ref(), fmt)?;
            } else if let Some(old_key) = row.keys.as_deref() {
                let key_label = user_settings_label(old_key);
                let entry = make_entry(&key_label, &row.command, target_when);
                text = set_property(&text, &[Seg::Index(-1)], Some(&entry), fmt)?;
                if row.source == Source::System {
                    let remove_cmd = format!("-{}", row.command);
                    if !has_removal_entry(&entries, &remove_cmd, &key_label, row_when) {
                        let rem = make_entry(&key_label, &remove_cmd, row_when);
                        text = set_property(&text, &[Seg::Index(-1)], Some(&rem), fmt)?;
                    }
                }
            }
        }
    }

    Ok(text)
}
