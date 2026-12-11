//! Small VS Code `when`-clause parser and evaluator for `keybindings.json`.

use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextKeys {
    values: HashMap<String, ContextValue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ContextValue {
    Bool(bool),
    Str(String),
    Num { raw: String, truthy: bool },
}

impl ContextKeys {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_bool(&mut self, key: impl Into<String>, value: bool) {
        self.values.insert(key.into(), ContextValue::Bool(value));
    }

    pub fn set_str(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.values.insert(key.into(), ContextValue::Str(value.into()));
    }

    pub fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }

    pub fn set_json(&mut self, key: impl Into<String>, value: &serde_json::Value) {
        let key = key.into();
        match value {
            serde_json::Value::Null => {
                self.values.remove(&key);
            }
            serde_json::Value::Bool(b) => {
                self.values.insert(key, ContextValue::Bool(*b));
            }
            serde_json::Value::String(s) => {
                self.values.insert(key, ContextValue::Str(s.clone()));
            }
            serde_json::Value::Number(n) => {
                let truthy = n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan());
                self.values.insert(key, ContextValue::Num { raw: n.to_string(), truthy });
            }
            serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
                self.values.insert(key, ContextValue::Bool(true));
            }
        }
    }

    pub fn extend(&mut self, other: &ContextKeys) {
        for (k, v) in &other.values {
            self.values.insert(k.clone(), v.clone());
        }
    }

    pub fn get_bool(&self, key: &str) -> bool {
        match self.values.get(key) {
            Some(ContextValue::Bool(b)) => *b,
            Some(ContextValue::Str(s)) => !s.is_empty(),
            Some(ContextValue::Num { truthy, .. }) => *truthy,
            None => false,
        }
    }

    fn equals(&self, key: &str, value: &str) -> bool {
        match self.values.get(key) {
            Some(ContextValue::Str(s)) => s == value,
            Some(ContextValue::Bool(b)) => (if *b { "true" } else { "false" }) == value,
            Some(ContextValue::Num { raw, .. }) => raw == value,
            None => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Bool(bool),
    Key(String),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Eq(String, String),
    Neq(String, String),
}

impl Expr {
    pub fn parse(s: &str) -> Result<Expr, String> {
        let tokens = tokenize(s)?;
        if tokens.is_empty() {
            return Err("empty when expression".into());
        }
        let mut p = Parser { tokens: &tokens, pos: 0 };
        let expr = p.parse_or()?;
        if p.pos < p.tokens.len() {
            return Err(format!("unexpected token {:?}", p.tokens[p.pos]));
        }
        Ok(expr)
    }

    pub fn eval(&self, ctx: &ContextKeys) -> bool {
        match self {
            Expr::Bool(b) => *b,
            Expr::Key(k) => ctx.get_bool(k),
            Expr::Not(e) => !e.eval(ctx),
            Expr::And(a, b) => a.eval(ctx) && b.eval(ctx),
            Expr::Or(a, b) => a.eval(ctx) || b.eval(ctx),
            Expr::Eq(k, v) => ctx.equals(k, v),
            Expr::Neq(k, v) => !ctx.equals(k, v),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    LParen,
    RParen,
    Bang,
    And,
    Or,
    Eq,
    Neq,
    Ident(String),
    Quoted(String),
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':')
}

fn tokenize(s: &str) -> Result<Vec<Token>, String> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                out.push(Token::LParen);
                i += 1;
            }
            b')' => {
                out.push(Token::RParen);
                i += 1;
            }
            b'!' => {
                if bytes.get(i + 1) == Some(&b'=') {
                    out.push(Token::Neq);
                    i += 2;
                } else {
                    out.push(Token::Bang);
                    i += 1;
                }
            }
            b'&' if bytes.get(i + 1) == Some(&b'&') => {
                out.push(Token::And);
                i += 2;
            }
            b'|' if bytes.get(i + 1) == Some(&b'|') => {
                out.push(Token::Or);
                i += 2;
            }
            b'=' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(Token::Eq);
                i += 2;
            }
            b'\'' | b'"' => {
                let quote = b;
                i += 1;
                let mut val = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    let ch = s[i..].chars().next().unwrap();
                    if ch as u32 == quote as u32 {
                        i += 1;
                        closed = true;
                        break;
                    }
                    if ch == '\\' && i + 1 < bytes.len() {
                        i += 1;
                        let esc = s[i..].chars().next().unwrap();
                        val.push(esc);
                        i += esc.len_utf8();
                    } else {
                        val.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err("unterminated string literal".into());
                }
                out.push(Token::Quoted(val));
            }
            _ if is_ident_char(b) => {
                let start = i;
                while i < bytes.len() && is_ident_char(bytes[i]) {
                    i += 1;
                }
                out.push(Token::Ident(s[start..i].to_string()));
            }
            _ => return Err(format!("unsupported operator or character at {:?}", &s[i..])),
        }
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.next();
            let right = self.parse_and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        while matches!(self.peek(), Some(Token::And)) {
            self.next();
            let right = self.parse_unary()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if matches!(self.peek(), Some(Token::Bang)) {
            self.next();
            return Ok(Expr::Not(Box::new(self.parse_unary()?)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::LParen) => {
                let inner = self.parse_or()?;
                match self.next() {
                    Some(Token::RParen) => Ok(inner),
                    other => Err(format!("expected ')', got {other:?}")),
                }
            }
            Some(Token::Ident(name)) => match self.peek() {
                Some(Token::Eq) | Some(Token::Neq) => {
                    let is_eq = matches!(self.next(), Some(Token::Eq));
                    let rhs = match self.next() {
                        Some(Token::Quoted(v)) | Some(Token::Ident(v)) => v.clone(),
                        other => return Err(format!("expected value after comparison, got {other:?}")),
                    };
                    if is_eq {
                        Ok(Expr::Eq(name.clone(), rhs))
                    } else {
                        Ok(Expr::Neq(name.clone(), rhs))
                    }
                }
                _ => match name.as_str() {
                    "true" => Ok(Expr::Bool(true)),
                    "false" => Ok(Expr::Bool(false)),
                    _ => Ok(Expr::Key(name.clone())),
                },
            },
            other => Err(format!("expected expression, got {other:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_expressions() {
        let mut ctx = ContextKeys::new();
        ctx.set_bool("editorTextFocus", true);
        ctx.set_bool("findWidgetVisible", false);
        ctx.set_str("editorLangId", "rust");
        ctx.set_str("resourceExtname", ".rs");

        // Boolean AND, NOT, unknown key defaults to false
        let e = Expr::parse("editorTextFocus && !findWidgetVisible").unwrap();
        assert!(e.eval(&ctx));
        ctx.set_bool("findWidgetVisible", true);
        assert!(!e.eval(&ctx));
        assert!(!Expr::parse("unknownContextKey").unwrap().eval(&ctx));
        assert!(Expr::parse("!unknownContextKey").unwrap().eval(&ctx));

        // Equality, inequality, OR, single/double quotes, bare value
        let e = Expr::parse("editorLangId == 'rust' || resourceExtname == '.toml'").unwrap();
        assert!(e.eval(&ctx));
        ctx.set_str("editorLangId", "toml");
        ctx.set_str("resourceExtname", ".toml");
        assert!(e.eval(&ctx));
        ctx.set_str("resourceExtname", ".txt");
        assert!(!e.eval(&ctx));
        assert!(Expr::parse(r#"editorLangId != "rust""#).unwrap().eval(&ctx));
        assert!(Expr::parse("editorLangId == toml").unwrap().eval(&ctx));

        // Precedence (&& binds tighter than ||) and parentheses
        let prec = Expr::parse("true || false && false").unwrap();
        assert!(prec.eval(&ctx));
        let parens = Expr::parse("(true || false) && false").unwrap();
        assert!(!parens.eval(&ctx));
        let nested = Expr::parse("!(editorLangId == 'rust' || resourceExtname == '.toml')").unwrap();
        assert!(nested.eval(&ctx));

        // Unsupported operators are parse errors
        for bad in [
            "editorLangId =~ /rust/",
            "resourceExtname in supportedExtensions",
            "resourceExtname not in supportedExtensions",
            "editorCount < 2",
            "editorCount > 1",
            "editorCount <= 2",
            "editorCount >= 1",
            "",
            "editorTextFocus &&",
            "(editorTextFocus",
        ] {
            assert!(Expr::parse(bad).is_err(), "expected parse error for {bad:?}");
        }
    }
}
