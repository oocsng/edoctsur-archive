//! Probe: do ligatures shape, and where does startup time go.
//! Usage: spike-gpui-probe [--font NAME] [--startup]
use gpui::{
    App, Bounds, Context, FontFeatures, IntoElement, Render, SharedString, TextRun, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
mod win_timing;
use std::sync::Arc;
use std::time::Instant;

fn feats(list: &[(&str, u32)]) -> FontFeatures {
    FontFeatures(Arc::new(list.iter().map(|(t, v)| (t.to_string(), *v)).collect()))
}

/// Glyph ids and x positions of `text` shaped at 14 px.
fn shape(window: &Window, family: &str, features: FontFeatures, text: &str) -> Vec<(String, f32)> {
    let mut font = gpui::font(SharedString::from(family.to_string()));
    font.features = features;
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(14.), &[run], None);
    line.runs.iter().flat_map(|r| r.glyphs.iter().map(|g| (format!("{:?}", g.id), f32::from(g.position.x)))).collect()
}

fn ids(g: &[(String, f32)]) -> Vec<String> {
    g.iter().map(|(i, _)| i.clone()).collect()
}

fn ligature_probe(window: &Window, family: &str) {
    let variants: [(&str, FontFeatures); 3] = [
        ("default", FontFeatures::default()),
        ("explicit calt+liga+clig", feats(&[("calt", 1), ("liga", 1), ("clig", 1)])),
        ("disable_ligatures", FontFeatures::disable_ligatures()),
    ];
    for (name, f) in variants {
        println!("features: {name}");
        for pair in ["->", "!=", "=>", "==", "www"] {
            let whole = shape(window, family, f.clone(), pair);
            let mut parts = vec![];
            for c in pair.chars() {
                parts.extend(ids(&shape(window, family, f.clone(), &c.to_string())));
            }
            let lig = ids(&whole) != parts;
            println!("  {pair:>4}: whole {:?}  parts {:?}  ligature: {}", whole, parts, if lig { "yes" } else { "no" });
        }
    }
}

struct Probe {
    start: Instant,
    quit_after_first: bool,
    seen: bool,
    show: Option<SharedString>,
}

impl Render for Probe {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.seen {
            self.seen = true;
            println!("startup: first render at {:.1} ms", self.start.elapsed().as_secs_f64() * 1000.0);
            if self.quit_after_first {
                cx.defer(|cx| cx.quit());
            }
        }
        if let Some(font) = self.show.clone() {
            let line = "a -> b != c => d == e";
            let rows: [(&str, FontFeatures); 3] = [
                ("default features", FontFeatures::default()),
                ("explicit calt+liga+clig", feats(&[("calt", 1), ("liga", 1), ("clig", 1)])),
                ("disable_ligatures", FontFeatures::disable_ligatures()),
            ];
            return div().size_full().bg(rgb(0x1f1f1f)).text_color(rgb(0xcccccc)).p(px(10.)).text_size(px(28.)).font_family(font).children(
                rows.into_iter().map(|(name, f)| {
                    let mut d = div().h(px(60.));
                    d.text_style().font_features = Some(f);
                    d.child(format!("{line}   [{name}]"))
                }),
            );
        }
        div().size_full().bg(rgb(0x1f1f1f))
    }
}

fn main() {
    let start = Instant::now();
    if std::env::args().any(|a| a == "--win-timing") {
        return win_timing::run();
    }
    let args: Vec<String> = std::env::args().collect();
    let font = args.iter().position(|a| a == "--font").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "JetBrainsMono Nerd Font".into());
    let startup = args.iter().any(|a| a == "--startup");
    let headless = args.iter().any(|a| a == "--headless");
    let app = if headless { gpui_platform::headless() } else { gpui_platform::application() };
    println!("startup: Application::{} returned at {:.1} ms", if headless { "headless" } else { "new" }, start.elapsed().as_secs_f64() * 1000.0);
    let args2 = args.clone();
    app.run(move |cx: &mut App| {
        let args = args2;
        println!("startup: run callback at {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
        if headless {
            cx.quit();
            return;
        }
        let has = cx.text_system().all_font_names().iter().any(|n| *n == font);
        println!("font {font:?} installed: {has}");
        let show = args.iter().any(|a| a == "--show");
        let bounds = if show { Bounds::new(gpui::point(px(20.), px(20.)), size(px(1100.), px(260.))) } else { Bounds::centered(None, size(px(400.), px(300.)), cx) };
        cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |window, cx| {
            if !startup {
                ligature_probe(window, &font);
            }
            println!("startup: window created at {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
            cx.new(|_| Probe { start, quit_after_first: !show, seen: false, show: show.then(|| SharedString::from(font.clone())) })
        })
        .detach();
    });
}
