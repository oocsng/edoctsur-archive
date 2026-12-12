//! Extension text editor decorations (`MainThreadTextEditors.$*Decoration*`).

use std::collections::HashMap;
use std::ops::Range as StdRange;
use std::path::PathBuf;

use edoctsur_exthost::host::{Reply, Request};
use edoctsur_exthost::uri::uri_path;
use edoctsur_extensions::ColorContribution;
use edoctsur_text::{Position, Range, TextChange};
use edoctsur_theme::{Theme, ThemeKind};
use gpui::{App, Context, FontStyle, FontWeight, Hsla};
use serde_json::{Map, Value};

use crate::app::{ContributionsGlobal, Workbench};
use crate::colors::{ThemeGlobal, parse_css_color, resolve_color};
use crate::editor_area::TabContent;
use crate::editor_view::EditorView;
use crate::exthost::ExtHostGlobal;
use crate::exthost::convert::from_irange;
use crate::exthost::documents::view_for_editor_id;
use crate::exthost::router::Routed;

// shortcut: overviewRulerColor/overviewRulerLane are dropped; the editor has no overview ruler yet (none in editor_view/); draw them when it gets one.
// shortcut: cursor, letterSpacing and before/after width/height/contentIconPath are ignored; no reference extension uses them; add them when an extension needs them.

/// Raw `IDecorationRenderOptions` registered by an extension, resolved against the active theme.
#[derive(Clone, Debug)]
pub struct DecorationType {
    pub opts: Value,
}

impl DecorationType {
    /// `TrackedRangeStickiness` value (0 = AlwaysGrows, 1 = NeverGrows, 2 = GrowsBefore, 3 = GrowsAfter).
    pub fn range_behavior(&self) -> u32 {
        self.opts
            .get("rangeBehavior")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32
    }
}

/// Global registry of active decoration types for the running extension host.
#[derive(Default)]
pub struct DecorationRegistry {
    types: HashMap<String, DecorationType>,
    order: Vec<String>,
}

impl DecorationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, key: String, opts: Value) {
        if !self.types.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.types.insert(key, DecorationType { opts });
    }

    pub fn remove(&mut self, key: &str) {
        self.types.remove(key);
        self.order.retain(|k| k != key);
    }

    pub fn get(&self, key: &str) -> Option<&DecorationType> {
        self.types.get(key)
    }

    pub fn keys_in_order(&self) -> &[String] {
        &self.order
    }

    pub fn clear(&mut self) {
        self.types.clear();
        self.order.clear();
    }
}

/// One decorated range applied to an editor, with optional hover message and per-range render overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct DecoRange {
    pub range: Range,
    pub hover: Option<String>,
    pub render: Option<Value>,
}

/// Per-editor decoration ranges keyed by decoration type key.
#[derive(Clone, Debug, Default)]
pub struct EditorDecorations {
    by_key: HashMap<String, Vec<DecoRange>>,
}

impl EditorDecorations {
    pub fn set(&mut self, key: String, ranges: Vec<DecoRange>) {
        if ranges.is_empty() {
            self.by_key.remove(&key);
        } else {
            self.by_key.insert(key, ranges);
        }
    }

    pub fn remove(&mut self, key: &str) -> bool {
        self.by_key.remove(key).is_some()
    }

    pub fn clear(&mut self) {
        self.by_key.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    pub fn ranges(&self, key: &str) -> Option<&[DecoRange]> {
        self.by_key.get(key).map(Vec::as_slice)
    }

    /// Hover markdown messages from decorations covering `pos`.
    pub fn hover_messages_at(&self, pos: Position) -> Vec<String> {
        let mut keys: Vec<&String> = self.by_key.keys().collect();
        keys.sort();
        let mut out = Vec::new();
        for key in keys {
            if let Some(ranges) = self.by_key.get(key) {
                for r in ranges {
                    let hit = if r.range.start == r.range.end {
                        pos == r.range.start
                    } else {
                        r.range.start <= pos && pos < r.range.end
                    };
                    if hit && let Some(msg) = &r.hover {
                        out.push(msg.clone());
                    }
                }
            }
        }
        out
    }

    /// Shifts all tracked decoration ranges through a sequence of pre-edit buffer changes.
    pub fn apply_changes(&mut self, changes: &[TextChange], registry: Option<&DecorationRegistry>) {
        if self.by_key.is_empty() || changes.is_empty() {
            return;
        }
        for (key, ranges) in &mut self.by_key {
            let stickiness = registry
                .and_then(|reg| reg.get(key))
                .map_or(0, DecorationType::range_behavior);
            for ch in changes {
                for dr in ranges.iter_mut() {
                    dr.range = adjust_range(dr.range, ch, stickiness);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecoBorder {
    pub color: Hsla,
    pub width: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextDecoration {
    pub underline: bool,
    pub wavy: bool,
    pub line_through: bool,
    pub none: bool,
    pub color: Option<Hsla>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inject {
    pub text: String,
    pub color: Option<Hsla>,
    pub background: Option<Hsla>,
    pub margin_left_px: f32,
    pub font_style: Option<FontStyle>,
    pub font_weight: Option<FontWeight>,
    pub text_decoration: Option<TextDecoration>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedDeco {
    pub cols: StdRange<u32>,
    pub whole_line: bool,
    pub background: Option<Hsla>,
    pub color: Option<Hsla>,
    pub border: Option<DecoBorder>,
    pub font_style: Option<FontStyle>,
    pub font_weight: Option<FontWeight>,
    pub text_decoration: Option<TextDecoration>,
    pub opacity: Option<f32>,
    pub before: Option<Inject>,
    pub after: Option<Inject>,
    pub gutter_icon: Option<PathBuf>,
    pub gutter_icon_size: Option<String>,
}

/// Resolves all decorations on `line` for `view` against the active theme and contributed colours.
pub fn resolved(view: &EditorView, line: u32, cx: &App) -> Vec<ResolvedDeco> {
    if view.decorations.is_empty() {
        return Vec::new();
    }
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Vec::new();
    };
    let theme = &cx.global::<ThemeGlobal>().0;
    let contributed: &[ColorContribution] = cx
        .try_global::<ContributionsGlobal>()
        .map_or(&[], |g| g.0.colors.as_slice());
    let font_size = view.font_size();
    let line_len = view.state.buffer.line_len(line);
    let svc = eh.0.read(cx);
    let reg = svc.decorations();

    let mut out = Vec::new();
    for key in reg.keys_in_order() {
        let Some(ranges) = view.decorations.ranges(key) else {
            continue;
        };
        let Some(dtype) = reg.get(key) else {
            continue;
        };
        for dr in ranges {
            if line < dr.range.start.line || line > dr.range.end.line {
                continue;
            }
            let start = if dr.range.start.line == line {
                dr.range.start.column.min(line_len)
            } else {
                0
            };
            let end = if dr.range.end.line == line {
                dr.range.end.column.min(line_len)
            } else {
                line_len
            };
            let cols = start..end.max(start);
            let mut deco = resolve_options(
                &dtype.opts,
                dr.render.as_ref(),
                cols,
                theme,
                contributed,
                font_size,
            );
            if dr.range.start.line != line {
                deco.before = None;
            }
            if dr.range.end.line != line {
                deco.after = None;
            }
            out.push(deco);
        }
    }
    out
}

/// Handles `MainThreadTextEditors` decoration RPCs owned by Task 8.
pub fn handle(req: &Request, wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    match req.method.as_str() {
        "$registerTextEditorDecorationType" => handle_register(req, wb, cx),
        "$removeTextEditorDecorationType" => handle_remove(req, wb, cx),
        "$trySetDecorations" => handle_try_set(req, cx),
        "$trySetDecorationsFast" => handle_try_set_fast(req, cx),
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

fn handle_register(req: &Request, wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    let Some(key) = req.args.get(1).and_then(Value::as_str) else {
        return Routed::Now(Err("missing decoration key".into()));
    };
    let opts = req.args.get(2).cloned().unwrap_or(Value::Null);
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        let eh = eh.0.clone();
        eh.update(cx, |svc, _| {
            svc.decorations_mut().register(key.to_owned(), opts);
        });
    }
    notify_open_views(wb, cx);
    Routed::Now(Ok(Reply::Empty))
}

/// Code-OSS (MainThreadTextEditors.dispose) drops extension decorations from every editor when the host goes away.
pub(crate) fn clear_editors(wb: &Workbench, cx: &mut Context<Workbench>) {
    for content in wb.area.content.values() {
        if let TabContent::Text(view) = content {
            view.update(cx, |v, cx| {
                if !v.decorations.is_empty() {
                    v.decorations.clear();
                    cx.notify();
                }
            });
        }
    }
}

fn handle_remove(req: &Request, wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    let Some(key) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing decoration key".into()));
    };
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        let eh = eh.0.clone();
        eh.update(cx, |svc, _| {
            svc.decorations_mut().remove(key);
        });
    }
    for content in wb.area.content.values() {
        if let TabContent::Text(view) = content {
            view.update(cx, |v, cx| {
                if v.decorations.remove(key) {
                    cx.notify();
                }
            });
        }
    }
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_set(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(key) = req.args.get(1).and_then(Value::as_str) else {
        return Routed::Now(Err("missing decoration key".into()));
    };
    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };
    let ranges = req
        .args
        .get(2)
        .and_then(Value::as_array)
        .map(|arr| decode_decoration_options(arr))
        .unwrap_or_default();
    view.update(cx, |v, cx| {
        v.decorations.set(key.to_owned(), ranges);
        cx.notify();
    });
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_set_fast(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(key) = req.args.get(1).and_then(Value::as_str) else {
        return Routed::Now(Err("missing decoration key".into()));
    };
    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };
    let ranges = req
        .args
        .get(2)
        .and_then(Value::as_array)
        .map(|arr| decode_fast_ranges(arr))
        .unwrap_or_default();
    view.update(cx, |v, cx| {
        v.decorations.set(key.to_owned(), ranges);
        cx.notify();
    });
    Routed::Now(Ok(Reply::Empty))
}

fn notify_open_views(wb: &Workbench, cx: &mut Context<Workbench>) {
    for content in wb.area.content.values() {
        if let TabContent::Text(view) = content {
            view.update(cx, |_, cx| cx.notify());
        }
    }
}

/// Decodes `$trySetDecorationsFast`'s flat 1-based UTF-16 `[sl, sc, el, ec, ...]` array.
pub fn decode_fast_ranges(arr: &[Value]) -> Vec<DecoRange> {
    let mut out = Vec::with_capacity(arr.len() / 4);
    for chunk in arr.as_chunks::<4>().0 {
        let (Some(sl), Some(sc), Some(el), Some(ec)) = (
            chunk[0].as_u64(),
            chunk[1].as_u64(),
            chunk[2].as_u64(),
            chunk[3].as_u64(),
        ) else {
            continue;
        };
        let start = Position {
            line: sl.saturating_sub(1) as u32,
            column: sc.saturating_sub(1) as u32,
        };
        let end = Position {
            line: el.saturating_sub(1) as u32,
            column: ec.saturating_sub(1) as u32,
        };
        let range = if start <= end {
            Range { start, end }
        } else {
            Range { start: end, end: start }
        };
        out.push(DecoRange {
            range,
            hover: None,
            render: None,
        });
    }
    out
}

/// Decodes `$trySetDecorations`'s `IDecorationOptions[]` array.
pub fn decode_decoration_options(arr: &[Value]) -> Vec<DecoRange> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(range) = item.get("range").and_then(from_irange) else {
            continue;
        };
        let hover = item.get("hoverMessage").and_then(extract_hover_message);
        let render = item
            .get("renderOptions")
            .filter(|v| v.is_object())
            .cloned();
        out.push(DecoRange {
            range,
            hover,
            render,
        });
    }
    out
}

fn extract_hover_message(v: &Value) -> Option<String> {
    fn one(v: &Value) -> Option<&str> {
        match v {
            Value::String(s) => (!s.trim().is_empty()).then_some(s.as_str()),
            Value::Object(obj) => obj
                .get("value")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty()),
            _ => None,
        }
    }
    match v {
        Value::Array(arr) => {
            let parts: Vec<&str> = arr.iter().filter_map(one).collect();
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }
        _ => one(v).map(str::to_owned),
    }
}

/// Resolves `IDecorationRenderOptions` + optional `IDecorationInstanceRenderOptions` against `theme`.
pub fn resolve_options(
    type_opts: &Value,
    instance_opts: Option<&Value>,
    cols: StdRange<u32>,
    theme: &Theme,
    contributed: &[ColorContribution],
    font_size: f32,
) -> ResolvedDeco {
    let variant_key = match theme.kind {
        ThemeKind::Light | ThemeKind::HcLight => "light",
        ThemeKind::Dark | ThemeKind::HcDark => "dark",
    };

    let merged = merge_theme_variant(type_opts, variant_key);
    let whole_line = type_opts
        .get("isWholeLine")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let background = merged
        .get("backgroundColor")
        .and_then(|v| resolve_color(v, theme, contributed));
    let color = merged
        .get("color")
        .and_then(|v| resolve_color(v, theme, contributed));
    let border = resolve_border(&merged, theme, contributed);
    let font_style = merged
        .get("fontStyle")
        .and_then(Value::as_str)
        .and_then(parse_font_style);
    let font_weight = merged
        .get("fontWeight")
        .and_then(Value::as_str)
        .and_then(parse_font_weight);
    let text_decoration = merged
        .get("textDecoration")
        .and_then(Value::as_str)
        .and_then(parse_text_decoration);
    let opacity = merged.get("opacity").and_then(parse_opacity);
    let gutter_icon = merged.get("gutterIconPath").and_then(parse_icon_path);
    let gutter_icon_size = merged
        .get("gutterIconSize")
        .and_then(Value::as_str)
        .map(str::to_owned);

    let inst_merged = instance_opts.map(|v| merge_theme_variant(v, variant_key));
    let before = resolve_inject(
        merged.get("before").or_else(|| merged.get("beforeInjectedText")),
        inst_merged
            .as_ref()
            .and_then(|m| m.get("before").or_else(|| m.get("beforeInjectedText"))),
        theme,
        contributed,
        font_size,
    );
    let after = resolve_inject(
        merged.get("after").or_else(|| merged.get("afterInjectedText")),
        inst_merged
            .as_ref()
            .and_then(|m| m.get("after").or_else(|| m.get("afterInjectedText"))),
        theme,
        contributed,
        font_size,
    );

    ResolvedDeco {
        cols,
        whole_line,
        background,
        color,
        border,
        font_style,
        font_weight,
        text_decoration,
        opacity,
        before,
        after,
        gutter_icon,
        gutter_icon_size,
    }
}

fn merge_theme_variant(opts: &Value, variant_key: &str) -> Map<String, Value> {
    let mut out = opts.as_object().cloned().unwrap_or_default();
    if let Some(variant) = opts.get(variant_key).and_then(Value::as_object) {
        for (k, v) in variant {
            if (k == "before" || k == "after" || k == "beforeInjectedText" || k == "afterInjectedText")
                && let Some(sub_v) = v.as_object()
            {
                let mut combined = out
                    .get(k)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for (sk, sv) in sub_v {
                    combined.insert(sk.clone(), sv.clone());
                }
                out.insert(k.clone(), Value::Object(combined));
            } else {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

fn resolve_inject(
    base: Option<&Value>,
    override_v: Option<&Value>,
    theme: &Theme,
    contributed: &[ColorContribution],
    font_size: f32,
) -> Option<Inject> {
    let mut map = base.and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(ov) = override_v.and_then(Value::as_object) {
        for (k, v) in ov {
            map.insert(k.clone(), v.clone());
        }
    }
    let raw_text = map.get("contentText").and_then(Value::as_str)?;
    let first_line = raw_text.split(['\r', '\n']).next().unwrap_or("");
    if first_line.is_empty() {
        return None;
    }
    let color = map
        .get("color")
        .and_then(|v| resolve_color(v, theme, contributed));
    let background = map
        .get("backgroundColor")
        .and_then(|v| resolve_color(v, theme, contributed));
    let margin_left_px = map
        .get("margin")
        .and_then(Value::as_str)
        .map_or(0.0, |m| parse_margin_left_px(m, font_size));
    let font_style = map
        .get("fontStyle")
        .and_then(Value::as_str)
        .and_then(parse_font_style);
    let font_weight = map
        .get("fontWeight")
        .and_then(Value::as_str)
        .and_then(parse_font_weight);
    let text_decoration = map
        .get("textDecoration")
        .and_then(Value::as_str)
        .and_then(parse_text_decoration);
    Some(Inject {
        text: first_line.to_owned(),
        color,
        background,
        margin_left_px,
        font_style,
        font_weight,
        text_decoration,
    })
}

fn resolve_border(
    opts: &Map<String, Value>,
    theme: &Theme,
    contributed: &[ColorContribution],
) -> Option<DecoBorder> {
    let radius = opts
        .get("borderRadius")
        .and_then(Value::as_str)
        .and_then(|s| parse_css_px(s, 14.0))
        .unwrap_or(0.0);

    // Try border* first, then outline*.
    for (shorthand, color_k, width_k) in [
        ("border", "borderColor", "borderWidth"),
        ("outline", "outlineColor", "outlineWidth"),
    ] {
        let mut width: Option<f32> = None;
        let mut color: Option<Hsla> = None;

        if let Some(sh) = opts.get(shorthand).and_then(Value::as_str) {
            let (w, c) = parse_border_shorthand(sh);
            if w.is_some() {
                width = w;
            }
            if c.is_some() {
                color = c;
            }
        }
        if let Some(c) = opts
            .get(color_k)
            .and_then(|v| resolve_color(v, theme, contributed))
        {
            color = Some(c);
        }
        if let Some(w_str) = opts.get(width_k).and_then(Value::as_str)
            && let Some(w) = parse_first_nonzero_px(w_str)
        {
            width = Some(w);
        }

        if let Some(c) = color {
            let w = width.unwrap_or(1.0);
            if w > 0.0 {
                return Some(DecoBorder {
                    color: c,
                    width: w,
                    radius: if shorthand == "border" { radius } else { 0.0 },
                });
            }
        }
    }
    None
}

fn parse_border_shorthand(s: &str) -> (Option<f32>, Option<Hsla>) {
    let mut width = None;
    let mut color = None;
    // Handle functional colours like rgba(255, 0, 0, 0.5) containing spaces.
    if let Some(idx) = s.to_ascii_lowercase().find("rgb").or_else(|| s.to_ascii_lowercase().find("hsl"))
        && let Some(end) = s[idx..].find(')')
    {
        let func = &s[idx..=idx + end];
        if let Some(c) = parse_css_color(func) {
            color = Some(crate::colors::hsla(c));
        }
    }
    for tok in s.split_ascii_whitespace() {
        if width.is_none() && let Some(w) = parse_css_px(tok, 14.0) {
            width = Some(w);
            continue;
        }
        if color.is_none() && let Some(c) = parse_css_color(tok) {
            color = Some(crate::colors::hsla(c));
        }
    }
    (width, color)
}

fn parse_first_nonzero_px(s: &str) -> Option<f32> {
    let mut any = None;
    for tok in s.split_ascii_whitespace() {
        if let Some(w) = parse_css_px(tok, 14.0) {
            if w > 0.0 {
                return Some(w);
            }
            any = Some(w);
        }
    }
    any
}

fn parse_css_px(tok: &str, font_size: f32) -> Option<f32> {
    let tok = tok.trim();
    if tok == "0" {
        return Some(0.0);
    }
    if let Some(v) = tok.strip_suffix("px") {
        return v.trim().parse::<f32>().ok().map(|n| n.max(0.0));
    }
    if let Some(v) = tok.strip_suffix("em") {
        return v.trim().parse::<f32>().ok().map(|n| (n * font_size).max(0.0));
    }
    if let Some(v) = tok.strip_suffix("ch") {
        return v.trim().parse::<f32>().ok().map(|n| (n * font_size * 0.6).max(0.0));
    }
    None
}

fn parse_margin_left_px(margin: &str, font_size: f32) -> f32 {
    let parts: Vec<&str> = margin.split_ascii_whitespace().collect();
    let left_tok = match parts.len() {
        1 => parts[0],
        2 | 3 => parts[1],
        4.. => parts[3],
        _ => return 0.0,
    };
    parse_css_px(left_tok, font_size).unwrap_or(0.0)
}

fn parse_font_style(s: &str) -> Option<FontStyle> {
    match s.trim().to_ascii_lowercase().as_str() {
        "italic" | "oblique" => Some(FontStyle::Italic),
        "normal" => Some(FontStyle::Normal),
        _ => None,
    }
}

fn parse_font_weight(s: &str) -> Option<FontWeight> {
    match s.trim().to_ascii_lowercase().as_str() {
        "bold" | "bolder" => Some(FontWeight::BOLD),
        "normal" | "lighter" => Some(FontWeight::NORMAL),
        other => other
            .parse::<f32>()
            .ok()
            .filter(|w| (100.0..=900.0).contains(w))
            .map(FontWeight),
    }
}

fn parse_text_decoration(s: &str) -> Option<TextDecoration> {
    let lower = s.to_ascii_lowercase();
    let mut underline = false;
    let mut wavy = false;
    let mut line_through = false;
    let mut none = false;
    let mut color = None;
    for tok in lower.split_ascii_whitespace() {
        match tok {
            "underline" => underline = true,
            "wavy" => wavy = true,
            "line-through" => line_through = true,
            "none" => none = true,
            other => {
                if color.is_none() && let Some(c) = parse_css_color(other) {
                    color = Some(crate::colors::hsla(c));
                }
            }
        }
    }
    if underline || line_through || none {
        Some(TextDecoration {
            underline,
            wavy,
            line_through,
            none,
            color,
        })
    } else {
        None
    }
}

fn parse_opacity(v: &Value) -> Option<f32> {
    let n = match v {
        Value::Number(num) => num.as_f64()? as f32,
        Value::String(s) => s.trim().parse::<f32>().ok()?,
        _ => return None,
    };
    Some(n.clamp(0.0, 1.0))
}

fn parse_icon_path(v: &Value) -> Option<PathBuf> {
    if let Some(p) = uri_path(v) {
        return Some(p);
    }
    v.as_str().filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Adjusts a decoration range for one pre-edit `TextChange` according to `TrackedRangeStickiness`.
///
/// Stickiness values match Code-OSS `TrackedRangeStickiness`:
/// - `0`: `AlwaysGrowsWhenTypingAtEdges`
/// - `1`: `NeverGrowsWhenTypingAtEdges`
/// - `2`: `GrowsOnlyWhenTypingBefore`
/// - `3`: `GrowsOnlyWhenTypingAfter`
pub fn adjust_range(range: Range, change: &TextChange, stickiness: u32) -> Range {
    let edit_start = change.range.start;
    let edit_end = change.range.end;
    let new_end = inserted_end(edit_start, &change.text);

    let start_grows = matches!(stickiness, 0 | 2);
    let end_grows = matches!(stickiness, 0 | 3);

    let start = adjust_pos(range.start, edit_start, edit_end, new_end, true, start_grows);
    let end = adjust_pos(range.end, edit_start, edit_end, new_end, false, end_grows);
    if start <= end {
        Range { start, end }
    } else {
        Range { start, end: start }
    }
}

fn inserted_end(start: Position, text: &str) -> Position {
    if !text.contains('\n') {
        let cols: u32 = text
            .chars()
            .filter(|&c| c != '\r')
            .map(|c| c.len_utf16() as u32)
            .sum();
        Position {
            line: start.line,
            column: start.column + cols,
        }
    } else {
        let added_lines = text.bytes().filter(|&b| b == b'\n').count() as u32;
        let last_line = text.rsplit('\n').next().unwrap_or("");
        let cols: u32 = last_line
            .chars()
            .filter(|&c| c != '\r')
            .map(|c| c.len_utf16() as u32)
            .sum();
        Position {
            line: start.line + added_lines,
            column: cols,
        }
    }
}

fn adjust_pos(
    p: Position,
    edit_start: Position,
    edit_end: Position,
    new_end: Position,
    is_start: bool,
    grows_at_edge: bool,
) -> Position {
    if p < edit_start {
        return p;
    }
    if p > edit_end {
        if p.line == edit_end.line {
            return Position {
                line: new_end.line,
                column: new_end.column + (p.column - edit_end.column),
            };
        }
        let line_delta = new_end.line as i64 - edit_end.line as i64;
        return Position {
            line: (p.line as i64 + line_delta).max(0) as u32,
            column: p.column,
        };
    }
    if edit_start == edit_end {
        // Pure insertion right at `p`.
        if is_start {
            // Start grows by staying at edit_start; does not grow by moving to new_end.
            if grows_at_edge { edit_start } else { new_end }
        } else {
            // End grows by moving to new_end; does not grow by staying at edit_start.
            if grows_at_edge { new_end } else { edit_start }
        }
    } else if p == edit_start {
        edit_start
    } else if p == edit_end {
        new_end
    } else if is_start {
        edit_start
    } else {
        new_end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::hsla;
    use edoctsur_theme::Rgba;
    use serde_json::json;

    fn load_theme(rel: &str, ui_theme: &str) -> Theme {
        Theme::load(&crate::resources::resources_dir().join(rel), ui_theme).unwrap()
    }

    #[test]
    fn fast_ranges_decode() {
        // trailing-spaces payload from the 2026-12-11 probe on a line with "tiếng_việt" (UTF-16 columns).
        let raw = json!([1, 12, 1, 15, 2, 23, 2, 25]);
        let decoded = decode_fast_ranges(raw.as_array().unwrap());
        assert_eq!(decoded.len(), 2);
        assert_eq!(
            decoded[0].range,
            Range {
                start: Position { line: 0, column: 11 },
                end: Position { line: 0, column: 14 },
            }
        );
        assert_eq!(
            decoded[1].range,
            Range {
                start: Position { line: 1, column: 22 },
                end: Position { line: 1, column: 24 },
            }
        );
        assert!(decoded[0].hover.is_none());
        assert!(decoded[0].render.is_none());
    }

    #[test]
    fn light_dark_variant_picks_by_theme_kind() {
        let dark = load_theme("extensions/theme-defaults/themes/2026-dark.json", "vs-dark");
        let light = load_theme("extensions/theme-defaults/themes/2026-light.json", "vs");

        let opts = json!({
            "backgroundColor": "#111111",
            "light": {
                "backgroundColor": "#fafafa",
                "color": "#222222",
                "after": { "contentText": " light", "color": "#333333" }
            },
            "dark": {
                "backgroundColor": "#101010",
                "color": "#eeeeee",
                "after": { "contentText": " dark", "color": "#cccccc" }
            }
        });

        let r_dark = resolve_options(&opts, None, 0..5, &dark, &[], 14.0);
        assert_eq!(r_dark.background, Some(hsla(Rgba::parse("#101010").unwrap())));
        assert_eq!(r_dark.color, Some(hsla(Rgba::parse("#eeeeee").unwrap())));
        assert_eq!(r_dark.after.as_ref().unwrap().text, " dark");
        assert_eq!(
            r_dark.after.as_ref().unwrap().color,
            Some(hsla(Rgba::parse("#cccccc").unwrap()))
        );

        let r_light = resolve_options(&opts, None, 0..5, &light, &[], 14.0);
        assert_eq!(r_light.background, Some(hsla(Rgba::parse("#fafafa").unwrap())));
        assert_eq!(r_light.color, Some(hsla(Rgba::parse("#222222").unwrap())));
        assert_eq!(r_light.after.as_ref().unwrap().text, " light");
        assert_eq!(
            r_light.after.as_ref().unwrap().color,
            Some(hsla(Rgba::parse("#333333").unwrap()))
        );
    }

    #[test]
    fn ranges_follow_edits() {
        let base = Range {
            start: Position { line: 0, column: 5 },
            end: Position { line: 0, column: 10 },
        };

        // Typing strictly before the range shifts both ends regardless of stickiness.
        let before = TextChange {
            range: Range {
                start: Position { line: 0, column: 2 },
                end: Position { line: 0, column: 2 },
            },
            range_offset: 2,
            range_length: 0,
            text: "abc".into(),
        };
        assert_eq!(
            adjust_range(base, &before, 0),
            Range {
                start: Position { line: 0, column: 8 },
                end: Position { line: 0, column: 13 },
            }
        );

        // Typing at the start edge (col 5): grows for 0 (AlwaysGrows) and 2 (GrowsBefore);
        // shifts for 1 (NeverGrows) and 3 (GrowsAfter).
        let at_start = TextChange {
            range: Range {
                start: Position { line: 0, column: 5 },
                end: Position { line: 0, column: 5 },
            },
            range_offset: 5,
            range_length: 0,
            text: "XY".into(),
        };
        assert_eq!(adjust_range(base, &at_start, 0).start.column, 5);
        assert_eq!(adjust_range(base, &at_start, 0).end.column, 12);
        assert_eq!(adjust_range(base, &at_start, 2).start.column, 5);
        assert_eq!(adjust_range(base, &at_start, 2).end.column, 12);
        assert_eq!(adjust_range(base, &at_start, 1).start.column, 7);
        assert_eq!(adjust_range(base, &at_start, 1).end.column, 12);
        assert_eq!(adjust_range(base, &at_start, 3).start.column, 7);
        assert_eq!(adjust_range(base, &at_start, 3).end.column, 12);

        // Typing at the end edge (col 10): grows for 0 (AlwaysGrows) and 3 (GrowsAfter);
        // stays for 1 (NeverGrows) and 2 (GrowsBefore).
        let at_end = TextChange {
            range: Range {
                start: Position { line: 0, column: 10 },
                end: Position { line: 0, column: 10 },
            },
            range_offset: 10,
            range_length: 0,
            text: "Z".into(),
        };
        assert_eq!(adjust_range(base, &at_end, 0).end.column, 11);
        assert_eq!(adjust_range(base, &at_end, 3).end.column, 11);
        assert_eq!(adjust_range(base, &at_end, 1).end.column, 10);
        assert_eq!(adjust_range(base, &at_end, 2).end.column, 10);

        // Inserting a newline before the range shifts its line number and column.
        let nl = TextChange {
            range: Range {
                start: Position { line: 0, column: 2 },
                end: Position { line: 0, column: 2 },
            },
            range_offset: 2,
            range_length: 0,
            text: "\n  ".into(),
        };
        assert_eq!(
            adjust_range(base, &nl, 0),
            Range {
                start: Position { line: 1, column: 5 },
                end: Position { line: 1, column: 10 },
            }
        );
    }

    #[gpui::test]
    fn rpc_decorations_roundtrip_and_live_edit_tracking(cx: &mut gpui::TestAppContext) {
        use crate::exthost::{ExtHostGlobal, ExtHostService, ExtensionsGlobal, OutputChannels, OutputChannelsGlobal, fixture_ext_dir};
        use crate::scale::UiScale;
        use edoctsur_editor::Command;
        use edoctsur_exthost::host::{FakeHost, HostEvent, HostHandle, Request};
        use edoctsur_extensions::Extension;
        use gpui::AppContext;
        use std::sync::{Arc, Mutex};

        let host_slot: Arc<Mutex<Option<FakeHost>>> = Arc::new(Mutex::new(None));
        let slot_clone = Arc::clone(&host_slot);
        let svc = ExtHostService::with_starter(move |_cfg| {
            let (handle, rx, fake) = HostHandle::fake();
            *slot_clone.lock().unwrap() = Some(fake);
            Ok((handle, rx))
        });

        let ext = Extension {
            id: "acme.trailing".into(),
            dir: fixture_ext_dir("acme.trailing"),
            builtin: false,
            manifest: json!({
                "name": "trailing",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };

        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_theme(
                "extensions/theme-defaults/themes/2026-dark.json",
                "vs-dark",
            )));
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(vec![ext]));
            cx.set_global(OutputChannelsGlobal(oc.clone()));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "ti\u{1EBF}ng_vi\u{1EC7}t    \n").unwrap();

        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();

        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();

        let fake = host_slot.lock().unwrap().take().expect("fake host started");
        fake.send_event(HostEvent::Ready);
        vcx.run_until_parked();

        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());
        let ed_id = crate::exthost::documents::editor_id(&view);

        fake.send_event(HostEvent::Request(Request {
            req: 10,
            actor: "MainThreadTextEditors",
            method: "$registerTextEditorDecorationType".into(),
            args: vec![
                json!("acme.trailing"),
                json!("TextEditorDecorationType1"),
                json!({ "backgroundColor": "rgba(255,0,0,0.3)", "rangeBehavior": 1 }),
            ],
            buffers: vec![],
        }));
        fake.send_event(HostEvent::Request(Request {
            req: 11,
            actor: "MainThreadTextEditors",
            method: "$trySetDecorationsFast".into(),
            args: vec![
                json!(ed_id),
                json!("TextEditorDecorationType1"),
                json!([1, 12, 1, 15]),
            ],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let before = view.read_with(vcx, |v, cx| resolved(v, 0, cx));
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].cols, 11..14);

        // Type two characters at start of line 0: decoration shifts right by 2 columns.
        view.update(vcx, |v, cx| v.run(Command::Type("ab".into()), cx));
        vcx.run_until_parked();

        let shifted = view.read_with(vcx, |v, cx| resolved(v, 0, cx));
        assert_eq!(shifted.len(), 1);
        assert_eq!(shifted[0].cols, 13..16);

        // Removing the decoration type clears it from the view.
        fake.send_event(HostEvent::Request(Request {
            req: 12,
            actor: "MainThreadTextEditors",
            method: "$removeTextEditorDecorationType".into(),
            args: vec![json!("TextEditorDecorationType1")],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let after_remove = view.read_with(vcx, |v, cx| resolved(v, 0, cx));
        assert!(after_remove.is_empty());

        // A crash drops every editor's decorations (Code-OSS MainThreadTextEditors.dispose); a restarted host
        // numbering its types from 1 again must not bring the old ranges back.
        for (req, method, args) in [
            (13, "$registerTextEditorDecorationType", vec![json!("acme.trailing"), json!("TextEditorDecorationType1"), json!({ "backgroundColor": "#ff0000" })]),
            (14, "$trySetDecorationsFast", vec![json!(ed_id), json!("TextEditorDecorationType1"), json!([1, 12, 1, 15])]),
        ] {
            fake.send_event(HostEvent::Request(Request { req, actor: "MainThreadTextEditors", method: method.into(), args, buffers: vec![] }));
        }
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, cx| resolved(v, 0, cx)).len(), 1);
        fake.send_event(HostEvent::Exited { code: Some(1), stderr_tail: String::new() });
        vcx.run_until_parked();
        assert!(view.read_with(vcx, |v, _| v.decorations.is_empty()), "crash must clear editor decorations");
        let fake2 = host_slot.lock().unwrap().take().expect("restarted host");
        fake2.send_event(HostEvent::Ready);
        fake2.send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadTextEditors",
            method: "$registerTextEditorDecorationType".into(),
            args: vec![json!("acme.trailing"), json!("TextEditorDecorationType1"), json!({ "backgroundColor": "#00ff00" })],
            buffers: vec![],
        }));
        vcx.run_until_parked();
        assert!(view.read_with(vcx, |v, cx| resolved(v, 0, cx)).is_empty(), "old ranges came back under a reused key");
    }
}
