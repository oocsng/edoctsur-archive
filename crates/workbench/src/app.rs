//! The workbench window: owns the layout state and places every part at its layout rectangle.
use crate::colors::{ThemeGlobal, color};
use crate::editor_view::EditorView;
use crate::explorer::ExplorerState;
use crate::keymap::command_for;
use crate::layout::*;
use edoctsur_editor::EditorState;
use edoctsur_theme::Theme;
use gpui::{
    App, Bounds, Context, Div, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, Keystroke, MouseButton, MouseMoveEvent, ParentElement,
    PathPromptOptions, Render, Stateful, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use std::borrow::Cow;
use std::path::PathBuf;

/// What the status bar shows about the active editor (filled in by the editor view).
#[derive(Clone, Debug, PartialEq)]
pub struct StatusInfo {
    pub line: u32,
    pub column: u32,
    pub spaces: u32,
    pub encoding: String,
    pub eol: &'static str,
    pub language: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Sash {
    Side,
    Panel,
}

pub struct Workbench {
    pub layout: LayoutState,
    pub folder: Option<PathBuf>,
    /// Name of the active editor's file, for the window title.
    pub active_file: Option<String>,
    pub activity: usize,
    pub open_menu: Option<usize>,
    pub panel_tab: usize,
    pub hover_activity: Option<usize>,
    pub explorer: Option<ExplorerState>,
    pub editor: Option<Entity<EditorView>>,
    pub status: Option<StatusInfo>,
    sash: Option<Sash>,
    focus: FocusHandle,
}

/// Modifiers in the order ctrl, alt, shift, then the key: the spelling KEYMAP uses.
pub(crate) fn keystroke_name(k: &Keystroke) -> String {
    let mut s = String::new();
    for (on, name) in [(k.modifiers.control, "ctrl-"), (k.modifiers.alt, "alt-"), (k.modifiers.shift, "shift-")] {
        if on {
            s += name;
        }
    }
    s + &k.key
}

pub(crate) fn at(r: Rect) -> Div {
    div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h))
}

impl Workbench {
    fn new(folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let wb = Self {
            layout: LayoutState::default(),
            explorer: folder.clone().map(|f| ExplorerState::new(f, cx)),
            editor: None,
            folder,
            active_file: None,
            activity: 0,
            open_menu: None,
            panel_tab: 0,
            hover_activity: None,
            status: None,
            sash: None,
            focus,
        };
        wb.update_title(window);
        wb
    }

    pub fn folder_name(&self) -> Option<String> {
        self.folder.as_ref().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    }

    /// VS Code's window.title format: `<file> - <folder> - <app>`, leaving out what is missing.
    pub fn title(&self) -> String {
        let parts = [self.active_file.clone(), self.folder_name(), Some("edoctsur".to_string())];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" - ")
    }

    pub fn update_title(&self, window: &mut Window) {
        window.set_window_title(&self.title());
    }

    /// Runs a command by its VS Code id; false when nothing here handles it.
    pub fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "workbench.action.toggleSidebarVisibility" => self.layout.sidebar_visible = !self.layout.sidebar_visible,
            "workbench.action.togglePanel" => self.layout.panel_visible = !self.layout.panel_visible,
            "workbench.view.explorer" => {
                self.activity = 0;
                self.layout.sidebar_visible = true;
            }
            "workbench.action.files.openFolder" => self.pick_folder(window, cx),
            "workbench.action.quit" => cx.quit(),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Opens a file in the editor area. Single editor for now; tabs and error notices come with Task 10.
    pub fn open_path(&mut self, path: PathBuf, _preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(buffer) = edoctsur_text::load(&path) else { return };
        self.active_file = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let editor = cx.new(|cx| EditorView::new(EditorState::new(buffer), Some(path), cx));
        window.focus(&editor.focus_handle(cx), cx);
        self.editor = Some(editor);
        self.update_title(window);
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |wb, window, cx| {
                    wb.folder = paths.into_iter().next();
                    wb.explorer = wb.folder.clone().map(|f| ExplorerState::new(f, cx));
                    wb.update_title(window);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" && self.open_menu.take().is_some() {
            cx.notify();
            return cx.stop_propagation();
        }
        if let Some(id) = command_for(&keystroke_name(&ev.keystroke))
            && self.run_command(id, window, cx)
        {
            cx.stop_propagation();
        }
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sash) = self.sash else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.sash = None;
            return;
        }
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        match sash {
            Sash::Side => resize_sidebar(w, &mut self.layout, f32::from(ev.position.x) - ACTIVITY_BAR_WIDTH),
            Sash::Panel => resize_panel(h, &mut self.layout, h - STATUS_BAR_HEIGHT - f32::from(ev.position.y)),
        }
        cx.notify();
    }

    /// A 4 px hit area centred on a part border; it lights up with sash.hoverBorder.
    fn sash(&self, id: &'static str, r: Rect, which: Sash, cx: &mut Context<Self>) -> Stateful<Div> {
        let hover = color(cx, "sash.hoverBorder");
        let base = at(r).id(id).hover(move |s| s.bg(hover)).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.sash = Some(which);
                cx.notify();
            }),
        );
        match which {
            Sash::Side => base.cursor_col_resize(),
            Sash::Panel => base.cursor_row_resize(),
        }
    }
}

impl Focusable for Workbench {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.status = self.editor.as_ref().map(|e| e.read(cx).status());
        let view = window.viewport_size();
        let parts = compute(f32::from(view.width), f32::from(view.height), &self.layout);
        let side_sash = parts.side_bar.map(|r| self.sash("side-sash", Rect { x: r.x + r.w - 2.0, y: r.y, w: 4.0, h: r.h }, Sash::Side, cx));
        let panel_sash = parts.panel.map(|r| self.sash("panel-sash", Rect { x: r.x, y: r.y - 2.0, w: r.w, h: 4.0 }, Sash::Panel, cx));
        div()
            .id("workbench")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(color(cx, "editor.background"))
            .text_color(color(cx, "foreground"))
            .font_family("Segoe UI")
            .text_size(px(13.))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.sash.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(self.render_activity_bar(parts.activity_bar, cx))
            .children(parts.side_bar.map(|r| self.render_side_bar(r, cx)))
            .child(at(parts.editor).bg(color(cx, "editor.background")).children(self.editor.clone()))
            .children(parts.panel.map(|r| self.render_panel(r, cx)))
            .child(self.render_status_bar(parts.status_bar, cx))
            .children(side_sash)
            .children(panel_sash)
            .child(self.render_title_bar(parts.title_bar, window, cx))
    }
}

pub fn run(folder: Option<PathBuf>) {
    // "edoctsur ." should show the folder's name, not "."; Windows' \\?\ prefix is dropped again.
    let folder = folder.map(|p| match p.canonicalize() {
        Ok(c) => PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\")),
        Err(_) => p,
    });
    let app = gpui_platform::application();
    app.run(move |cx: &mut App| {
        cx.text_system()
            .add_fonts(vec![Cow::Borrowed(include_bytes!("../../../assets/codicons/codicon.ttf").as_slice())])
            .expect("codicon.ttf is a valid font");
        // shortcut: the theme path is baked in at build time; installed builds need the themes bundled.
        let theme = Theme::load(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes/2026-dark.json")))
            .expect("the 2026 Dark theme loads");
        cx.set_global(ThemeGlobal(theme));
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(DEFAULT_WINDOW_W), px(DEFAULT_WINDOW_H)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("edoctsur".into()), appears_transparent: true, traffic_light_position: None }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Workbench::new(folder, window, cx)),
        )
        .detach();
        cx.activate(true);
    });
}
