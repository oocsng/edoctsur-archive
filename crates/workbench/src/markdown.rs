//! CommonMark rendering to gpui elements for hover and suggest details.
use crate::colors::{color, hsla};
use crate::editor_view::{EditorFont, SyntaxGlobal};
use crate::scale::ui_scale;
use edoctsur_syntax::{FontStyle, TokenStyle};
use gpui::{
    AnyElement, App, FontWeight, Hsla, InteractiveElement, InteractiveText, IntoElement, ParentElement,
    StrikethroughStyle, Styled, StyledText, TextRun, UnderlineStyle, div, font, img, prelude::FluentBuilder, px,
};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;

// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const BLOCK_MARGIN_Y: f32 = 8.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const LIST_PADDING_LEFT: f32 = 20.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const INLINE_CODE_RADIUS: f32 = 3.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HR_HEIGHT: f32 = 1.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HR_MARGIN_TOP: f32 = 4.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const LINE_HEIGHT_EM: f32 = 1.5;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HEADING_LINE_HEIGHT_EM: f32 = 1.1;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const CODE_BLOCK_PAD_Y: f32 = 4.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const CODE_BLOCK_PAD_X: f32 = 8.0;

const BODY_FONT_SIZE: f32 = 13.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inline {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    /// The destination of the link this text is in.
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Block {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code { lang: Option<String>, code: String },
    List { ordered: bool, start: u64, items: Vec<Vec<Block>> },
    Quote(Vec<Block>),
    Rule,
    /// Only from `parse_document`, as is `Table`, whose first row is the header.
    Image { src: String, alt: String },
    Table(Vec<Vec<Vec<Inline>>>),
}

enum Container {
    Root(Vec<Block>),
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    CodeBlock { lang: Option<String>, code: String },
    List { ordered: bool, start: u64, items: Vec<Vec<Block>> },
    Item { blocks: Vec<Block>, loose_inlines: Vec<Inline> },
    BlockQuote(Vec<Block>),
    Table(Vec<Vec<Vec<Inline>>>),
}

/// `(src, alt)` of each `<img>` in `html`.
fn img_tags(html: &str) -> Vec<(String, String)> {
    let attribute = |tag: &str, name: &str| {
        let lower = tag.to_ascii_lowercase();
        let at = lower.match_indices(name).find(|(i, _)| lower[..*i].ends_with(char::is_whitespace))?.0;
        let value = tag[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        Some(match quote {
            Some(quote) => value[1..].split(quote).next()?.to_string(),
            None => value.split(|c: char| c.is_whitespace() || c == '>').next()?.to_string(),
        })
    };
    // `to_ascii_lowercase` keeps every byte offset.
    html.to_ascii_lowercase()
        .match_indices("<img")
        .filter_map(|(at, _)| {
            let tag = html[at..].split('>').next()?;
            Some((attribute(tag, "src").filter(|s| !s.is_empty())?, attribute(tag, "alt").unwrap_or_default()))
        })
        .collect()
}

/// An image of its own: the paragraph it was in is split around it.
fn push_image(stack: &mut Vec<Container>, src: String, alt: String) {
    let image = Block::Image { src, alt: alt.clone() };
    match stack.last_mut() {
        Some(Container::Paragraph(inlines)) => {
            let before = std::mem::take(inlines);
            stack.pop();
            if before.iter().any(|i| !i.text.trim().is_empty()) {
                push_block(stack, Block::Paragraph(before));
            }
            push_block(stack, image);
            stack.push(Container::Paragraph(Vec::new()));
        }
        Some(Container::Root(_) | Container::BlockQuote(_) | Container::Item { .. }) => push_block(stack, image),
        // In a heading or a table cell only the text stands in for it.
        _ => push_inline(stack, Inline { text: alt, bold: false, italic: false, code: false, link: None }),
    }
}

fn push_inline_to_vec(out: &mut Vec<Inline>, inline: Inline) {
    if inline.text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.bold == inline.bold
        && last.italic == inline.italic
        && last.code == inline.code
        && last.link == inline.link
    {
        last.text.push_str(&inline.text);
        return;
    }
    out.push(inline);
}

fn flush_item_inlines(stack: &mut [Container]) {
    if let Some(Container::Item { blocks, loose_inlines }) = stack.last_mut()
        && !loose_inlines.is_empty()
    {
        blocks.push(Block::Paragraph(std::mem::take(loose_inlines)));
    }
}

fn push_block(stack: &mut [Container], block: Block) {
    match stack.last_mut() {
        Some(Container::Root(blocks) | Container::BlockQuote(blocks)) => blocks.push(block),
        Some(Container::Item { blocks, loose_inlines }) => {
            if !loose_inlines.is_empty() {
                blocks.push(Block::Paragraph(std::mem::take(loose_inlines)));
            }
            blocks.push(block);
        }
        _ => {}
    }
}

pub(crate) fn parse(text: &str) -> Vec<Block> {
    parse_with(text, false)
}

/// As `parse`, plus what a readme has: images (`<img>` too) and tables.
pub(crate) fn parse_document(text: &str) -> Vec<Block> {
    parse_with(text, true)
}

fn parse_with(text: &str, document: bool) -> Vec<Block> {
    let mut stack = vec![Container::Root(Vec::new())];
    let mut bold = 0u32;
    let mut italic = 0u32;
    let mut links: Vec<String> = Vec::new();
    let mut in_html_block = 0u32;
    let mut html = String::new();
    // `(src, alt)` while inside a markdown image.
    let mut image: Option<(String, String)> = None;
    let options = if document { Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH } else { Options::empty() };

    for event in Parser::new_ext(text, options) {
        if in_html_block > 0 {
            match event {
                Event::Start(Tag::HtmlBlock) => in_html_block += 1,
                Event::End(TagEnd::HtmlBlock) => {
                    in_html_block -= 1;
                    if document && in_html_block == 0 {
                        for (src, alt) in img_tags(&std::mem::take(&mut html)) {
                            push_image(&mut stack, src, alt);
                        }
                    }
                }
                Event::Html(s) | Event::Text(s) => html.push_str(&s),
                _ => {}
            }
            continue;
        }
        if let Some((_, alt)) = &mut image {
            match event {
                Event::Text(s) | Event::Code(s) => alt.push_str(&s),
                Event::End(TagEnd::Image) => {
                    if let Some((src, alt)) = image.take() {
                        push_image(&mut stack, src, alt);
                    }
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(tag) => match tag {
                Tag::HtmlBlock => in_html_block += 1,
                Tag::Paragraph => {
                    flush_item_inlines(&mut stack);
                    stack.push(Container::Paragraph(Vec::new()));
                }
                Tag::Heading { level, .. } => {
                    flush_item_inlines(&mut stack);
                    let lvl = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    stack.push(Container::Heading(lvl, Vec::new()));
                }
                Tag::CodeBlock(kind) => {
                    flush_item_inlines(&mut stack);
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            let s = info.trim();
                            (!s.is_empty()).then(|| s.to_string())
                        }
                        CodeBlockKind::Indented => None,
                    };
                    stack.push(Container::CodeBlock { lang, code: String::new() });
                }
                Tag::List(start) => {
                    flush_item_inlines(&mut stack);
                    stack.push(Container::List {
                        ordered: start.is_some(),
                        start: start.unwrap_or(1),
                        items: Vec::new(),
                    });
                }
                Tag::Item => {
                    stack.push(Container::Item { blocks: Vec::new(), loose_inlines: Vec::new() });
                }
                Tag::BlockQuote(_) => {
                    flush_item_inlines(&mut stack);
                    stack.push(Container::BlockQuote(Vec::new()));
                }
                Tag::Strong => bold += 1,
                Tag::Emphasis => italic += 1,
                Tag::Link { dest_url, .. } => links.push(dest_url.into_string()),
                Tag::Image { dest_url, .. } if document => image = Some((dest_url.into_string(), String::new())),
                Tag::Table(_) => {
                    flush_item_inlines(&mut stack);
                    stack.push(Container::Table(Vec::new()));
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(Container::Table(rows)) = stack.last_mut() {
                        rows.push(Vec::new());
                    }
                }
                Tag::TableCell => stack.push(Container::Paragraph(Vec::new())),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if let Some(Container::Paragraph(inlines)) = stack.pop()
                        && !inlines.is_empty()
                    {
                        push_block(&mut stack, Block::Paragraph(inlines));
                    }
                }
                TagEnd::Heading(_) => {
                    if let Some(Container::Heading(lvl, inlines)) = stack.pop()
                        && !inlines.is_empty()
                    {
                        push_block(&mut stack, Block::Heading(lvl, inlines));
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(Container::CodeBlock { lang, mut code }) = stack.pop() {
                        if code.ends_with('\n') {
                            code.pop();
                            if code.ends_with('\r') {
                                code.pop();
                            }
                        }
                        push_block(&mut stack, Block::Code { lang, code });
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Container::List { ordered, start, items }) = stack.pop()
                        && !items.is_empty()
                    {
                        push_block(&mut stack, Block::List { ordered, start, items });
                    }
                }
                TagEnd::Item => {
                    if let Some(Container::Item { mut blocks, loose_inlines }) = stack.pop() {
                        if !loose_inlines.is_empty() {
                            blocks.push(Block::Paragraph(loose_inlines));
                        }
                        if let Some(Container::List { items, .. }) = stack.last_mut() {
                            items.push(blocks);
                        }
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Container::BlockQuote(blocks)) = stack.pop()
                        && !blocks.is_empty()
                    {
                        push_block(&mut stack, Block::Quote(blocks));
                    }
                }
                TagEnd::Strong => bold = bold.saturating_sub(1),
                TagEnd::Emphasis => italic = italic.saturating_sub(1),
                TagEnd::Link => {
                    links.pop();
                }
                TagEnd::TableCell => {
                    if let Some(Container::Paragraph(cell)) = stack.pop()
                        && let Some(Container::Table(rows)) = stack.last_mut()
                        && let Some(row) = rows.last_mut()
                    {
                        row.push(cell);
                    }
                }
                TagEnd::Table => {
                    if let Some(Container::Table(rows)) = stack.pop() {
                        push_block(&mut stack, Block::Table(rows));
                    }
                }
                _ => {}
            },
            Event::Text(s) => {
                if let Some(Container::CodeBlock { code, .. }) = stack.last_mut() {
                    code.push_str(&s);
                } else {
                    let span = Inline {
                        text: s.into_string(),
                        bold: bold > 0,
                        italic: italic > 0,
                        code: false,
                        link: links.last().cloned(),
                    };
                    push_inline(&mut stack, span);
                }
            }
            Event::Code(s) => {
                let span = Inline {
                    text: s.into_string(),
                    bold: bold > 0,
                    italic: italic > 0,
                    code: true,
                    link: links.last().cloned(),
                };
                push_inline(&mut stack, span);
            }
            Event::SoftBreak => {
                if !matches!(stack.last(), Some(Container::CodeBlock { .. })) {
                    push_inline(
                        &mut stack,
                        Inline {
                            text: " ".to_string(),
                            bold: bold > 0,
                            italic: italic > 0,
                            code: false,
                            link: links.last().cloned(),
                        },
                    );
                }
            }
            Event::HardBreak => {
                if !matches!(stack.last(), Some(Container::CodeBlock { .. })) {
                    push_inline(
                        &mut stack,
                        Inline {
                            text: "\n".to_string(),
                            bold: bold > 0,
                            italic: italic > 0,
                            code: false,
                            link: links.last().cloned(),
                        },
                    );
                }
            }
            Event::Rule => {
                flush_item_inlines(&mut stack);
                push_block(&mut stack, Block::Rule);
            }
            Event::Html(s) | Event::InlineHtml(s) if document => {
                for (src, alt) in img_tags(&s) {
                    push_image(&mut stack, src, alt);
                }
            }
            _ => {}
        }
    }

    match stack.into_iter().next() {
        Some(Container::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

fn push_inline(stack: &mut [Container], span: Inline) {
    match stack.last_mut() {
        Some(Container::Paragraph(v) | Container::Heading(_, v)) => push_inline_to_vec(v, span),
        Some(Container::Item { loose_inlines, .. }) => push_inline_to_vec(loose_inlines, span),
        _ => {}
    }
}

struct RenderPalette {
    fg: Hsla,
    border: Hsla,
    link: Hsla,
    code_bg: Hsla,
    scale: f32,
    /// Set for a readme: bigger type, clickable links, and these images by their `src`.
    document: Option<HashMap<String, PathBuf>>,
    /// Numbers the clickable texts.
    links: Cell<usize>,
}

impl RenderPalette {
    fn from_app(cx: &App) -> Self {
        Self {
            fg: color(cx, "editorHoverWidget.foreground"),
            border: color(cx, "editorHoverWidget.border"),
            link: color(cx, "textLink.foreground"),
            code_bg: color(cx, "textCodeBlock.background"),
            scale: ui_scale(cx),
            document: None,
            links: Cell::new(0),
        }
    }
}

fn render_inlines(inlines: &[Inline], base_bold: bool, code_font: &EditorFont, p: &RenderPalette) -> AnyElement {
    let mut text = String::new();
    let mut runs = Vec::with_capacity(inlines.len());
    let ui_font = font("Segoe UI");

    for span in inlines {
        if span.text.is_empty() {
            continue;
        }
        let mut f = if span.code { code_font.font.clone() } else { ui_font.clone() };
        if base_bold || span.bold {
            f.weight = FontWeight::BOLD;
        }
        if span.italic {
            f.style = gpui::FontStyle::Italic;
        }
        let color = if span.link.is_some() { p.link } else { p.fg };
        let background_color = span.code.then_some(p.code_bg);
        text.push_str(&span.text);
        runs.push(TextRun {
            len: span.text.len(),
            font: f,
            color,
            background_color,
            underline: None,
            strikethrough: None,
        });
    }

    let styled = StyledText::new(text).with_runs(runs);
    let mut ranges = Vec::new();
    let mut targets = Vec::new();
    let mut at = 0;
    for span in inlines {
        let end = at + span.text.len();
        if let Some(url) = span.link.as_ref().filter(|u| ["http://", "https://", "mailto:"].iter().any(|s| u.starts_with(s))) {
            ranges.push(at..end);
            targets.push(url.clone());
        }
        at = end;
    }
    if p.document.is_none() || ranges.is_empty() {
        return styled.into_any_element();
    }
    let n = p.links.replace(p.links.get() + 1);
    InteractiveText::new(("md-link", n), styled)
        .on_click(ranges, move |i, _, cx| cx.open_url(&targets[i]))
        .into_any_element()
}

fn token_text_run(code_font: &EditorFont, len: usize, style: TokenStyle) -> TextRun {
    let fg = hsla(style.foreground);
    let has = |s| style.font_style.contains(s);
    let mut f = code_font.font.clone();
    if has(FontStyle::BOLD) {
        f.weight = FontWeight::BOLD;
    }
    if has(FontStyle::ITALIC) {
        f.style = gpui::FontStyle::Italic;
    }
    TextRun {
        len,
        font: f,
        color: fg,
        background_color: None,
        underline: has(FontStyle::UNDERLINE).then(|| UnderlineStyle {
            thickness: px(1.0),
            color: Some(fg),
            wavy: false,
        }),
        strikethrough: has(FontStyle::STRIKETHROUGH).then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: Some(fg),
        }),
    }
}

fn render_code_block(lang: Option<&str>, code: &str, code_font: &EditorFont, p: &RenderPalette, cx: &App) -> AnyElement {
    let tokenized = lang.and_then(|l| cx.try_global::<SyntaxGlobal>().and_then(|s| s.0.tokenize_code(l, code)));
    let raw_lines: Vec<&str> = code.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();

    let children: Vec<AnyElement> = raw_lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if line.is_empty() {
                return div().h(px(code_font.line_height)).into_any_element();
            }
            let runs = match tokenized.as_ref().and_then(|lines| lines.get(i)) {
                Some(toks) if !toks.is_empty() => toks
                    .iter()
                    .map(|&(len, style)| token_text_run(code_font, len, style))
                    .collect(),
                _ => vec![TextRun {
                    len: line.len(),
                    font: code_font.font.clone(),
                    color: p.fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
            };
            div()
                .w_full()
                .child(StyledText::new((*line).to_string()).with_runs(runs))
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .bg(p.code_bg)
        .rounded(px(INLINE_CODE_RADIUS * p.scale))
        .px(px(CODE_BLOCK_PAD_X * p.scale))
        .py(px(CODE_BLOCK_PAD_Y * p.scale))
        .font_family(code_font.font.family.clone())
        .text_size(px(code_font.size))
        .line_height(px(code_font.line_height))
        .children(children)
        .into_any_element()
}

fn render_blocks(blocks: &[Block], code_font: &EditorFont, p: &RenderPalette, cx: &App) -> AnyElement {
    let s = p.scale;
    // `DEFAULT_MARKDOWN_STYLES`: 14px on 22px lines, headings 2, 1.5 and 1.25 em.
    let document = p.document.is_some();
    let body_size = if document { 14.0 } else { BODY_FONT_SIZE } * s;
    let body_lh = if document { 22.0 * s } else { body_size * LINE_HEIGHT_EM };

    let children: Vec<AnyElement> = blocks
        .iter()
        .map(|block| match block {
            Block::Paragraph(inlines) => div()
                .w_full()
                .text_size(px(body_size))
                .line_height(px(body_lh))
                .child(render_inlines(inlines, false, code_font, p))
                .into_any_element(),
            Block::Heading(level, inlines) => {
                let mult = match (document, level) {
                    (true, 1) => 2.0,
                    (true, 2) => 1.5,
                    (true, 3) => 1.25,
                    (false, 1) => 1.35,
                    (false, 2) => 1.2,
                    (false, 3) => 1.1,
                    _ => 1.0,
                };
                let size = body_size * mult;
                let ruled = document && *level == 1;
                div()
                    .w_full()
                    .text_size(px(size))
                    .line_height(px(size * if document { 1.2 } else { HEADING_LINE_HEIGHT_EM }))
                    .when(ruled, |d| d.pb(px(size * 0.3)).border_b_1().border_color(p.fg.opacity(0.18)))
                    .child(render_inlines(inlines, !document || *level > 3, code_font, p))
                    .into_any_element()
            }
            Block::Image { src, alt } => match p.document.as_ref().and_then(|images| images.get(src)) {
                Some(path) => {
                    let selector = format!("ext-image:{src}");
                    div().debug_selector(move || selector.clone()).child(img(path.clone()).max_w_full()).into_any_element()
                }
                None => div().text_size(px(body_size)).text_color(p.link).child(alt.clone()).into_any_element(),
            },
            Block::Table(rows) => div()
                .w_full()
                .flex()
                .flex_col()
                .text_size(px(body_size))
                .line_height(px(body_lh))
                .children(rows.iter().enumerate().map(|(row, cells)| {
                    div()
                        .flex()
                        .when(row == 0, |d| d.border_b_1().border_color(p.fg.opacity(0.69)))
                        .when(row > 1, |d| d.border_t_1().border_color(p.fg.opacity(0.18)))
                        .children(cells.iter().map(|cell| {
                            div().flex_1().min_w_0().px(px(10. * s)).py(px(5. * s)).child(render_inlines(cell, row == 0, code_font, p))
                        }))
                }))
                .into_any_element(),
            Block::Code { lang, code } => render_code_block(lang.as_deref(), code, code_font, p, cx),
            Block::List { ordered, start, items } => {
                let rows: Vec<AnyElement> = items
                    .iter()
                    .enumerate()
                    .map(|(idx, item_blocks)| {
                        let marker = if *ordered {
                            format!("{}. ", start + idx as u64)
                        } else {
                            "\u{2022} ".to_string()
                        };
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_start()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(body_size))
                                    .line_height(px(body_lh))
                                    .child(marker),
                            )
                            .child(div().flex_1().min_w_0().child(render_blocks(item_blocks, code_font, p, cx)))
                            .into_any_element()
                    })
                    .collect();
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .pl(px(LIST_PADDING_LEFT * s))
                    .gap(px(2.0 * s))
                    .children(rows)
                    .into_any_element()
            }
            Block::Quote(inner) => div()
                .w_full()
                .pl(px(CODE_BLOCK_PAD_X * s))
                .border_l_2()
                .border_color(p.border)
                .child(render_blocks(inner, code_font, p, cx))
                .into_any_element(),
            Block::Rule => div()
                .w_full()
                .h(px(HR_HEIGHT))
                .mt(px(HR_MARGIN_TOP * s))
                .bg(p.border)
                .into_any_element(),
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(BLOCK_MARGIN_Y * s))
        .text_color(p.fg)
        .children(children)
        .into_any_element()
}

fn estimate_blocks_height(blocks: &[Block], inner_w: f32, scale: f32, code_font: &EditorFont) -> f32 {
    let body_size = BODY_FONT_SIZE * scale;
    let body_lh = body_size * LINE_HEIGHT_EM;
    let char_w = (body_size * 0.55).max(1.0);
    let mut h = 0.0;
    for (i, block) in blocks.iter().enumerate() {
        if i > 0 {
            h += BLOCK_MARGIN_Y * scale;
        }
        h += match block {
            Block::Paragraph(inlines) => {
                let chars: usize = inlines.iter().map(|s| s.text.chars().count()).sum();
                let lines = ((chars.max(1) as f32 * char_w) / inner_w).ceil().max(1.0);
                lines * body_lh
            }
            Block::Heading(level, inlines) => {
                let mult = match level {
                    1 => 1.35,
                    2 => 1.2,
                    3 => 1.1,
                    _ => 1.0,
                };
                let size = body_size * mult;
                let chars: usize = inlines.iter().map(|s| s.text.chars().count()).sum();
                let lines = ((chars.max(1) as f32 * (size * 0.55)) / inner_w).ceil().max(1.0);
                lines * size * HEADING_LINE_HEIGHT_EM
            }
            Block::Code { code, .. } => {
                let line_count = code.split('\n').count().max(1) as f32;
                line_count * code_font.line_height + CODE_BLOCK_PAD_Y * 2.0 * scale
            }
            Block::List { items, .. } => {
                let sub_w = (inner_w - LIST_PADDING_LEFT * scale).max(60.0);
                let mut lh = 0.0;
                for (j, item) in items.iter().enumerate() {
                    if j > 0 {
                        lh += 2.0 * scale;
                    }
                    lh += estimate_blocks_height(item, sub_w, scale, code_font);
                }
                lh
            }
            Block::Quote(inner) => {
                let sub_w = (inner_w - CODE_BLOCK_PAD_X * scale).max(60.0);
                estimate_blocks_height(inner, sub_w, scale, code_font)
            }
            Block::Rule => HR_HEIGHT + HR_MARGIN_TOP * scale,
            Block::Image { .. } => body_lh,
            Block::Table(rows) => rows.len() as f32 * body_lh,
        };
    }
    h
}

pub(crate) fn estimate_height(text: &str, inner_w: f32, scale: f32, code_font: &EditorFont) -> f32 {
    let blocks = parse(text);
    estimate_blocks_height(&blocks, inner_w, scale, code_font)
}

/// Renders CommonMark text to a gpui element for hover and suggest details widgets.
pub fn render(text: &str, code_font: &EditorFont, cx: &App) -> AnyElement {
    let blocks = parse(text);
    let palette = RenderPalette::from_app(cx);
    render_blocks(&blocks, code_font, &palette, cx)
}

/// A readme or changelog, with `images` by their `src` as `parse_document` gives it.
pub(crate) fn render_document(blocks: &[Block], images: HashMap<String, PathBuf>, code_font: &EditorFont, cx: &App) -> AnyElement {
    let palette = RenderPalette {
        fg: color(cx, "editor.foreground"),
        border: color(cx, "textBlockQuote.border"),
        document: Some(images),
        ..RenderPalette::from_app(cx)
    };
    render_blocks(blocks, code_font, &palette, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::Syntax;

    #[test]
    fn markdown_blocks_and_inline_styles() {
        let md = "\
Hello **bold** and *italic* and `code` with [a link](https://example.com).

```rust
fn main() { let x = 1; }
```

- first item
- second item

---
";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 4, "expected paragraph, code block, list, rule; got {blocks:?}");

        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("expected paragraph, got {:?}", blocks[0]);
        };
        assert!(inlines.iter().any(|i| i.text == "bold" && i.bold && !i.italic && !i.code));
        assert!(inlines.iter().any(|i| i.text == "italic" && i.italic && !i.bold && !i.code));
        assert!(inlines.iter().any(|i| i.text == "code" && i.code));
        assert!(inlines.iter().any(|i| i.text == "a link" && i.link.is_some()));

        let Block::Code { lang, code } = &blocks[1] else {
            panic!("expected code block, got {:?}", blocks[1]);
        };
        assert_eq!(lang.as_deref(), Some("rust"));
        assert_eq!(code, "fn main() { let x = 1; }");

        // Verify fenced rust code tokenizes with Syntax's TextMate grammar.
        let res = crate::resources::resources_dir();
        let theme = edoctsur_theme::Theme::load(
            &res.join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        let (exts, _) = edoctsur_extensions::scan(&[(res.join("extensions"), true)]);
        let syntax = Syntax::new(&edoctsur_extensions::contributions(&exts), &theme);
        let tokenized = syntax.tokenize_code("rust", code).expect("rust grammar should tokenize");
        assert_eq!(tokenized.len(), 1);
        assert!(
            tokenized[0].len() > 2,
            "expected multiple syntax-colored runs for rust fence, got {:?}",
            tokenized[0]
        );

        let Block::List { ordered, items, .. } = &blocks[2] else {
            panic!("expected list, got {:?}", blocks[2]);
        };
        assert!(!ordered);
        assert_eq!(items.len(), 2);

        assert_eq!(blocks[3], Block::Rule);
    }

    #[test]
    fn a_document_keeps_images_and_tables() {
        let md = "a ![one](one.png) b\n\n<p><img alt='two' src=\"./two.png\"></p>\n\n| h |\n|---|\n| [c](https://example.com) |\n";
        let blocks = parse_document(md);
        let image = |src: &str, alt: &str| Block::Image { src: src.into(), alt: alt.into() };
        assert_eq!(blocks[1], image("one.png", "one"));
        assert_eq!(blocks[3], image("./two.png", "two"));
        let Block::Table(rows) = &blocks[4] else { panic!("{blocks:?}") };
        assert_eq!(rows[1][0][0].link.as_deref(), Some("https://example.com"));
        assert_eq!(parse(md).iter().filter(|b| matches!(b, Block::Image { .. } | Block::Table(_))).count(), 0);
    }

    #[test]
    fn markdown_drops_html() {
        let md = "\
<div>block html</div>

Before <span class=\"x\">inline</span> <!-- comment --> after.

<script>alert(1)</script>
";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 1, "only the paragraph should remain, got {blocks:?}");
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("expected paragraph, got {:?}", blocks[0]);
        };
        let joined: String = inlines.iter().map(|i| i.text.as_str()).collect();
        assert!(!joined.contains('<'), "HTML tags must be dropped, got {joined:?}");
        assert!(!joined.contains("div"), "block HTML must be dropped, got {joined:?}");
        assert!(!joined.contains("script"), "script HTML must be dropped, got {joined:?}");
        assert!(joined.contains("Before"));
        assert!(joined.contains("inline"));
        assert!(joined.contains("after."));
    }
}
