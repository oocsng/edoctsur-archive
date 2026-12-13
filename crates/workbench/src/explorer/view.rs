use super::tree::FileTree;
use crate::app::Workbench;
use crate::colors::color;
use crate::context_menu::{ContextMenu, MenuEntry};
use crate::file_icons;
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use std::ops::Range;
use std::path::PathBuf;

pub struct ExplorerState {
    pub tree: FileTree,
    pub selected: usize,
    pub section_open: bool,
    hovered: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl ExplorerState {
    pub fn new(root: PathBuf, cx: &mut Context<Workbench>) -> Self {
        Self { tree: FileTree::open(root), selected: 0, section_open: true, hovered: false, scroll: UniformListScrollHandle::new(), focus: cx.focus_handle() }
    }
}

const INDENT: f32 = 8.0;
const TWISTIE: f32 = 16.0;

impl Workbench {
    pub(crate) fn render_explorer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.explorer {
            Some(_) => self.explorer_tree(cx).into_any_element(),
            None => self.explorer_welcome(cx).into_any_element(),
        }
    }

    fn explorer_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let (bg, hover, fg) = (color(cx, "button.background"), color(cx, "button.hoverBackground"), color(cx, "button.foreground"));
        div()
            .p(px(20. * s))
            .flex()
            .flex_col()
            .gap(px(12. * s))
            .child("You have not yet opened a folder.")
            .child(
                div()
                    .id("open-folder")
                    .h(px(26. * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(2. * s))
                    .bg(bg)
                    .text_color(fg)
                    .hover(move |s| s.bg(hover))
                    .child("Open Folder")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_command("workbench.action.files.openFolder", window, cx);
                    })),
            )
    }

    fn explorer_tree(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let name = self.folder_name().unwrap_or_default();
        let selector = format!("explorer-header:{name}");
        let hover_bg = color(cx, "list.hoverBackground");
        let (open, count, scroll, focus) = {
            let ex = self.explorer.as_ref().expect("explorer_tree is only called with an explorer");
            (ex.section_open, ex.tree.rows().len(), ex.scroll.clone(), ex.focus.clone())
        };
        let header = div()
            .id("explorer-header")
            .debug_selector(move || selector.clone())
            .h(px(EXPLORER_HEADER_HEIGHT * s))
            .flex_none()
            .mx(px(4. * s))
            .pl(px(4. * s))
            .rounded(px(4. * s))
            .flex()
            .items_center()
            .text_size(px(12. * s))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .bg(color(cx, "sideBar.background"))
            .text_color(color(cx, "sideBarSectionHeader.foreground"))
            .hover(move |s| s.bg(hover_bg))
            .child(icon(if open { "chevron-down" } else { "chevron-right" }, 16. * s, color(cx, "sideBarSectionHeader.foreground")).mx(px(2. * s)))
            .child(name)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(ex) = &mut this.explorer {
                    ex.section_open = !ex.section_open;
                }
                cx.notify();
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .when(open, |d| {
                d.child(
                    div()
                        .id("explorer-list")
                        .track_focus(&focus)
                        .flex_1()
                        .min_h_0()
                        .on_key_down(cx.listener(Self::explorer_key))
                        .on_hover(cx.listener(|this, over: &bool, _, cx| {
                            if let Some(ex) = &mut this.explorer {
                                ex.hovered = *over;
                            }
                            cx.notify();
                        }))
                        .child(
                            uniform_list("explorer-rows", count, cx.processor(|this, range: Range<usize>, window, cx| range.map(|i| this.explorer_row(i, window, cx)).collect::<Vec<_>>()))
                                .track_scroll(&scroll)
                                .size_full(),
                        ),
                )
            })
    }

    fn explorer_row(&self, i: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let ex = self.explorer.as_ref().expect("rows exist only with an explorer");
        let row = &ex.tree.rows()[i];
        let selected = ex.selected == i;
        let focused = ex.focus.contains_focused(window, cx);
        let (hover_bg, guide) = (color(cx, "list.hoverBackground"), color(cx, "tree.indentGuidesStroke"));
        let (sel_bg, sel_fg) = if focused {
            (color(cx, "list.activeSelectionBackground"), color(cx, "list.activeSelectionForeground"))
        } else {
            (color(cx, "list.inactiveSelectionBackground"), color(cx, "foreground"))
        };
        let path = row.path.clone();
        let is_dir = row.is_dir;
        let vsix = (!is_dir && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vsix"))).then(|| path.clone());
        let selector = format!("explorer-row:{}", row.name);
        let row_fg = if selected { sel_fg } else { color(cx, "foreground") };
        let file_icon = if is_dir { file_icons::folder_icon(cx, &row.name, row.expanded, row_fg) } else { file_icons::file_icon(cx, &row.name, row_fg) };
        // VS Code drops the twistie's space when the theme hides arrows, and for files when their icons take its place.
        let twistie = !file_icons::hides_explorer_arrows(cx) && (is_dir || !file_icons::aligns_icons_and_twisties(cx));
        let has_icon = file_icon.is_some();
        let guides = (0..row.depth).filter(|_| ex.hovered).map(move |d| {
            div().absolute().top_0().h_full().left(px(((d + 1) as f32 * INDENT + TWISTIE / 2.0) * s)).w(px(1.)).bg(guide)
        });
        div()
            .w_full()
            .h(px(LIST_ROW_HEIGHT * s))
            .px(px(4. * s))
            .child(
                div()
                    .id(("explorer-row", i))
                    .debug_selector(move || selector.clone())
                    .relative()
                    .size_full()
                    .rounded(px(4. * s))
                    .flex()
                    .items_center()
                    .pl(px((row.depth + 1) as f32 * INDENT * s))
                    .when(selected, |d| d.bg(sel_bg).text_color(sel_fg))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .children(guides)
                    .when(twistie, |d| {
                        // VS Code's twistie: 16 px plus 6 px after it, the chevron drawn 3 px right.
                        d.child(div().w(px(TWISTIE * s)).h(px(TWISTIE * s)).mr(px(6. * s)).flex_none().relative().left(px(3. * s)).when(is_dir, |d| {
                            d.child(icon(if row.expanded { "chevron-down" } else { "chevron-right" }, 16. * s, color(cx, "foreground")))
                        }))
                    })
                    .children(file_icon)
                    .child(div().when(has_icon, |d| d.pl(px(6. * s))).whitespace_nowrap().text_ellipsis().child(row.name.clone()))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.explorer_activate(i, path.clone(), is_dir, ev.click_count() >= 2, window, cx);
                    }))
                    .when_some(vsix, |d, file| {
                        d.on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            let file = file.clone();
                            let install = MenuEntry::Action {
                                label: "Install Extension VSIX".into(),
                                keys: None,
                                enabled: true,
                                run: std::rc::Rc::new(move |wb, window, cx| wb.install_vsix_files(vec![file.clone()], window, cx)),
                            };
                            this.show_context_menu(ContextMenu { at: ev.position, entries: vec![install], above: false, open_submenu: None, anchor: None }, cx);
                        }))
                    }),
            )
            .into_any_element()
    }

    /// A click on a row: select it; folders toggle, files open (a double click pins the tab).
    fn explorer_activate(&mut self, i: usize, path: PathBuf, is_dir: bool, pin: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ex) = &mut self.explorer else { return };
        ex.selected = i;
        window.focus(&ex.focus, cx);
        if is_dir {
            if !pin {
                ex.tree.toggle(&path);
            }
        } else {
            self.open_path(path, !pin, window, cx);
        }
        cx.notify();
    }

    fn explorer_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ex) = &mut self.explorer else { return };
        let n = ex.tree.rows().len();
        if n == 0 || ev.keystroke.modifiers.modified() {
            return;
        }
        let row = ex.tree.rows()[ex.selected.min(n - 1)].clone();
        match ev.keystroke.key.as_str() {
            "down" => ex.selected = (ex.selected + 1).min(n - 1),
            "up" => ex.selected = ex.selected.saturating_sub(1),
            "right" if row.is_dir && !row.expanded => ex.tree.toggle(&row.path),
            "right" if row.is_dir => ex.selected = (ex.selected + 1).min(n - 1),
            "left" if row.is_dir && row.expanded => ex.tree.toggle(&row.path),
            "left" => {
                // the nearest row above that is one level up
                if let Some(parent) = (0..ex.selected).rev().find(|&j| ex.tree.rows()[j].depth + 1 == row.depth) {
                    ex.selected = parent;
                }
            }
            "enter" if row.is_dir => ex.tree.toggle(&row.path),
            "enter" => {
                self.open_path(row.path.clone(), false, window, cx);
            }
            _ => return,
        }
        if let Some(ex) = &self.explorer {
            ex.scroll.scroll_to_item(ex.selected, ScrollStrategy::Nearest);
        }
        cx.stop_propagation();
        cx.notify();
    }
}
