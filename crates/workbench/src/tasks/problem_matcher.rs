//! Problem matchers and line collectors feeding the Problems panel.
//! Ported from Code-OSS:
//! - `src/vs/workbench/contrib/tasks/common/problemMatcher.ts:1515-2029`
//! - `src/vs/workbench/contrib/tasks/common/problemCollectors.ts`
//! - `extensions/typescript-language-features/package.json:3059-3126`

use crate::tasks::config::ProblemMatcherSpec;
use crate::tasks::variables::{VariableContext, substitute_variables};
use edoctsur_lsp::uri::{normalize, path_to_uri};
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position as LspPos, Range as LspRange, Uri};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub enum FileLocation {
    Absolute,
    Relative(PathBuf),
    AutoDetect(PathBuf),
}

#[derive(Clone, Debug)]
pub struct ProblemPattern {
    pub regexp: Regex,
    pub file: Option<usize>,
    pub location: Option<usize>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub end_line: Option<usize>,
    pub end_column: Option<usize>,
    pub severity: Option<usize>,
    pub code: Option<usize>,
    pub message: Option<usize>,
    pub loop_pattern: bool,
}

#[derive(Clone, Debug)]
pub struct BackgroundMatcher {
    pub active_on_start: bool,
    pub begins_pattern: Regex,
    pub ends_pattern: Regex,
}

#[derive(Clone, Debug)]
pub struct ProblemMatcher {
    pub owner: String,
    pub source: Option<String>,
    pub default_severity: DiagnosticSeverity,
    pub file_location: FileLocation,
    pub patterns: Vec<ProblemPattern>,
    pub background: Option<BackgroundMatcher>,
}

/// Strips ANSI CSI and OSC escape sequences from terminal output lines before matching.
pub fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI: ESC [ ... final byte 0x40..=0x7E
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC: ESC ] ... BEL or ST (ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
        } else if bytes[i] == b'\r' {
            i += 1;
        } else {
            let ch = line[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn compile_re(pat: &str) -> Option<Regex> {
    Regex::new(pat).ok()
}

/// Built-in named problem patterns (`problemMatcher.ts:1515-1627`, `typescript-language-features/package.json:3059-3070`).
pub fn builtin_pattern(name: &str) -> Option<Vec<ProblemPattern>> {
    let key = name.strip_prefix('$').unwrap_or(name);
    let one = |p: ProblemPattern| Some(vec![p]);
    match key {
        "msCompile" => one(ProblemPattern {
            regexp: compile_re(
                r"^\s*(?:\s*\d+>)?(\S.*?)(?:\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\))?\s*:\s+(?:(\S+)\s+)?((?:fatal +)?error|warning|info)\s+(\w+\d+)?\s*:\s*(.*)$",
            )?,
            file: Some(1),
            location: Some(2),
            line: None,
            column: None,
            end_line: None,
            end_column: None,
            severity: Some(4),
            code: Some(5),
            message: Some(6),
            loop_pattern: false,
        }),
        "gulp-tsc" => one(ProblemPattern {
            regexp: compile_re(r"^([^\s].*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(\d+)\s+(.*)$")?,
            file: Some(1),
            location: Some(2),
            line: None,
            column: None,
            end_line: None,
            end_column: None,
            severity: None,
            code: Some(3),
            message: Some(4),
            loop_pattern: false,
        }),
        "tsc" => one(ProblemPattern {
            regexp: compile_re(r"^([^\s].*)[\(:](\d+)[,:](\d+)(?:\):\s+|\s+-\s+)(error|warning|info)\s+TS(\d+)\s*:\s*(.*)$")?,
            file: Some(1),
            location: None,
            line: Some(2),
            column: Some(3),
            end_line: None,
            end_column: None,
            severity: Some(4),
            code: Some(5),
            message: Some(6),
            loop_pattern: false,
        }),
        "gcc" => one(ProblemPattern {
            regexp: compile_re(r"^(.*):(\d+):(\d+):\s+(warning|error|note):\s+(.*)$")?,
            file: Some(1),
            location: None,
            line: Some(2),
            column: Some(3),
            end_line: None,
            end_column: None,
            severity: Some(4),
            code: None,
            message: Some(5),
            loop_pattern: false,
        }),
        "cpp" => one(ProblemPattern {
            regexp: compile_re(r"^(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(error|warning|info)\s+(C\d+)\s*:\s*(.*)$")?,
            file: Some(1),
            location: Some(2),
            line: None,
            column: None,
            end_line: None,
            end_column: None,
            severity: Some(3),
            code: Some(4),
            message: Some(5),
            loop_pattern: false,
        }),
        "csc" => one(ProblemPattern {
            regexp: compile_re(r"^(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(error|warning|info)\s+(CS\d+)\s*:\s*(.*)$")?,
            file: Some(1),
            location: Some(2),
            line: None,
            column: None,
            end_line: None,
            end_column: None,
            severity: Some(3),
            code: Some(4),
            message: Some(5),
            loop_pattern: false,
        }),
        "vb" => one(ProblemPattern {
            regexp: compile_re(r"^(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(error|warning|info)\s+(BC\d+)\s*:\s*(.*)$")?,
            file: Some(1),
            location: Some(2),
            line: None,
            column: None,
            end_line: None,
            end_column: None,
            severity: Some(3),
            code: Some(4),
            message: Some(5),
            loop_pattern: false,
        }),
        "lessCompile" => one(ProblemPattern {
            regexp: compile_re(r"^\s*(.*) in file (.*) line no. (\d+)$")?,
            file: Some(2),
            location: None,
            line: Some(3),
            column: None,
            end_line: None,
            end_column: None,
            severity: None,
            code: None,
            message: Some(1),
            loop_pattern: false,
        }),
        "jshint" => one(ProblemPattern {
            regexp: compile_re(r"^(.*):\s+line\s+(\d+),\s+col\s+(\d+),\s(.+?)(?:\s+\((\w)(\d+)\))?$")?,
            file: Some(1),
            location: None,
            line: Some(2),
            column: Some(3),
            end_line: None,
            end_column: None,
            severity: Some(5),
            code: Some(6),
            message: Some(4),
            loop_pattern: false,
        }),
        "jshint-stylish" => Some(vec![
            ProblemPattern {
                regexp: compile_re(r"^(.+)$")?,
                file: Some(1),
                location: None,
                line: None,
                column: None,
                end_line: None,
                end_column: None,
                severity: None,
                code: None,
                message: None,
                loop_pattern: false,
            },
            ProblemPattern {
                regexp: compile_re(r"^\s+line\s+(\d+)\s+col\s+(\d+)\s+(.+?)(?:\s+\((\w)(\d+)\))?$")?,
                file: None,
                location: None,
                line: Some(1),
                column: Some(2),
                end_line: None,
                end_column: None,
                severity: Some(4),
                code: Some(5),
                message: Some(3),
                loop_pattern: true,
            },
        ]),
        "eslint-compact" => one(ProblemPattern {
            regexp: compile_re(r"^(.+):\sline\s(\d+),\scol\s(\d+),\s(Error|Warning|Info)\s-\s(.+)\s\((.+)\)$")?,
            file: Some(1),
            location: None,
            line: Some(2),
            column: Some(3),
            end_line: None,
            end_column: None,
            severity: Some(4),
            code: Some(6),
            message: Some(5),
            loop_pattern: false,
        }),
        "eslint-stylish" => Some(vec![
            ProblemPattern {
                regexp: compile_re(r"^((?:[a-zA-Z]:)*[./\\]+.*?)$")?,
                file: Some(1),
                location: None,
                line: None,
                column: None,
                end_line: None,
                end_column: None,
                severity: None,
                code: None,
                message: None,
                loop_pattern: false,
            },
            ProblemPattern {
                regexp: compile_re(r"^\s+(\d+):(\d+)\s+(error|warning|info)\s+(.+?)(?:\s\s+(.*))?$")?,
                file: None,
                location: None,
                line: Some(1),
                column: Some(2),
                end_line: None,
                end_column: None,
                severity: Some(3),
                code: Some(5),
                message: Some(4),
                loop_pattern: true,
            },
        ]),
        "go" => one(ProblemPattern {
            regexp: compile_re(r"^([^:]*: )?((.:)?[^:]*):(\d+)(:(\d+))?: (.*)$")?,
            file: Some(2),
            location: None,
            line: Some(4),
            column: Some(6),
            end_line: None,
            end_column: None,
            severity: None,
            code: None,
            message: Some(7),
            loop_pattern: false,
        }),
        _ => None,
    }
}

/// Built-in named problem matchers (`problemMatcher.ts:1943-2029`, `typescript-language-features/package.json:3071-3126`).
pub fn builtin_matcher(name: &str, ctx: &VariableContext) -> Option<ProblemMatcher> {
    let key = name.strip_prefix('$').unwrap_or(name);
    let ws = ctx
        .workspace_folder
        .clone()
        .or_else(|| ctx.cwd.clone())
        .unwrap_or_else(|| PathBuf::from("."));
    let cwd = ctx.cwd.clone().unwrap_or_else(|| ws.clone());

    match key {
        "msCompile" => Some(ProblemMatcher {
            owner: "msCompile".into(),
            source: Some("cpp".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Absolute,
            patterns: builtin_pattern("msCompile")?,
            background: None,
        }),
        "lessCompile" => Some(ProblemMatcher {
            owner: "lessCompile".into(),
            source: Some("less".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Absolute,
            patterns: builtin_pattern("lessCompile")?,
            background: None,
        }),
        "gulp-tsc" => Some(ProblemMatcher {
            owner: "typescript".into(),
            source: Some("ts".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Relative(ws),
            patterns: builtin_pattern("gulp-tsc")?,
            background: None,
        }),
        "tsc" => Some(ProblemMatcher {
            owner: "typescript".into(),
            source: Some("ts".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Relative(cwd),
            patterns: builtin_pattern("tsc")?,
            background: None,
        }),
        "tsc-watch" => Some(ProblemMatcher {
            owner: "typescript".into(),
            source: Some("ts".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Relative(cwd),
            patterns: builtin_pattern("tsc")?,
            background: Some(BackgroundMatcher {
                active_on_start: true,
                begins_pattern: compile_re(
                    r"^\s*(?:message TS6032:|\[?\D*.{1,2}[:.].{1,2}[:.].{1,2}\D*(?:\]| -)) (Starting compilation in watch mode|File change detected\. Starting incremental compilation)\.\.\.",
                )?,
                ends_pattern: compile_re(
                    r"^\s*(?:message TS6042:|\[?\D*.{1,2}[:.].{1,2}[:.].{1,2}\D*(?:\]| -)) (?:Compilation complete\.|Found \d+ errors?\.) Watching for file changes\.",
                )?,
            }),
        }),
        "tsgo-watch" => Some(ProblemMatcher {
            owner: "typescript".into(),
            source: Some("ts".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Relative(cwd),
            patterns: builtin_pattern("tsc")?,
            background: Some(BackgroundMatcher {
                active_on_start: true,
                begins_pattern: compile_re(r"^build starting at .*$")?,
                ends_pattern: compile_re(r"^build finished in .*$")?,
            }),
        }),
        "gcc" => Some(ProblemMatcher {
            owner: "cpp".into(),
            source: Some("gcc".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::AutoDetect(ws),
            patterns: builtin_pattern("gcc")?,
            background: None,
        }),
        "jshint" => Some(ProblemMatcher {
            owner: "jshint".into(),
            source: Some("jshint".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Absolute,
            patterns: builtin_pattern("jshint")?,
            background: None,
        }),
        "jshint-stylish" => Some(ProblemMatcher {
            owner: "jshint".into(),
            source: Some("jshint".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Absolute,
            patterns: builtin_pattern("jshint-stylish")?,
            background: None,
        }),
        "eslint-compact" => Some(ProblemMatcher {
            owner: "eslint".into(),
            source: Some("eslint".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::AutoDetect(ws),
            patterns: builtin_pattern("eslint-compact")?,
            background: None,
        }),
        "eslint-stylish" => Some(ProblemMatcher {
            owner: "eslint".into(),
            source: Some("eslint".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Absolute,
            patterns: builtin_pattern("eslint-stylish")?,
            background: None,
        }),
        "go" => Some(ProblemMatcher {
            owner: "go".into(),
            source: Some("go".into()),
            default_severity: DiagnosticSeverity::ERROR,
            file_location: FileLocation::Relative(ws),
            patterns: builtin_pattern("go")?,
            background: None,
        }),
        _ => None,
    }
}

/// Resolves a `ProblemMatcherSpec` (named `$...` or inline JSON) into a `ProblemMatcher`.
pub fn resolve_problem_matcher(spec: &ProblemMatcherSpec, ctx: &VariableContext) -> Option<ProblemMatcher> {
    match spec {
        ProblemMatcherSpec::Named(name) => builtin_matcher(name, ctx),
        ProblemMatcherSpec::Inline(val) => parse_inline_matcher(val, ctx),
    }
}

fn parse_severity(s: &str) -> Option<DiagnosticSeverity> {
    match s.trim().to_ascii_lowercase().as_str() {
        "error" | "fatal error" | "e" => Some(DiagnosticSeverity::ERROR),
        "warning" | "warn" | "w" => Some(DiagnosticSeverity::WARNING),
        "info" | "information" | "note" | "i" => Some(DiagnosticSeverity::INFORMATION),
        "hint" => Some(DiagnosticSeverity::HINT),
        _ => None,
    }
}

fn parse_file_location(v: &Value, ctx: &VariableContext) -> Option<FileLocation> {
    let ws = ctx
        .workspace_folder
        .clone()
        .or_else(|| ctx.cwd.clone())
        .unwrap_or_else(|| PathBuf::from("."));
    if let Some(s) = v.as_str() {
        return match s {
            "absolute" => Some(FileLocation::Absolute),
            "relative" => Some(FileLocation::Relative(ws)),
            "autoDetect" => Some(FileLocation::AutoDetect(ws)),
            _ => None,
        };
    }
    let arr = v.as_array()?;
    let kind = arr.first()?.as_str()?;
    let prefix = arr
        .get(1)
        .and_then(Value::as_str)
        .map(|p| PathBuf::from(substitute_variables(p, ctx)))
        .unwrap_or(ws);
    match kind {
        "relative" => Some(FileLocation::Relative(prefix)),
        "autoDetect" => Some(FileLocation::AutoDetect(prefix)),
        "absolute" => Some(FileLocation::Absolute),
        _ => None,
    }
}

fn parse_single_pattern(v: &Value) -> Option<ProblemPattern> {
    let obj = v.as_object()?;
    let regexp = compile_re(obj.get("regexp")?.as_str()?)?;
    let u = |k: &str| obj.get(k).and_then(Value::as_u64).map(|n| n as usize);
    Some(ProblemPattern {
        regexp,
        file: u("file"),
        location: u("location"),
        line: u("line"),
        column: u("column"),
        end_line: u("endLine"),
        end_column: u("endColumn"),
        severity: u("severity"),
        code: u("code"),
        message: u("message"),
        loop_pattern: obj.get("loop").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn parse_bg_pattern(v: &Value) -> Option<Regex> {
    if let Some(s) = v.as_str() {
        return compile_re(s);
    }
    v.as_object()?.get("regexp")?.as_str().and_then(compile_re)
}

fn parse_inline_matcher(val: &Value, ctx: &VariableContext) -> Option<ProblemMatcher> {
    let obj = val.as_object()?;
    let base = obj
        .get("base")
        .and_then(Value::as_str)
        .and_then(|b| builtin_matcher(b, ctx));

    let owner = obj
        .get("owner")
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| base.as_ref().map(|b| b.owner.clone()))
        .unwrap_or_else(|| "external".to_string());

    let source = obj
        .get("source")
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| base.as_ref().and_then(|b| b.source.clone()));

    let default_severity = obj
        .get("severity")
        .and_then(Value::as_str)
        .and_then(parse_severity)
        .or_else(|| base.as_ref().map(|b| b.default_severity))
        .unwrap_or(DiagnosticSeverity::ERROR);

    let file_location = obj
        .get("fileLocation")
        .and_then(|fl| parse_file_location(fl, ctx))
        .or_else(|| base.as_ref().map(|b| b.file_location.clone()))
        .unwrap_or_else(|| {
            FileLocation::Relative(
                ctx.workspace_folder
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(".")),
            )
        });

    let patterns = match obj.get("pattern") {
        Some(Value::String(name)) => builtin_pattern(name)?,
        Some(Value::Object(_)) => vec![parse_single_pattern(obj.get("pattern")?)?],
        Some(Value::Array(arr)) => arr.iter().filter_map(parse_single_pattern).collect(),
        _ => base.as_ref()?.patterns.clone(),
    };
    if patterns.is_empty() {
        return None;
    }

    let background = obj
        .get("background")
        .or_else(|| obj.get("watching"))
        .and_then(Value::as_object)
        .and_then(|bg| {
            let active_on_start = bg.get("activeOnStart").and_then(Value::as_bool).unwrap_or(false);
            let begins_pattern = bg.get("beginsPattern").and_then(parse_bg_pattern)?;
            let ends_pattern = bg.get("endsPattern").and_then(parse_bg_pattern)?;
            Some(BackgroundMatcher { active_on_start, begins_pattern, ends_pattern })
        })
        .or_else(|| base.as_ref().and_then(|b| b.background.clone()));

    Some(ProblemMatcher {
        owner,
        source,
        default_severity,
        file_location,
        patterns,
        background,
    })
}

/// Stateful per-matcher line processor (`problemCollectors.ts`).
#[derive(Clone, Debug)]
pub struct ProblemCollector {
    matcher: ProblemMatcher,
    /// Multi-line pattern state: current step index and accumulated fields.
    step: usize,
    pending_file: Option<String>,
    pending_line: Option<u32>,
    pending_col: Option<u32>,
    pending_end_line: Option<u32>,
    pending_end_col: Option<u32>,
    pending_severity: Option<DiagnosticSeverity>,
    pending_code: Option<String>,
    pending_message: Option<String>,
    /// Collected diagnostics for the current run / background cycle.
    diagnostics: HashMap<Uri, Vec<Diagnostic>>,
    background_active: bool,
    /// Partial line buffer for streaming raw terminal chunks.
    line_buf: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectorEvent {
    None,
    DiagnosticAdded,
    BackgroundBegan,
    BackgroundEnded,
}

impl ProblemCollector {
    pub fn new(matcher: ProblemMatcher) -> Self {
        let background_active = matcher.background.as_ref().is_some_and(|b| b.active_on_start);
        Self {
            matcher,
            step: 0,
            pending_file: None,
            pending_line: None,
            pending_col: None,
            pending_end_line: None,
            pending_end_col: None,
            pending_severity: None,
            pending_code: None,
            pending_message: None,
            diagnostics: HashMap::new(),
            background_active,
            line_buf: String::new(),
        }
    }

    pub fn owner(&self) -> &str {
        &self.matcher.owner
    }

    #[allow(clippy::mutable_key_type)]
    pub fn diagnostics(&self) -> &HashMap<Uri, Vec<Diagnostic>> {
        &self.diagnostics
    }

    pub fn is_background_active(&self) -> bool {
        self.background_active
    }

    /// Feeds raw PTY output bytes, splitting on `\n` (and ConPTY cursor-position CSI `H`/`f`/`E`).
    pub fn process_bytes(&mut self, bytes: &[u8]) -> bool {
        let text = String::from_utf8_lossy(bytes);
        let normalized = normalize_pty_newlines(&text);
        self.line_buf.push_str(&normalized);
        let mut changed = false;
        while let Some(pos) = self.line_buf.find('\n') {
            let line: String = self.line_buf.drain(..=pos).collect();
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if self.process_line(trimmed) != CollectorEvent::None {
                changed = true;
            }
        }
        changed
    }

    /// Flushes any trailing line without a newline (call when process exits).
    pub fn flush(&mut self) -> bool {
        if self.line_buf.is_empty() {
            return false;
        }
        let line = std::mem::take(&mut self.line_buf);
        self.process_line(line.trim_end_matches(['\r', '\n'])) != CollectorEvent::None
    }

    pub fn process_line(&mut self, raw_line: &str) -> CollectorEvent {
        let line = strip_ansi(raw_line);

        if let Some(bg) = &self.matcher.background {
            if bg.begins_pattern.is_match(&line) {
                self.background_active = true;
                self.diagnostics.clear();
                self.reset_pending();
                return CollectorEvent::BackgroundBegan;
            }
            if bg.ends_pattern.is_match(&line) {
                self.background_active = false;
                self.reset_pending();
                return CollectorEvent::BackgroundEnded;
            }
        }

        if self.matcher.patterns.len() == 1 {
            return self.match_single(&line);
        }
        self.match_multi(&line)
    }

    fn reset_pending(&mut self) {
        self.step = 0;
        self.pending_file = None;
        self.pending_line = None;
        self.pending_col = None;
        self.pending_end_line = None;
        self.pending_end_col = None;
        self.pending_severity = None;
        self.pending_code = None;
        self.pending_message = None;
    }

    fn match_single(&mut self, line: &str) -> CollectorEvent {
        let pat = self.matcher.patterns[0].clone();
        let Some(caps) = pat.regexp.captures(line) else {
            return CollectorEvent::None;
        };
        self.reset_pending();
        self.extract_caps(&pat, &caps);
        if self.emit_pending() {
            CollectorEvent::DiagnosticAdded
        } else {
            CollectorEvent::None
        }
    }

    fn match_multi(&mut self, line: &str) -> CollectorEvent {
        let last_idx = self.matcher.patterns.len() - 1;
        let current = self.matcher.patterns[self.step].clone();
        if let Some(caps) = current.regexp.captures(line) {
            self.extract_caps(&current, &caps);
            if self.step == last_idx {
                let added = self.emit_pending();
                if current.loop_pattern {
                    // Keep file from earlier pattern, clear per-item fields.
                    self.pending_line = None;
                    self.pending_col = None;
                    self.pending_end_line = None;
                    self.pending_end_col = None;
                    self.pending_severity = None;
                    self.pending_code = None;
                    self.pending_message = None;
                } else {
                    self.reset_pending();
                }
                return if added { CollectorEvent::DiagnosticAdded } else { CollectorEvent::None };
            } else {
                self.step += 1;
                return CollectorEvent::None;
            }
        }

        // Did not match current step: reset and try step 0.
        if self.step > 0 {
            self.reset_pending();
            let first = self.matcher.patterns[0].clone();
            if let Some(caps) = first.regexp.captures(line) {
                self.extract_caps(&first, &caps);
                self.step = 1;
            }
        }
        CollectorEvent::None
    }

    fn extract_caps(&mut self, pat: &ProblemPattern, caps: &regex::Captures<'_>) {
        let group = |idx: Option<usize>| -> Option<String> {
            idx.and_then(|i| caps.get(i)).map(|m| m.as_str().to_string())
        };
        if let Some(f) = group(pat.file) {
            self.pending_file = Some(f);
        }
        if let Some(loc) = group(pat.location) {
            let nums: Vec<u32> = loc.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            match nums.as_slice() {
                [l] => self.pending_line = Some(*l),
                [l, c] => {
                    self.pending_line = Some(*l);
                    self.pending_col = Some(*c);
                }
                [l, c, el, ec] => {
                    self.pending_line = Some(*l);
                    self.pending_col = Some(*c);
                    self.pending_end_line = Some(*el);
                    self.pending_end_col = Some(*ec);
                }
                _ => {}
            }
        }
        if let Some(l) = group(pat.line).and_then(|s| s.parse::<u32>().ok()) {
            self.pending_line = Some(l);
        }
        if let Some(c) = group(pat.column).and_then(|s| s.parse::<u32>().ok()) {
            self.pending_col = Some(c);
        }
        if let Some(el) = group(pat.end_line).and_then(|s| s.parse::<u32>().ok()) {
            self.pending_end_line = Some(el);
        }
        if let Some(ec) = group(pat.end_column).and_then(|s| s.parse::<u32>().ok()) {
            self.pending_end_col = Some(ec);
        }
        if let Some(sev) = group(pat.severity).and_then(|s| parse_severity(&s)) {
            self.pending_severity = Some(sev);
        }
        if let Some(code) = group(pat.code).filter(|s| !s.is_empty()) {
            self.pending_code = Some(code);
        }
        if let Some(msg) = group(pat.message) {
            self.pending_message = Some(msg);
        }
    }

    fn emit_pending(&mut self) -> bool {
        let (Some(file_str), Some(message)) = (self.pending_file.as_deref(), self.pending_message.clone()) else {
            return false;
        };
        let path = resolve_file_path(file_str.trim(), &self.matcher.file_location);
        let uri = normalize(&path_to_uri(&path));
        let start_line = self.pending_line.unwrap_or(1).saturating_sub(1);
        let start_col = self.pending_col.unwrap_or(1).saturating_sub(1);
        let end_line = self.pending_end_line.map(|l| l.saturating_sub(1)).unwrap_or(start_line);
        let end_col = self.pending_end_col.map(|c| c.saturating_sub(1)).unwrap_or(start_col);

        let diag = Diagnostic {
            range: LspRange::new(LspPos::new(start_line, start_col), LspPos::new(end_line, end_col)),
            severity: Some(self.pending_severity.unwrap_or(self.matcher.default_severity)),
            code: self.pending_code.clone().map(NumberOrString::String),
            source: self.matcher.source.clone(),
            message,
            ..Default::default()
        };
        self.diagnostics.entry(uri).or_default().push(diag);
        true
    }
}

/// Replaces ConPTY cursor-position CSI sequences (`H`/`f`/`E`) with `\n` so lines split cleanly.
fn normalize_pty_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let start = i;
            let mut j = i + 2;
            while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                j += 1;
            }
            if j < bytes.len() {
                let final_byte = bytes[j];
                if matches!(final_byte, b'H' | b'f' | b'E') {
                    out.push('\n');
                } else {
                    out.push_str(&input[start..=j]);
                }
                i = j + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn resolve_file_path(raw: &str, location: &FileLocation) -> PathBuf {
    let p = Path::new(raw);
    match location {
        FileLocation::Absolute => p.to_path_buf(),
        FileLocation::Relative(base) => {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                base.join(p)
            }
        }
        FileLocation::AutoDetect(base) => {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                let joined = base.join(p);
                if joined.exists() { joined } else { base.join(p) }
            }
        }
    }
}
