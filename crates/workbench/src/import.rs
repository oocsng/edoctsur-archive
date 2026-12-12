//! Settings/keybindings/snippets/extensions importer commands, picker, first-run offer and report.
use crate::app::{ContributionsGlobal, UserFile, Workbench};
use crate::json_edit::{Seg, detect_format, set_property};
use crate::notifications::Severity;
use crate::quick_input::{QuickAction, QuickItem};
use edoctsur_import::{
    ExtAction, Found, Import, ReportKind, ReportLine, Source, classify, detect, http_get, install_meta,
    installed, latest, parse_jsonc, read_vscode, read_zed,
};
use gpui::{AppContext, Context, Window};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

const CMD_IMPORT_PICKER: &str = "edoctsur.importSettings";
const CMD_SKIP_FIRST_RUN: &str = "edoctsur.importSettings.skip";

pub(crate) type FetchFn = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

#[derive(Default)]
pub(crate) struct ImportState {
    pub(crate) running: bool,
    pub(crate) task: Option<gpui::Task<()>>,
    #[cfg(test)]
    pub(crate) sources_override: Option<Vec<Found>>,
    #[cfg(test)]
    pub(crate) extensions_dir_override: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) fetch_override: Option<FetchFn>,
}

fn source_command_id(source: Source) -> &'static str {
    match source {
        Source::VsCode => "edoctsur.importSettings.vscode",
        Source::VsCodium => "edoctsur.importSettings.vscodium",
        Source::Cursor => "edoctsur.importSettings.cursor",
        Source::Windsurf => "edoctsur.importSettings.windsurf",
        Source::CodeOss => "edoctsur.importSettings.codeOss",
        Source::Zed => "edoctsur.importSettings.zed",
    }
}

fn command_to_source(id: &str) -> Option<Source> {
    match id {
        "edoctsur.importSettings.vscode" => Some(Source::VsCode),
        "edoctsur.importSettings.vscodium" => Some(Source::VsCodium),
        "edoctsur.importSettings.cursor" => Some(Source::Cursor),
        "edoctsur.importSettings.windsurf" => Some(Source::Windsurf),
        "edoctsur.importSettings.codeOss" => Some(Source::CodeOss),
        "edoctsur.importSettings.zed" => Some(Source::Zed),
        _ => None,
    }
}

fn same_keybinding(a: &Value, b: &Value) -> bool {
    fn field<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
        v.get(k).filter(|x| !x.is_null())
    }
    field(a, "key") == field(b, "key")
        && field(a, "command") == field(b, "command")
        && field(a, "when") == field(b, "when")
        && field(a, "args") == field(b, "args")
}

fn format_report(source: Source, lines: &[ReportLine], any_extension_installed: bool) -> String {
    let mut out = format!("# Import from {}\n", source.name());
    let sections = [
        (ReportKind::Imported, "Imported"),
        (ReportKind::Skipped, "Skipped"),
        (ReportKind::NotAvailable, "Not available"),
        (ReportKind::Failed, "Failed"),
    ];
    for (kind, heading) in sections {
        let matching: Vec<&ReportLine> = lines.iter().filter(|l| l.kind == kind).collect();
        if matching.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {heading}\n\n"));
        for line in matching {
            if line.note.is_empty() {
                out.push_str(&format!("- {}\n", line.item));
            } else {
                out.push_str(&format!("- {}: {}\n", line.item, line.note));
            }
        }
    }
    if any_extension_installed {
        out.push_str("\nRestart edoctsur to load newly installed extensions.\n");
    }
    out
}

impl Workbench {
    fn detect_import_sources(&self) -> Vec<Found> {
        #[cfg(test)]
        if let Some(sources) = &self.import.sources_override {
            return sources.clone();
        }
        detect(&|k| std::env::var(k).ok(), &|p| p.exists())
    }

    fn import_extensions_dir(&self) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(dir) = &self.import.extensions_dir_override {
            return Some(dir.clone());
        }
        edoctsur_extensions::user_extensions_dir()
    }

    fn import_fetch_fn(&self) -> FetchFn {
        #[cfg(test)]
        if let Some(f) = &self.import.fetch_override {
            return f.clone();
        }
        Arc::new(http_get)
    }

    pub(crate) fn run_import_command(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if id == CMD_IMPORT_PICKER {
            self.open_import_picker(false, window, cx);
            return true;
        }
        if id == CMD_SKIP_FIRST_RUN {
            if let Some(dir) = self.user_dir() {
                let _ = std::fs::create_dir_all(&dir);
            }
            return true;
        }
        if let Some(source) = command_to_source(id) {
            self.import_from_source(source, window, cx);
            return true;
        }
        false
    }

    /// Offers to import settings on first run when the edoctsur User folder does not yet exist
    /// and at least one supported editor is detected.
    pub(crate) fn maybe_offer_first_run_import(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = self.user_dir() else { return };
        if dir.exists() {
            return;
        }
        self.open_import_picker(true, window, cx);
    }

    fn open_import_picker(&mut self, first_run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.import.running {
            self.notify(Severity::Info, "An import is already running.", Vec::new(), window, cx);
            return;
        }
        let found = self.detect_import_sources();
        if found.is_empty() {
            if !first_run {
                self.notify(
                    Severity::Info,
                    "No editors to import from were found.",
                    Vec::new(),
                    window,
                    cx,
                );
            }
            return;
        }

        let mut items: Vec<QuickItem> = found
            .into_iter()
            .map(|f| QuickItem {
                label: f.source.name().to_string(),
                label_hits: Vec::new(),
                description: Some(f.user_dir.display().to_string()),
                description_hits: Vec::new(),
                keybinding: None,
                icon: None,
                action: QuickAction::Run(source_command_id(f.source)),
                separator: None,
            })
            .collect();

        if first_run {
            items.push(QuickItem {
                label: "Don't Import".to_string(),
                label_hits: Vec::new(),
                description: None,
                description_hits: Vec::new(),
                keybinding: None,
                icon: None,
                action: QuickAction::Run(CMD_SKIP_FIRST_RUN),
                separator: None,
            });
            self.open_pick("Import settings from another editor?", items, window, cx);
        } else {
            self.open_pick("Select an editor to import settings from", items, window, cx);
        }
    }

    fn import_from_source(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        if self.import.running {
            self.notify(Severity::Info, "An import is already running.", Vec::new(), window, cx);
            return;
        }
        if let Some(dir) = self.user_dir() {
            let _ = std::fs::create_dir_all(&dir);
        }
        let Some(found) = self
            .detect_import_sources()
            .into_iter()
            .find(|f| f.source == source)
        else {
            self.notify(
                Severity::Info,
                format!("{} was not found.", source.name()),
                Vec::new(),
                window,
                cx,
            );
            return;
        };

        let import = match source {
            Source::Zed => {
                let known_themes: Vec<String> = cx
                    .try_global::<ContributionsGlobal>()
                    .map(|c| c.0.themes.iter().map(|t| t.label.clone()).collect())
                    .unwrap_or_default();
                read_zed(&found, &known_themes)
            }
            _ => read_vscode(&found),
        };
        self.apply_import(source, import, window, cx);
    }

    pub(crate) fn apply_import(
        &mut self,
        source: Source,
        import: Import,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.import.running {
            self.notify(Severity::Info, "An import is already running.", Vec::new(), window, cx);
            return;
        }
        if let Some(dir) = self.user_dir() {
            let _ = std::fs::create_dir_all(&dir);
        }

        let mut report = import.report;

        // 1. Settings: single edit_user_file_with call so there is one write and one undo step.
        if !import.settings.is_empty() {
            let settings = import.settings;
            let count = settings.len();
            match self.edit_user_file_with(
                UserFile::Settings,
                |current_text| {
                    let fmt = detect_format(current_text);
                    let mut out = current_text.to_string();
                    for (key, value) in &settings {
                        out = set_property(&out, &[Seg::Key(key)], Some(value), fmt)?;
                    }
                    Ok(out)
                },
                window,
                cx,
            ) {
                Ok(()) => report.push(ReportLine {
                    kind: ReportKind::Imported,
                    item: "settings.json".to_string(),
                    note: format!("{count} setting{}", if count == 1 { "" } else { "s" }),
                }),
                Err(err) => report.push(ReportLine {
                    kind: ReportKind::Failed,
                    item: "settings.json".to_string(),
                    note: err,
                }),
            }
        }

        // 2. Keybindings: single edit_user_file_with call appending non-duplicate entries.
        if !import.keybindings.is_empty() {
            let entries = import.keybindings;
            let mut added = 0usize;
            let mut skipped = 0usize;
            match self.edit_user_file_with(
                UserFile::Keybindings,
                |current_text| {
                    let parsed = parse_jsonc(current_text)?;
                    let mut existing = match parsed {
                        Value::Null => Vec::new(),
                        Value::Array(arr) => arr,
                        _ => return Err("expected array".to_string()),
                    };
                    let fmt = detect_format(current_text);
                    let mut out = current_text.to_string();
                    for entry in &entries {
                        if existing.iter().any(|e| same_keybinding(e, entry)) {
                            skipped += 1;
                            continue;
                        }
                        out = set_property(&out, &[Seg::Index(-1)], Some(entry), fmt)?;
                        existing.push(entry.clone());
                        added += 1;
                    }
                    Ok(out)
                },
                window,
                cx,
            ) {
                Ok(()) => {
                    if added > 0 {
                        report.push(ReportLine {
                            kind: ReportKind::Imported,
                            item: "keybindings.json".to_string(),
                            note: format!("{added} keybinding{}", if added == 1 { "" } else { "s" }),
                        });
                    }
                    if skipped > 0 {
                        report.push(ReportLine {
                            kind: ReportKind::Skipped,
                            item: "keybindings.json".to_string(),
                            note: format!("{skipped} already present"),
                        });
                    }
                }
                Err(err) => report.push(ReportLine {
                    kind: ReportKind::Failed,
                    item: "keybindings.json".to_string(),
                    note: err,
                }),
            }
        }

        // 3. Snippets: copy into <user dir>/snippets/ without overwriting existing files.
        if !import.snippets.is_empty() {
            match self.user_dir() {
                None => report.push(ReportLine {
                    kind: ReportKind::Failed,
                    item: "snippets/".to_string(),
                    note: "Unable to resolve user configuration path.".to_string(),
                }),
                Some(user_dir) => {
                    let dest_dir = user_dir.join("snippets");
                    if let Err(e) = std::fs::create_dir_all(&dest_dir) {
                        report.push(ReportLine {
                            kind: ReportKind::Failed,
                            item: "snippets/".to_string(),
                            note: e.to_string(),
                        });
                    } else {
                        for src_path in &import.snippets {
                            let Some(file_name) = src_path.file_name() else { continue };
                            let name = file_name.to_string_lossy().into_owned();
                            let item = format!("snippets/{name}");
                            let dest_path = dest_dir.join(file_name);
                            if dest_path.exists() {
                                report.push(ReportLine {
                                    kind: ReportKind::Skipped,
                                    item,
                                    note: "Already exists.".to_string(),
                                });
                            } else {
                                match std::fs::read(src_path)
                                    .and_then(|bytes| std::fs::write(&dest_path, bytes))
                                {
                                    Ok(()) => report.push(ReportLine {
                                        kind: ReportKind::Imported,
                                        item,
                                        note: "Copied.".to_string(),
                                    }),
                                    Err(e) => report.push(ReportLine {
                                        kind: ReportKind::Failed,
                                        item,
                                        note: e.to_string(),
                                    }),
                                }
                            }
                        }
                    }
                }
            }
        }

        // 4. Extensions: classify, skip installed, and install the rest off the UI thread.
        let ext_dir = self.import_extensions_dir();
        let mut to_install = Vec::new();
        for id in import.extensions {
            match classify(&id) {
                ExtAction::Covered(builtin) => report.push(ReportLine {
                    kind: ReportKind::Skipped,
                    item: id,
                    note: format!("Built in ({builtin})."),
                }),
                ExtAction::MicrosoftOnly(Some(replacement)) => report.push(ReportLine {
                    kind: ReportKind::NotAvailable,
                    item: id,
                    note: format!("Microsoft-only; use {replacement}."),
                }),
                ExtAction::MicrosoftOnly(None) => report.push(ReportLine {
                    kind: ReportKind::NotAvailable,
                    item: id,
                    note: "Microsoft-only.".to_string(),
                }),
                ExtAction::Install => match &ext_dir {
                    None => report.push(ReportLine {
                        kind: ReportKind::Failed,
                        item: id,
                        note: "Unable to resolve extensions folder.".to_string(),
                    }),
                    Some(dir) if installed(dir, &id) => report.push(ReportLine {
                        kind: ReportKind::Skipped,
                        item: id,
                        note: "Already installed.".to_string(),
                    }),
                    Some(_) => to_install.push(id),
                },
            }
        }

        if to_install.is_empty() {
            self.open_import_report(source, &report, false, window, cx);
            return;
        }

        let ext_dir = ext_dir.expect("checked Some above");
        let fetch = self.import_fetch_fn();
        self.import.running = true;
        let task = cx.spawn_in(window, async move |this, cx| {
            let (ext_lines, any_installed) = cx
                .background_spawn(async move {
                    let mut lines = Vec::new();
                    let mut any_installed = false;
                    for id in to_install {
                        match latest(&id, false, &*fetch)
                            .and_then(|meta| install_meta(&meta, &ext_dir, &*fetch))
                            .map(|done| done.version)
                        {
                            Ok(ver) => {
                                any_installed = true;
                                lines.push(ReportLine {
                                    kind: ReportKind::Imported,
                                    item: id,
                                    note: format!("Installed v{ver} from Open VSX."),
                                });
                            }
                            Err(err) => {
                                let kind = if err == "Not found on Open VSX." {
                                    ReportKind::NotAvailable
                                } else {
                                    ReportKind::Failed
                                };
                                lines.push(ReportLine { kind, item: id, note: err });
                            }
                        }
                    }
                    (lines, any_installed)
                })
                .await;

            this.update_in(cx, |wb, window, cx| {
                report.extend(ext_lines);
                wb.import.running = false;
                wb.import.task = None;
                wb.open_import_report(source, &report, any_installed, window, cx);
            })
            .ok();
        });
        self.import.task = Some(task);
    }

    fn open_import_report(
        &mut self,
        source: Source,
        report: &[ReportLine],
        any_extension_installed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let md = format_report(source, report, any_extension_installed);
        self.open_untitled_text(&md, "markdown", window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use edoctsur_editor::Command;
    use edoctsur_text::{Position, Range};
    use edoctsur_theme::Theme;
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::{Map, json};
    use std::io::Write;
    use std::path::Path;
    use std::time::SystemTime;

    fn make_workbench(
        cx: &mut TestAppContext,
        user_dir: PathBuf,
        ext_dir: PathBuf,
        sources: Vec<Found>,
    ) -> (gpui::Entity<Workbench>, &mut VisualTestContext) {
        let theme = Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        wb.update(vcx, |wb, _| {
            wb.user_dir_override = Some(user_dir);
            wb.import.extensions_dir_override = Some(ext_dir);
            wb.import.sources_override = Some(sources);
        });
        (wb, vcx)
    }

    fn build_vsix(pkg_json: &str) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("extension/package.json", opts).unwrap();
            zw.write_all(pkg_json.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn active_editor_text(wb: &Workbench, cx: &gpui::App) -> String {
        let view = wb.area.active_view().expect("active text view");
        view.read(cx).state.buffer.text_in(Range {
            start: Position { line: 0, column: 0 },
            end: Position { line: u32::MAX, column: u32::MAX },
        })
    }

    fn snapshot_tree(root: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
        let mut out = Vec::new();
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>, SystemTime)>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
            entries.sort_by_key(|e| e.path());
            for e in entries {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    let bytes = std::fs::read(&p).unwrap();
                    let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
                    out.push((p, bytes, mtime));
                }
            }
        }
        walk(root, &mut out);
        out
    }

    #[gpui::test]
    fn picker_lists_found_sources(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let src_tmp = tempfile::tempdir().unwrap();
        let vscode_dir = src_tmp.path().join("Code").join("User");
        let zed_dir = src_tmp.path().join("Zed");
        let sources = vec![
            Found {
                source: Source::VsCode,
                user_dir: vscode_dir.clone(),
                extensions_dir: None,
            },
            Found {
                source: Source::Zed,
                user_dir: zed_dir.clone(),
                extensions_dir: None,
            },
        ];
        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), sources);
        wb.update_in(vcx, |wb, window, cx| {
            assert!(wb.run_command("edoctsur.importSettings", window, cx));
            let items = wb.quick_items();
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].label, "VS Code");
            assert_eq!(items[0].description.as_deref(), Some(vscode_dir.to_string_lossy().as_ref()));
            assert_eq!(items[0].action, QuickAction::Run("edoctsur.importSettings.vscode"));
            assert_eq!(items[1].label, "Zed");
            assert_eq!(items[1].description.as_deref(), Some(zed_dir.to_string_lossy().as_ref()));
            assert_eq!(items[1].action, QuickAction::Run("edoctsur.importSettings.zed"));
        });

        // With no found sources, shows info message and opens nothing.
        wb.update_in(vcx, |wb, window, cx| {
            wb.quick = None;
            wb.import.sources_override = Some(Vec::new());
            assert!(wb.run_command("edoctsur.importSettings", window, cx));
            assert!(wb.quick.is_none());
            assert!(
                wb.notifications
                    .items
                    .iter()
                    .any(|n| n.message == "No editors to import from were found."),
                "expected not-found notification, got {:?}",
                wb.notifications.items.iter().map(|n| &n.message).collect::<Vec<_>>()
            );
        });
    }

    #[gpui::test]
    fn settings_merge(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let settings_path = user_tmp.path().join("settings.json");
        std::fs::write(
            &settings_path,
            "{\n    // mine\n    \"editor.fontSize\": 12,\n    \"files.autoSave\": \"off\"\n}\n",
        )
        .unwrap();

        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);
        let mut settings = Map::new();
        settings.insert("editor.fontSize".into(), json!(15));
        settings.insert("editor.tabSize".into(), json!(2));
        let imp = Import { settings, ..Default::default() };

        wb.update_in(vcx, |wb, window, cx| {
            wb.apply_import(Source::VsCode, imp, window, cx);
        });

        let text = std::fs::read_to_string(&settings_path).unwrap();
        assert!(text.contains("// mine"), "comment should stay: {text}");
        let parsed = parse_jsonc(&text).unwrap();
        assert_eq!(parsed["editor.fontSize"], json!(15));
        assert_eq!(parsed["editor.tabSize"], json!(2));
        assert_eq!(parsed["files.autoSave"], json!("off"));
    }

    #[gpui::test]
    fn keybindings_append_without_duplicates(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);

        let make_imp = || Import {
            keybindings: vec![
                json!({"key": "ctrl+k ctrl+x", "command": "workbench.action.closeActiveEditor"}),
                json!({"key": "ctrl+shift+f", "command": "workbench.action.findInFiles", "when": "editorTextFocus"}),
            ],
            ..Default::default()
        };

        wb.update_in(vcx, |wb, window, cx| {
            wb.apply_import(Source::VsCode, make_imp(), window, cx);
            wb.apply_import(Source::VsCode, make_imp(), window, cx);
        });

        let kb_path = user_tmp.path().join("keybindings.json");
        let text = std::fs::read_to_string(&kb_path).unwrap();
        let parsed = parse_jsonc(&text).unwrap();
        let arr = parsed.as_array().expect("keybindings array");
        assert_eq!(arr.len(), 2, "duplicates should not be appended: {text}");
    }

    #[gpui::test]
    fn snippets_copied_not_overwritten(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let src_tmp = tempfile::tempdir().unwrap();

        let dest_snippets = user_tmp.path().join("snippets");
        std::fs::create_dir_all(&dest_snippets).unwrap();
        std::fs::write(dest_snippets.join("rust.json"), b"{\"mine\":true}").unwrap();

        let src_rust = src_tmp.path().join("rust.json");
        let src_all = src_tmp.path().join("all.code-snippets");
        std::fs::write(&src_rust, b"{\"theirs\":true}").unwrap();
        std::fs::write(&src_all, b"{\"global\":true}").unwrap();

        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);
        let imp = Import {
            snippets: vec![src_rust, src_all],
            ..Default::default()
        };

        wb.update_in(vcx, |wb, window, cx| {
            wb.apply_import(Source::VsCode, imp, window, cx);
            let report = active_editor_text(wb, cx);
            assert!(report.contains("## Skipped"), "expected Skipped section: {report}");
            assert!(report.contains("snippets/rust.json"), "expected skipped rust.json: {report}");
        });

        assert_eq!(std::fs::read(dest_snippets.join("rust.json")).unwrap(), b"{\"mine\":true}");
        assert_eq!(std::fs::read(dest_snippets.join("all.code-snippets")).unwrap(), b"{\"global\":true}");
    }

    #[gpui::test]
    fn dirty_keybindings_refused(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let kb_path = user_tmp.path().join("keybindings.json");
        std::fs::write(&kb_path, "[\n]\n").unwrap();

        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);
        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(kb_path.clone(), false, window, cx);
            let view = wb.area.active_view().unwrap().clone();
            view.update(cx, |v, _| v.state.exec(Command::Type("// unsaved\n".into())));
            let before = view.read(cx).state.buffer.text_in(Range {
                start: Position { line: 0, column: 0 },
                end: Position { line: u32::MAX, column: u32::MAX },
            });

            let imp = Import {
                keybindings: vec![json!({"key": "ctrl+b", "command": "workbench.action.toggleSidebarVisibility"})],
                ..Default::default()
            };
            wb.apply_import(Source::VsCode, imp, window, cx);

            let after = view.read(cx).state.buffer.text_in(Range {
                start: Position { line: 0, column: 0 },
                end: Position { line: u32::MAX, column: u32::MAX },
            });
            assert_eq!(before, after, "dirty keybindings buffer must stay unchanged");

            let report = active_editor_text(wb, cx);
            assert!(report.contains("## Failed"), "expected Failed section: {report}");
            assert!(
                report.contains(
                    "Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again."
                ),
                "expected B1 dirty keybindings error in report: {report}"
            );
        });
    }

    #[gpui::test]
    fn invalid_settings_not_written(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let settings_path = user_tmp.path().join("settings.json");
        let broken = b"{ broken json";
        std::fs::write(&settings_path, broken).unwrap();

        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);
        let mut settings = Map::new();
        settings.insert("editor.tabSize".into(), json!(2));
        let imp = Import { settings, ..Default::default() };

        wb.update_in(vcx, |wb, window, cx| {
            wb.apply_import(Source::VsCode, imp, window, cx);
            let report = active_editor_text(wb, cx);
            assert!(report.contains("## Failed"), "expected Failed section: {report}");
            assert!(report.contains("settings.json"), "expected settings.json in report: {report}");
        });

        assert_eq!(std::fs::read(&settings_path).unwrap(), broken);
    }

    #[gpui::test]
    fn source_untouched_after_import(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let src_tmp = tempfile::tempdir().unwrap();
        let src_user = src_tmp.path().join("Code").join("User");
        let src_snippets = src_user.join("snippets");
        let src_exts = src_tmp.path().join(".vscode").join("extensions");
        std::fs::create_dir_all(&src_snippets).unwrap();
        std::fs::create_dir_all(&src_exts).unwrap();
        std::fs::write(src_user.join("settings.json"), r#"{"editor.tabSize": 2}"#).unwrap();
        std::fs::write(
            src_user.join("keybindings.json"),
            r#"[{"key":"ctrl+b","command":"workbench.action.toggleSidebarVisibility"}]"#,
        )
        .unwrap();
        std::fs::write(src_snippets.join("rust.json"), r#"{"fn":{"prefix":"fn"}}"#).unwrap();
        std::fs::write(
            src_exts.join("extensions.json"),
            r#"[{"identifier":{"id":"acme.demo"},"relativeLocation":"acme.demo-1.0.0"}]"#,
        )
        .unwrap();

        let before = snapshot_tree(src_tmp.path());
        let found = Found {
            source: Source::VsCode,
            user_dir: src_user,
            extensions_dir: Some(src_exts),
        };
        let vsix = build_vsix(r#"{"name":"demo","publisher":"acme","version":"1.0.0"}"#);
        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![found]);
        wb.update(vcx, |wb, _| {
            wb.import.fetch_override = Some(Arc::new(move |url: &str| {
                if url.ends_with("/win32-x64") {
                    Err("HTTP 404".to_string())
                } else if url.ends_with("/acme/demo") {
                    Ok(serde_json::to_vec(&json!({
                        "version": "1.0.0",
                        "targetPlatform": "universal",
                        "files": { "download": "https://example.test/acme.demo.vsix" }
                    }))
                    .unwrap())
                } else if url == "https://example.test/acme.demo.vsix" {
                    Ok(vsix.clone())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            }));
        });

        wb.update_in(vcx, |wb, window, cx| {
            assert!(wb.run_command("edoctsur.importSettings.vscode", window, cx));
        });
        vcx.run_until_parked();

        assert!(installed(ext_tmp.path(), "acme.demo"));
        let after = snapshot_tree(src_tmp.path());
        assert_eq!(before, after, "source files must be byte-for-byte and mtime-for-mtime unchanged");
    }

    #[gpui::test]
    fn report_tab(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let vsix = build_vsix(r#"{"name":"demo","publisher":"acme","version":"2.0.0"}"#);
        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);
        wb.update(vcx, |wb, _| {
            wb.import.fetch_override = Some(Arc::new(move |url: &str| {
                if url.ends_with("/win32-x64") {
                    Err("HTTP 404".to_string())
                } else if url.ends_with("/acme/demo") {
                    Ok(serde_json::to_vec(&json!({
                        "version": "2.0.0",
                        "targetPlatform": "universal",
                        "files": { "download": "https://example.test/acme.demo.vsix" }
                    }))
                    .unwrap())
                } else if url == "https://example.test/acme.demo.vsix" {
                    Ok(vsix.clone())
                } else {
                    Err("HTTP 500".to_string())
                }
            }));
        });

        let imp = Import {
            extensions: vec![
                "acme.demo".into(),
                "rust-lang.rust-analyzer".into(),
                "ms-python.vscode-pylance".into(),
                "broken.ext".into(),
            ],
            report: vec![ReportLine {
                kind: ReportKind::Skipped,
                item: "profiles".into(),
                note: "Profiles other than the default profile are not imported.".into(),
            }],
            ..Default::default()
        };

        wb.update_in(vcx, |wb, window, cx| {
            wb.apply_import(Source::VsCode, imp, window, cx);
        });
        vcx.run_until_parked();

        wb.read_with(vcx, |wb, cx| {
            let view = wb.area.active_view().expect("report tab open");
            assert!(view.read(cx).path.is_none(), "report tab must be untitled");
            assert_eq!(view.read(cx).language_id(), "markdown");
            let text = active_editor_text(wb, cx);
            assert!(text.contains("# Import from VS Code"), "missing heading: {text}");
            assert!(text.contains("## Imported"), "missing Imported: {text}");
            assert!(text.contains("## Skipped"), "missing Skipped: {text}");
            assert!(text.contains("## Not available"), "missing Not available: {text}");
            assert!(text.contains("## Failed"), "missing Failed: {text}");
            assert_eq!(
                text.trim_end().lines().last(),
                Some("Restart edoctsur to load newly installed extensions."),
                "missing restart line: {text}"
            );
        });

        // Empty sections and restart line are omitted when nothing was installed.
        let md = format_report(
            Source::Zed,
            &[ReportLine {
                kind: ReportKind::Imported,
                item: "settings.json".into(),
                note: "1 setting".into(),
            }],
            false,
        );
        assert!(md.contains("# Import from Zed"));
        assert!(md.contains("## Imported"));
        assert!(!md.contains("## Skipped"));
        assert!(!md.contains("## Not available"));
        assert!(!md.contains("## Failed"));
        assert!(!md.contains("Restart edoctsur"));
    }

    #[gpui::test]
    fn first_run_offer(cx: &mut TestAppContext) {
        let root_tmp = tempfile::tempdir().unwrap();
        let user_dir = root_tmp.path().join("edoctsur").join("User");
        let ext_dir = root_tmp.path().join("extensions");
        let src_dir = root_tmp.path().join("Code").join("User");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("settings.json"), r#"{"editor.tabSize": 2}"#).unwrap();

        let found = vec![Found {
            source: Source::VsCode,
            user_dir: src_dir,
            extensions_dir: None,
        }];
        let (wb, vcx) = make_workbench(cx, user_dir.clone(), ext_dir, found);

        // No User folder yet: opens pick list with source + "Don't Import".
        wb.update_in(vcx, |wb, window, cx| {
            assert!(!user_dir.exists());
            wb.maybe_offer_first_run_import(window, cx);
            let labels: Vec<&str> = wb.quick_items().iter().map(|i| i.label.as_str()).collect();
            assert_eq!(labels, vec!["VS Code", "Don't Import"]);
            // Choosing "Don't Import" creates the User folder.
            wb.quick_accept(1, window, cx);
            assert!(user_dir.exists(), "Don't Import must create the User folder");
        });

        // Next start with User folder already there: asks nothing.
        wb.update_in(vcx, |wb, window, cx| {
            wb.quick = None;
            wb.maybe_offer_first_run_import(window, cx);
            assert!(wb.quick.is_none(), "must not ask when User folder exists");
        });
    }

    #[gpui::test]
    fn already_running_notifies(cx: &mut TestAppContext) {
        let user_tmp = tempfile::tempdir().unwrap();
        let ext_tmp = tempfile::tempdir().unwrap();
        let (wb, vcx) = make_workbench(cx, user_tmp.path().to_path_buf(), ext_tmp.path().to_path_buf(), vec![]);
        wb.update_in(vcx, |wb, window, cx| {
            wb.import.running = true;
            assert!(wb.run_command("edoctsur.importSettings", window, cx));
            assert!(wb.quick.is_none());
            assert!(
                wb.notifications
                    .items
                    .iter()
                    .any(|n| n.message == "An import is already running.")
            );
        });
    }
}
