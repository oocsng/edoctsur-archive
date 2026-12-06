//! VS Code `language-configuration.json` parser and token-kind interface.
use anyhow::{Context, bail};
use edoctsur_text::{Position, StandardTokenType};
use onig::{Regex, RegexOptions, Region, SearchOptions, Syntax};
use serde_json::Value;

/// Coarse token classification supplied by the syntax cache (or a stub in tests).
pub trait TokenKinds {
    fn kind_at(&self, p: Position) -> StandardTokenType;

    /// Optional revision token for safe bracket-stack caching. Returning `Some(rev)` asserts that
    /// `kind_at` results are identical while `rev` is unchanged; `None` disables caching.
    fn revision(&self) -> Option<u64> {
        None
    }
}

/// Default `TokenKinds` implementation when no syntax tokenizer is attached.
pub struct NoKinds;

impl TokenKinds for NoKinds {
    fn kind_at(&self, _p: Position) -> StandardTokenType {
        StandardTokenType::Other
    }

    fn revision(&self) -> Option<u64> {
        Some(0)
    }
}

/// Compiled Oniguruma regex from a language configuration.
pub struct LangRegex {
    regex: Regex,
    pattern: String,
}

impl std::fmt::Debug for LangRegex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LangRegex").field(&self.pattern).finish()
    }
}

impl LangRegex {
    fn compile(field: &str, value: &Value) -> Option<Self> {
        let (pattern, flags) = match value {
            Value::String(s) => (s.as_str(), ""),
            Value::Object(map) => {
                let pat = map.get("pattern").and_then(Value::as_str)?;
                let fl = map.get("flags").and_then(Value::as_str).unwrap_or("");
                (pat, fl)
            }
            _ => return None,
        };
        let mut opts = RegexOptions::REGEX_OPTION_NONE;
        for ch in flags.chars() {
            match ch {
                'i' => opts |= RegexOptions::REGEX_OPTION_IGNORECASE,
                's' => opts |= RegexOptions::REGEX_OPTION_MULTILINE,
                _ => {}
            }
        }
        match Regex::with_options(pattern, opts, Syntax::default()) {
            Ok(regex) => Some(LangRegex { regex, pattern: pattern.to_string() }),
            Err(err) => {
                eprintln!("edoctsur: invalid regex in language configuration `{field}`: {}", err.description());
                None
            }
        }
    }

    pub fn is_match(&self, text: &str) -> bool {
        let mut region = Region::new();
        self.regex.search_with_options(text, 0, text.len(), SearchOptions::SEARCH_OPTION_NONE, Some(&mut region)).is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineComment {
    pub comment: String,
    pub no_indent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentRule {
    pub line_comment: Option<LineComment>,
    pub block_comment: Option<(String, String)>,
}

#[derive(Debug)]
pub struct AutoClosingPair {
    pub open: String,
    pub close: String,
    pub in_string: bool,
    pub in_comment: bool,
    pub in_regex: bool,
    pub before_text: Option<LangRegex>,
}

impl AutoClosingPair {
    pub fn is_allowed_in(&self, kind: StandardTokenType) -> bool {
        match kind {
            StandardTokenType::Other => true,
            StandardTokenType::Comment => self.in_comment,
            StandardTokenType::String => self.in_string,
            StandardTokenType::RegEx => self.in_regex,
        }
    }

    pub fn is_quote(&self) -> bool {
        self.open == self.close && self.open.len() == 1 && matches!(self.open.as_bytes()[0], b'\'' | b'"' | b'`')
    }
}

#[derive(Debug)]
pub struct IndentationRules {
    pub increase_indent_pattern: LangRegex,
    pub decrease_indent_pattern: LangRegex,
    pub indent_next_line_pattern: Option<LangRegex>,
    pub un_indented_line_pattern: Option<LangRegex>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentAction {
    None,
    Indent,
    IndentOutdent,
    Outdent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnterAction {
    pub indent: IndentAction,
    pub append_text: Option<String>,
    pub remove_text: Option<u32>,
}

#[derive(Debug)]
pub struct OnEnterRule {
    pub before_text: LangRegex,
    pub after_text: Option<LangRegex>,
    pub previous_line_text: Option<LangRegex>,
    pub action: EnterAction,
}

/// Parsed VS Code `language-configuration.json`.
#[derive(Debug, Default)]
pub struct LanguageConfig {
    pub comments: CommentRule,
    pub brackets: Vec<(String, String)>,
    pub auto_closing_pairs: Vec<AutoClosingPair>,
    pub surrounding_pairs: Vec<(String, String)>,
    pub colorized_bracket_pairs: Option<Vec<(String, String)>>,
    pub auto_close_before: Option<String>,
    pub indentation_rules: Option<IndentationRules>,
    pub on_enter_rules: Vec<OnEnterRule>,
    pub word_pattern: Option<LangRegex>,
    /// `folding.offSide`: blocks end at a dedent, so blank lines before it belong to the block below.
    pub off_side: bool,
}

impl LanguageConfig {
    /// Parses a VS Code `language-configuration.json` (JSONC). Bad regexes drop only their rule with a warning.
    pub fn parse(jsonc: &str) -> anyhow::Result<LanguageConfig> {
        let stripped = jsonc.strip_prefix('\u{feff}').unwrap_or(jsonc);
        let root: Value = jsonc_parser::parse_to_serde_value(stripped, &Default::default())
            .context("invalid JSONC in language configuration")?;
        let Some(obj) = root.as_object() else {
            bail!("language configuration must be a JSON object");
        };

        let comments = parse_comments(obj.get("comments"));
        let brackets = parse_pair_array(obj.get("brackets")).unwrap_or_default();
        let colorized_bracket_pairs = parse_pair_array(obj.get("colorizedBracketPairs"));

        let auto_closing_pairs = match obj.get("autoClosingPairs") {
            Some(v) => parse_auto_closing_pairs(v),
            None => brackets
                .iter()
                .map(|(o, c)| AutoClosingPair {
                    open: o.clone(),
                    close: c.clone(),
                    in_string: true,
                    in_comment: true,
                    in_regex: true,
                    before_text: None,
                })
                .collect(),
        };

        let surrounding_pairs = match obj.get("surroundingPairs") {
            Some(v) => parse_surrounding_pairs(v),
            None => auto_closing_pairs.iter().map(|p| (p.open.clone(), p.close.clone())).collect(),
        };

        let auto_close_before = obj.get("autoCloseBefore").and_then(Value::as_str).map(str::to_string);
        let word_pattern = obj.get("wordPattern").and_then(|v| LangRegex::compile("wordPattern", v));
        let indentation_rules = obj.get("indentationRules").and_then(parse_indentation_rules);
        let on_enter_rules = obj.get("onEnterRules").map(parse_on_enter_rules).unwrap_or_default();
        let off_side = obj.get("folding").and_then(|f| f.get("offSide")).and_then(Value::as_bool).unwrap_or(false);

        Ok(LanguageConfig {
            comments,
            brackets,
            auto_closing_pairs,
            surrounding_pairs,
            colorized_bracket_pairs,
            auto_close_before,
            indentation_rules,
            on_enter_rules,
            word_pattern,
            off_side,
        })
    }

    /// Characters after the cursor that permit auto-closing a pair.
    pub(crate) fn allows_auto_close_before(&self, next_char: Option<char>, is_quote: bool) -> bool {
        let Some(ch) = next_char else {
            return true;
        };
        if let Some(ref custom) = self.auto_close_before {
            return custom.contains(ch);
        }
        // VS Code's languageDefined default: whitespace, common punctuation/delimiters, or (for brackets) pair closers.
        if ch.is_whitespace() || ";:.,=}])>".contains(ch) {
            return true;
        }
        if !is_quote && (ch == '"' || ch == '\'' || ch == '`') {
            return true;
        }
        !is_quote && self.auto_closing_pairs.iter().any(|p| p.close.starts_with(ch))
    }
}

fn parse_comments(v: Option<&Value>) -> CommentRule {
    let Some(obj) = v.and_then(Value::as_object) else {
        return CommentRule::default();
    };
    let line_comment = match obj.get("lineComment") {
        Some(Value::String(s)) if !s.is_empty() => Some(LineComment { comment: s.clone(), no_indent: false }),
        Some(Value::Object(m)) => m
            .get("comment")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| LineComment {
                comment: s.to_string(),
                no_indent: m.get("noIndent").and_then(Value::as_bool).unwrap_or(false),
            }),
        _ => None,
    };
    let block_comment = obj.get("blockComment").and_then(parse_string_pair);
    CommentRule { line_comment, block_comment }
}

fn parse_string_pair(v: &Value) -> Option<(String, String)> {
    let arr = v.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    Some((arr[0].as_str()?.to_string(), arr[1].as_str()?.to_string()))
}

fn parse_pair_array(v: Option<&Value>) -> Option<Vec<(String, String)>> {
    let arr = v?.as_array()?;
    Some(arr.iter().filter_map(parse_string_pair).collect())
}

fn parse_auto_closing_pairs(v: &Value) -> Vec<AutoClosingPair> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        if let Some((open, close)) = parse_string_pair(item) {
            out.push(AutoClosingPair { open, close, in_string: true, in_comment: true, in_regex: true, before_text: None });
            continue;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let (Some(open), Some(close)) = (obj.get("open").and_then(Value::as_str), obj.get("close").and_then(Value::as_str)) else {
            continue;
        };
        let (mut in_string, mut in_comment, mut in_regex) = (true, true, true);
        if let Some(not_in) = obj.get("notIn").and_then(Value::as_array) {
            for s in not_in.iter().filter_map(Value::as_str) {
                match s {
                    "string" => in_string = false,
                    "comment" => in_comment = false,
                    "regex" => in_regex = false,
                    _ => {}
                }
            }
        }
        let before_text = match obj.get("beforeText") {
            Some(bt) => match LangRegex::compile(&format!("autoClosingPairs[{i}].beforeText"), bt) {
                Some(re) => Some(re),
                None => continue,
            },
            None => None,
        };
        out.push(AutoClosingPair {
            open: open.to_string(),
            close: close.to_string(),
            in_string,
            in_comment,
            in_regex,
            before_text,
        });
    }
    out
}

fn parse_surrounding_pairs(v: &Value) -> Vec<(String, String)> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if let Some(pair) = parse_string_pair(item) {
            out.push(pair);
        } else if let Some(obj) = item.as_object()
            && let (Some(open), Some(close)) = (obj.get("open").and_then(Value::as_str), obj.get("close").and_then(Value::as_str))
        {
            out.push((open.to_string(), close.to_string()));
        }
    }
    out
}

fn parse_indentation_rules(v: &Value) -> Option<IndentationRules> {
    let obj = v.as_object()?;
    let increase_indent_pattern = LangRegex::compile("indentationRules.increaseIndentPattern", obj.get("increaseIndentPattern")?)?;
    let decrease_indent_pattern = LangRegex::compile("indentationRules.decreaseIndentPattern", obj.get("decreaseIndentPattern")?)?;
    let indent_next_line_pattern = obj.get("indentNextLinePattern").and_then(|r| LangRegex::compile("indentationRules.indentNextLinePattern", r));
    let un_indented_line_pattern = obj.get("unIndentedLinePattern").and_then(|r| LangRegex::compile("indentationRules.unIndentedLinePattern", r));
    Some(IndentationRules {
        increase_indent_pattern,
        decrease_indent_pattern,
        indent_next_line_pattern,
        un_indented_line_pattern,
    })
}

fn parse_on_enter_rules(v: &Value) -> Vec<OnEnterRule> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(act) = obj.get("action").and_then(Value::as_object) else {
            continue;
        };
        let indent = match act.get("indent").and_then(Value::as_str) {
            Some("none") => IndentAction::None,
            Some("indent") => IndentAction::Indent,
            Some("indentOutdent") => IndentAction::IndentOutdent,
            Some("outdent") => IndentAction::Outdent,
            _ => continue,
        };
        let append_text = act.get("appendText").and_then(Value::as_str).map(str::to_string);
        let remove_text = act.get("removeText").and_then(Value::as_u64).map(|n| n as u32);
        let Some(before_val) = obj.get("beforeText") else {
            continue;
        };
        let Some(before_text) = LangRegex::compile(&format!("onEnterRules[{i}].beforeText"), before_val) else {
            continue;
        };
        let after_text = match obj.get("afterText") {
            Some(v) => match LangRegex::compile(&format!("onEnterRules[{i}].afterText"), v) {
                Some(re) => Some(re),
                None => continue,
            },
            None => None,
        };
        let previous_line_text = match obj.get("previousLineText") {
            Some(v) => match LangRegex::compile(&format!("onEnterRules[{i}].previousLineText"), v) {
                Some(re) => Some(re),
                None => continue,
            },
            None => None,
        };
        out.push(OnEnterRule {
            before_text,
            after_text,
            previous_line_text,
            action: EnterAction { indent, append_text, remove_text },
        });
    }
    out
}
