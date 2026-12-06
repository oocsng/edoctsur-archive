mod input;
mod scroll;
mod text_line;

use gpui::{
    App, Application, Bounds, Context, Entity, Focusable, IntoElement, Render, ScrollStrategy, SharedString, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size, uniform_list,
};
use input::LineInput;
use scroll::FrameStats;
use std::time::{Duration, Instant};

const LINES: usize = 100_000;
const WANTED_FONT: &str = "JetBrainsMono Nerd Font";
const FALLBACK_FONT: &str = "Consolas";
const AUTOSCROLL: Duration = Duration::from_secs(10);

struct Viewer {
    scroll: UniformListScrollHandle,
    font: SharedString,
    autoscroll: bool,
    main_start: Instant,
    first_render_ms: Option<f64>,
    last_render: Option<Instant>,
    scroll_start: Option<Instant>,
    line: usize,
    stats: FrameStats,
    input: Entity<LineInput>,
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if self.first_render_ms.is_none() {
            let ms = self.main_start.elapsed().as_secs_f64() * 1000.0;
            self.first_render_ms = Some(ms);
            println!("first render: {ms:.1} ms after main()");
        }
        if self.autoscroll {
            let started = *self.scroll_start.get_or_insert(now);
            if let Some(prev) = self.last_render {
                self.stats.record((now - prev).as_secs_f64() * 1000.0);
            }
            if now - started >= AUTOSCROLL {
                println!(
                    "frames: {}  p50: {:.2} ms  p95: {:.2} ms  max: {:.2} ms",
                    self.stats.samples.len(),
                    self.stats.percentile(0.5),
                    self.stats.percentile(0.95),
                    self.stats.max()
                );
                cx.quit();
            } else {
                // One line per frame: the next frame is requested from inside this one.
                self.line = (self.line + 1).min(LINES - 1);
                self.scroll.scroll_to_item(self.line, ScrollStrategy::Top);
                window.request_animation_frame();
            }
        }
        self.last_render = Some(now);

        let font = self.font.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x1f1f1f))
            .text_color(rgb(0xcccccc))
            .font_family(font)
            .text_size(px(14.))
            .child(
                div()
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(0x3c3c3c))
                    .child(self.input.clone()),
            )
            .child(
                uniform_list("lines", LINES, |range, _window, _cx| {
                    range
                        .map(|i| {
                            div()
                                .h(px(22.))
                                .line_height(px(22.))
                                .px(px(8.))
                                .child(format!("{i:>6}  let x = a -> b != c => d;  // tiếng việt"))
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(self.scroll.clone())
                .flex_1(),
            )
    }
}

fn main() {
    let main_start = Instant::now();
    let autoscroll = std::env::args().any(|a| a == "--autoscroll");
    let app = Application::new();
    println!("startup: Application::new returned at {:.1} ms", main_start.elapsed().as_secs_f64() * 1000.0);
    app.run(move |cx: &mut App| {
        println!("startup: run callback at {:.1} ms", main_start.elapsed().as_secs_f64() * 1000.0);
        let font: SharedString = if cx.text_system().all_font_names().iter().any(|n| n == WANTED_FONT) {
            WANTED_FONT.into()
        } else {
            println!("font {WANTED_FONT} not found, falling back to {FALLBACK_FONT}");
            FALLBACK_FONT.into()
        };
        println!("font: {font} (checked at {:.1} ms)", main_start.elapsed().as_secs_f64() * 1000.0);
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("edoctsur spike".into()), ..Default::default() }),
                ..Default::default()
            },
            |window, cx| {
                println!("startup: window created at {:.1} ms", main_start.elapsed().as_secs_f64() * 1000.0);
                let input = cx.new(LineInput::new);
                window.focus(&input.focus_handle(cx));
                cx.new(|_cx| Viewer {
                    scroll: UniformListScrollHandle::new(),
                    font,
                    autoscroll,
                    main_start,
                    first_render_ms: None,
                    last_render: None,
                    scroll_start: None,
                    line: 0,
                    stats: FrameStats { samples: vec![] },
                    input,
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
