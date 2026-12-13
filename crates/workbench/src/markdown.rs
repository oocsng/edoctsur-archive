//! CommonMark rendering to gpui elements for hover and suggest details.
use crate::colors::{color, hsla};
use crate::editor_view::{EditorFont, SyntaxGlobal};
use crate::scale::ui_scale;
use edoctsur_syntax::{FontStyle, TokenStyle};
use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, InteractiveText, IntoElement, ParentElement,
    StatefulInteractiveElement, StrikethroughStyle, Styled, StyledText, TextRun, UnderlineStyle, Window, div, font, img,
    prelude::FluentBuilder, px, relative, rgba,
};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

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
    /// Images of one paragraph, side by side. Only from `parse_document`, as is `Table`, whose
    /// first row is the header.
    Images(Vec<Picture>),
    Table(Vec<Vec<Vec<Inline>>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picture {
    pub src: String,
    pub alt: String,
    /// The destination of the link around it.
    pub link: Option<String>,
    /// The `width` and `height` attributes of an `<img>`.
    pub width: Option<String>,
    pub height: Option<String>,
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

/// The value of `name` in the tag `tag`.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.match_indices(name).find(|(i, _)| lower[..*i].ends_with(char::is_whitespace))?.0;
    let value = tag[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
    let value = match quote {
        Some(quote) => value[1..].split(quote).next()?,
        None => value.split(|c: char| c.is_whitespace() || c == '>').next()?,
    };
    Some(value.replace("&amp;", "&"))
}

/// Each `<img>` in `html`, with the `<a href>` around it. `link` carries an `<a>` left open.
fn html_images(html: &str, link: &mut Option<String>) -> Vec<Picture> {
    let mut images = Vec::new();
    // `to_ascii_lowercase` keeps every byte offset.
    let lower = html.to_ascii_lowercase();
    for (at, _) in lower.match_indices('<') {
        let tag = html[at..].split('>').next().unwrap_or_default();
        let name = lower[at + 1..].split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default();
        match name {
            "a" => *link = attribute(tag, "href"),
            "/a" => *link = None,
            "img" => {
                if let Some(src) = attribute(tag, "src").filter(|s| !s.is_empty()) {
                    images.push(Picture {
                        src,
                        alt: attribute(tag, "alt").unwrap_or_default(),
                        link: link.clone(),
                        width: attribute(tag, "width"),
                        height: attribute(tag, "height"),
                    });
                }
            }
            _ => {}
        }
    }
    images
}

/// An image of its own: the paragraph it was in is split around it. `joinable`: nothing but space
/// since the last one, so this one goes beside it.
fn push_image(stack: &mut Vec<Container>, picture: Picture, joinable: &mut bool) {
    // A table cell is a paragraph inside the table.
    let cell = stack.len() > 1 && matches!(stack[stack.len() - 2], Container::Table(_));
    match stack.last_mut() {
        Some(Container::Paragraph(inlines)) if !cell => {
            let before = std::mem::take(inlines);
            stack.pop();
            if before.iter().any(|i| !i.text.trim().is_empty()) {
                push_block(stack, Block::Paragraph(before));
                *joinable = false;
            }
            add_image(stack, picture, joinable);
            stack.push(Container::Paragraph(Vec::new()));
        }
        Some(Container::Root(_) | Container::BlockQuote(_) | Container::Item { .. }) => add_image(stack, picture, joinable),
        // In a heading or a table cell only the text stands in for it.
        _ => push_inline(stack, Inline { text: picture.alt, bold: false, italic: false, code: false, link: picture.link }),
    }
}

fn add_image(stack: &mut [Container], picture: Picture, joinable: &mut bool) {
    let last = match stack.last_mut() {
        Some(Container::Root(blocks) | Container::BlockQuote(blocks)) => blocks.last_mut(),
        Some(Container::Item { blocks, loose_inlines }) if loose_inlines.iter().all(|i| i.text.trim().is_empty()) => {
            loose_inlines.clear();
            blocks.last_mut()
        }
        _ => None,
    };
    match last {
        Some(Block::Images(row)) if *joinable => row.push(picture),
        _ => push_block(stack, Block::Images(vec![picture])),
    }
    *joinable = true;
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
    let mut joinable = false;
    let mut html_link: Option<String> = None;
    let options = if document { Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH } else { Options::empty() };

    for event in Parser::new_ext(text, options) {
        if in_html_block > 0 {
            match event {
                Event::Start(Tag::HtmlBlock) => in_html_block += 1,
                Event::End(TagEnd::HtmlBlock) => {
                    in_html_block -= 1;
                    if document && in_html_block == 0 {
                        for picture in html_images(&std::mem::take(&mut html), &mut None) {
                            push_image(&mut stack, picture, &mut joinable);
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
                        let picture = Picture { src, alt, link: links.last().cloned(), width: None, height: None };
                        push_image(&mut stack, picture, &mut joinable);
                    }
                }
                _ => {}
            }
            continue;
        }

        // Another block ends the row of images; what is inside a paragraph doesn't.
        if matches!(&event, Event::Rule)
            || matches!(&event, Event::Start(tag) if !matches!(tag, Tag::Link { .. } | Tag::Image { .. } | Tag::Emphasis | Tag::Strong))
        {
            joinable = false;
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
                        && inlines.iter().any(|i| !i.text.trim().is_empty())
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
                for mut picture in html_images(&s, &mut html_link) {
                    picture.link = picture.link.or_else(|| links.last().cloned());
                    push_image(&mut stack, picture, &mut joinable);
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

type LinkHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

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
    /// Set for the Features tab: `code` spans are chips (`extensionEditor.css`), headings the
    /// browser's.
    chips: bool,
    /// Optional custom link handler (enables `command:` links too).
    on_link: Option<LinkHandler>,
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
            chips: false,
            on_link: None,
        }
    }
}

/// `.extension-editor code`: 90% monospace on a rounded ground.
pub(crate) fn code_chip(text: String, code_font: &EditorFont, size: f32, scale: f32) -> Div {
    div()
        .px(px(4. * scale))
        .py(px(scale))
        .rounded(px(4. * scale))
        .bg(rgba(0x8080802b))
        .font_family(code_font.font.family.clone())
        .text_size(px(size * 0.9))
        .child(text)
}

/// A line with chips in it: the plain text goes word by word so that it still wraps.
fn render_chips(inlines: &[Inline], code_font: &EditorFont, p: &RenderPalette) -> AnyElement {
    let size = BODY_FONT_SIZE * p.scale;
    let parts = inlines.iter().flat_map(|span| match span.code {
        true => vec![code_chip(span.text.clone(), code_font, size, p.scale)],
        false => span.text.split_inclusive(' ').map(|word| div().child(word.to_string())).collect(),
    });
    div().flex().flex_wrap().items_center().children(parts).into_any_element()
}

fn render_inlines(inlines: &[Inline], base_bold: bool, code_font: &EditorFont, p: &RenderPalette) -> AnyElement {
    if p.chips && inlines.iter().any(|i| i.code) {
        return render_chips(inlines, code_font, p);
    }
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
    let allow_command = p.on_link.is_some();
    for span in inlines {
        let end = at + span.text.len();
        if let Some(url) = span
            .link
            .as_ref()
            .filter(|u| openable(u) || (allow_command && u.starts_with("command:")))
        {
            ranges.push(at..end);
            targets.push(url.clone());
        }
        at = end;
    }
    if (p.document.is_none() && p.on_link.is_none()) || ranges.is_empty() {
        return styled.into_any_element();
    }
    let n = p.links.replace(p.links.get() + 1);
    let handler = p.on_link.clone();
    InteractiveText::new(("md-link", n), styled)
        .on_click(ranges, move |i, window, cx| match &handler {
            Some(on_link) => on_link(&targets[i], window, cx),
            None => cx.open_url(&targets[i]),
        })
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

/// A link a click may open.
fn openable(url: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|s| url.starts_with(s))
}

fn render_picture(picture: &Picture, p: &RenderPalette) -> AnyElement {
    // An HTML length: pixels, or a percentage of the line.
    let length = |value: &Option<String>| {
        let value = value.as_deref()?.trim();
        match value.strip_suffix('%') {
            Some(percent) => percent.parse::<f32>().ok().map(|n| relative(n / 100.)),
            None => value.trim_end_matches("px").parse::<f32>().ok().map(|n| px(n).into()),
        }
    };
    let percent = picture.width.as_deref().is_some_and(|w| w.trim().ends_with('%'));
    let shown = match p.document.as_ref().and_then(|images| images.get(&picture.src)) {
        Some(path) => {
            let mut image = img(path.clone()).max_w_full();
            if let Some(width) = length(&picture.width) {
                image = image.w(if percent { relative(1.) } else { width });
            }
            if let Some(height) = length(&picture.height) {
                image = image.h(height);
            }
            let selector = format!("ext-image:{}", picture.src);
            div().debug_selector(move || selector.clone()).max_w_full().child(image)
        }
        None => div().text_color(p.link).child(picture.alt.clone()),
    };
    let shown = match length(&picture.width).filter(|_| percent) {
        Some(width) => shown.w(width),
        None => shown,
    };
    let Some(url) = picture.link.clone().filter(|u| openable(u)) else { return shown.into_any_element() };
    let n = p.links.replace(p.links.get() + 1);
    shown.id(("md-image", n)).cursor_pointer().on_click(move |_, _, cx| cx.open_url(&url)).into_any_element()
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
                    (false, 3) if p.chips => 1.17,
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
            Block::Images(row) => div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4. * s))
                .text_size(px(body_size))
                .children(row.iter().map(|picture| render_picture(picture, p)))
                .into_any_element(),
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
            Block::Images(_) => body_lh,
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

/// A Features tab entry written in markdown.
pub(crate) fn render_feature(blocks: &[Block], code_font: &EditorFont, cx: &App) -> AnyElement {
    let palette = RenderPalette { fg: color(cx, "editor.foreground"), chips: true, ..RenderPalette::from_app(cx) };
    render_blocks(blocks, code_font, &palette, cx)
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

/// Renders inline markdown (e.g. status or notification text) with clickable `http(s)` / `command:` links.
pub(crate) fn render_inline_with_links(
    text: &str,
    code_font: &EditorFont,
    fg: Hsla,
    on_link: impl Fn(&str, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let blocks = parse(text);
    let palette = RenderPalette {
        fg,
        on_link: Some(Rc::new(on_link)),
        ..RenderPalette::from_app(cx)
    };
    if let [Block::Paragraph(inlines)] = blocks.as_slice() {
        return render_inlines(inlines, false, code_font, &palette);
    }
    render_blocks(&blocks, code_font, &palette, cx)
}

/// Strips markdown link/formatting syntax to plain text (for tooltips).
pub(crate) fn plain_text(text: &str) -> String {
    fn collect(blocks: &[Block], out: &mut String) {
        for block in blocks {
            match block {
                Block::Paragraph(inlines) | Block::Heading(_, inlines) => {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    for span in inlines {
                        out.push_str(&span.text);
                    }
                }
                Block::Code { code, .. } => out.push_str(code),
                Block::List { items, .. } => items.iter().for_each(|i| collect(i, out)),
                Block::Quote(inner) => collect(inner, out),
                Block::Rule | Block::Images(_) | Block::Table(_) => {}
            }
        }
    }
    let mut out = String::new();
    collect(&parse(text), &mut out);
    out
}

/// Parses a VS Code `command:<id>?<percent-encoded JSON>` URI.
pub(crate) fn parse_command_uri(url: &str) -> Option<(&str, Vec<serde_json::Value>)> {
    let rest = url.strip_prefix("command:")?;
    let (id, query) = match rest.split_once('?') {
        Some((id, q)) => (id, Some(q)),
        None => (rest, None),
    };
    if id.is_empty() {
        return None;
    }
    let args = match query {
        Some(q) if !q.is_empty() => {
            let decoded = percent_decode(q);
            match serde_json::from_str::<serde_json::Value>(&decoded).ok()? {
                serde_json::Value::Array(arr) => arr,
                other => vec![other],
            }
        }
        _ => Vec::new(),
    };
    Some((id, args))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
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
        let image = |src: &str, alt: &str| {
            Block::Images(vec![Picture { src: src.into(), alt: alt.into(), link: None, width: None, height: None }])
        };
        assert_eq!(blocks[1], image("one.png", "one"));
        assert_eq!(blocks[3], image("./two.png", "two"));
        let Block::Table(rows) = &blocks[4] else { panic!("{blocks:?}") };
        assert_eq!(rows[1][0][0].link.as_deref(), Some("https://example.com"));
        assert_eq!(parse(md).iter().filter(|b| matches!(b, Block::Images(_) | Block::Table(_))).count(), 0);
    }

    #[test]
    fn a_document_keeps_image_links_and_sizes_and_rows() {
        let md = "[![a](a.png)](https://example.invalid/a) [![b](b.png)](https://example.invalid/b)\n\ntext\n\n<p align=\"center\">\n<a href=\"https://example.invalid/c?x=1&amp;y=2\"><img src=\"c.png\" width=\"128\" height='32'></a>\n<img data-width=\"9\" src=\"d.png\" width=\"50%\">\n</p>\n\n| h |\n|---|\n| ![cell](e.png) |\n";
        let picture = |src: &str, alt: &str, link: Option<&str>, width: Option<&str>, height: Option<&str>| Picture {
            src: src.into(),
            alt: alt.into(),
            link: link.map(str::to_string),
            width: width.map(str::to_string),
            height: height.map(str::to_string),
        };
        let blocks = parse_document(md);
        assert_eq!(
            blocks[0],
            Block::Images(vec![
                picture("a.png", "a", Some("https://example.invalid/a"), None, None),
                picture("b.png", "b", Some("https://example.invalid/b"), None, None),
            ])
        );
        assert_eq!(
            blocks[2],
            Block::Images(vec![
                picture("c.png", "", Some("https://example.invalid/c?x=1&y=2"), Some("128"), Some("32")),
                picture("d.png", "", None, Some("50%"), None),
            ])
        );
        let Block::Table(rows) = &blocks[3] else { panic!("{blocks:?}") };
        assert_eq!(rows[1][0][0].text, "cell", "a cell keeps the image's text");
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

    #[test]
    fn command_uri_and_plain_text() {
        let uri = "command:workbench.action.openSettings?%5B%7B%22query%22%3A%22%40id%3Aextensions.allowed%22%7D%5D";
        assert_eq!(
            parse_command_uri(uri),
            Some(("workbench.action.openSettings", vec![serde_json::json!({"query": "@id:extensions.allowed"})]))
        );
        assert_eq!(parse_command_uri("command:workbench.action.openSettings"), Some(("workbench.action.openSettings", vec![])));
        assert_eq!(parse_command_uri("https://example.com"), None);
        assert_eq!(
            plain_text(&format!("This extension is disabled because it is not in the [allowed list]({uri})")),
            "This extension is disabled because it is not in the allowed list"
        );
    }
}
