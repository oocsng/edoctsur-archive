//! The view's title actions and their "..." menu (Code-OSS `ViewContainerTitle`).
use super::{Pane, installed_global, item, menu_of, toggle_item, unavailable};
use crate::app::Workbench;
use crate::colors::color;
use crate::context_menu::MenuEntry;
use crate::dialog::show_dialog;
use crate::context_menu::{ContextMenu, MenuAnchor};
use crate::extensions::{InstalledExtensions, auto_update_all, bisecting, set_listed, stored_ids};
use crate::find_widget::tooltip;
use crate::panel::bounds_probe;
use crate::icons::icon;
use crate::notifications::{NotificationAction, Severity};
use crate::scale::ui_scale;
use gpui::{App, Bounds, Context, IntoElement, Pixels, Point, Window, div, prelude::*, px};
use std::cell::Cell;
use std::rc::Rc;
use std::collections::HashSet;

/// The default view's panes the "Views" submenu toggles: `(title, shown unless toggled)`.
const VIEWS: [(&str, bool); 4] = [("Installed", true), ("Recommended", true), ("Enabled", false), ("Disabled", false)];
/// Code-OSS `ExtensionsConfigurationInitialContent`.
const EXTENSIONS_JSON: &str = r#"{
	// See https://go.microsoft.com/fwlink/?LinkId=827846 to learn about workspace recommendations.
	// Extension identifier format: ${publisher}.${name}. Example: vscode.csharp

	// List of extensions which should be recommended for users of this workspace.
	"recommendations": [
		
	],
	// List of extensions recommended by VS Code that should not be recommended for users of this workspace.
	"unwantedRecommendations": [
		
	]
}"#;
/// Global storage: the views toggled away from their default.
const TOGGLED_KEY: &str = "workbench.view.extensions.toggledViews";

/// Whether the default view shows the pane titled `title`.
pub(super) fn view_shown(title: &str, toggled: &HashSet<String>) -> bool {
    VIEWS.iter().find(|(view, _)| *view == title).is_none_or(|(view, by_default)| *by_default != toggled.contains(&view.to_lowercase()))
}

pub(super) fn toggled_views(cx: &App) -> HashSet<String> {
    stored_ids(TOGGLED_KEY, cx)
}

impl Workbench {
    pub(crate) fn render_extension_title_actions(&self, lone: Option<Pane>, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let fg = color(cx, "sideBarTitle.foreground");
        let hover = color(cx, "toolbar.hoverBackground");
        let menu_open = self.context_menu.as_ref().and_then(|m| m.anchor).is_some_and(|a| a.owner == "ext-more");
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let button = |id: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(22. * s))
                .rounded(px(4. * s))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .when(!menu_open, |d| d.tooltip(tooltip(label)))
                .child(icon(glyph, 16. * s, fg))
        };
        div()
            .ml_auto()
            .pr(px(8. * s))
            .flex()
            .gap(px(2. * s))
            .children(lone.and_then(|pane| self.render_pane_actions(pane, cx)))
            .child(button("ext-refresh", "refresh", "Refresh").on_click(cx.listener(|wb, _, _, cx| wb.refresh_extensions(cx))))
            .child(
                button("ext-more", "ellipsis", "Views and More Actions...")
                    .when(menu_open, |d| d.bg(hover))
                    .child(bounds_probe(bounds.clone()))
                    .on_click(cx.listener(move |wb, ev: &gpui::ClickEvent, _, cx| {
                        wb.open_extension_view_menu(ev.position(), bounds.get(), cx)
                    })),
            )
    }

    /// "Install Workspace Recommended Extensions", one after another so that shared
    /// dependencies aren't installed twice at once.
    pub(super) fn install_recommended_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let here = installed.read(cx).all();
        let ids: Vec<String> = self.extensions.recommended.1.iter()
            .filter(|id| unavailable(id).is_none() && !here.iter().any(|e| &e.id == *id))
            .cloned()
            .collect();
        if ids.is_empty() {
            self.notify(Severity::Info, "There are no extensions to install.", vec![], window, cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            for id in ids {
                let Ok(task) = this.update(cx, |_, cx| installed.update(cx, |s, cx| s.install_id(&id, false, cx))) else { return };
                if let Err(error) = task.await {
                    let _ = this.update_in(cx, |wb, window, cx| {
                        wb.notify(Severity::Error, format!("{id}: {error}"), vec![], window, cx);
                    });
                }
            }
        })
        .detach();
    }

    /// "Configure Recommended Extensions (Workspace Folder)".
    pub(super) fn configure_recommended_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else { return };
        let path = folder.join(".vscode").join("extensions.json");
        if !path.is_file() {
            let made = std::fs::create_dir_all(folder.join(".vscode")).and_then(|()| std::fs::write(&path, EXTENSIONS_JSON));
            if let Err(error) = made {
                let message = format!("Unable to create 'extensions.json' file inside the '.vscode' folder ({error}).");
                self.notify(Severity::Error, message, vec![], window, cx);
                return;
            }
        }
        self.open_path(path, false, window, cx);
    }

    /// "Refresh": asks Open VSX again for everything on screen.
    fn refresh_extensions(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.extensions;
        state.asked.clear();
        state.details.clear();
        state.listings.clear();
        state.channels.clear();
        state.recommended = Default::default();
        self.search_extensions(cx);
    }

    fn open_extension_view_menu(&mut self, at: Point<Pixels>, button: Bounds<Pixels>, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let outdated = !installed.read(cx).outdated().is_empty();
        let toggled = toggled_views(cx);
        let views = VIEWS
            .iter()
            .map(|&(title, _)| {
                let id = title.to_lowercase();
                let listed = toggled.contains(&id);
                toggle_item(title, view_shown(title, &toggled), true, move |_, _, cx| {
                    set_listed(TOGGLED_KEY, &id, !listed, cx);
                    cx.notify();
                })
            })
            .collect();
        let auto = auto_update_all(cx);
        let auto_label = if auto { "Disable Auto Update for Extensions" } else { "Enable Auto Update for Extensions" };
        let all = |enabled: bool| {
            move |_: &mut Workbench, _: &mut Window, cx: &mut Context<Workbench>| {
                if let Some(installed) = installed_global(cx) {
                    installed.update(cx, |s, cx| s.set_all_enabled(enabled, cx));
                }
                cx.notify();
            }
        };
        let menu = menu_of(
            vec![
                // The default view's panes are the only ones the submenu can toggle; Code-OSS hides an empty submenu.
                if self.extensions.input.read(cx).text().trim().is_empty() { vec![MenuEntry::Submenu { label: "Views".into(), entries: views }] } else { Vec::new() },
                vec![
                    item("Check for Extension Updates", true, |wb, window, cx| wb.check_extension_updates(window, cx)),
                    item("Update All Extensions", outdated, |wb, window, cx| wb.update_all_extensions(window, cx)),
                    item(auto_label, true, move |wb, window, cx| wb.confirm_auto_update(!auto, window, cx)),
                ],
                vec![
                    item("Enable All Extensions", true, all(true)),
                    item("Disable All Installed Extensions", true, all(false)),
                    item("Show Running Extensions", true, |wb, window, cx| {
                        wb.run_command("workbench.action.showRuntimeExtensions", window, cx);
                    }),
                    item("Start Extension Bisect", !bisecting(cx), |wb, window, cx| {
                        wb.run_command("extension.bisect.start", window, cx);
                    }),
                ],
                vec![item("Install from VSIX...", true, |wb, window, cx| wb.install_from_vsix(window, cx))],
            ],
            at,
        );
        // `sidebarPart.ts getTitleAreaDropDownAnchorAlignment`: left-aligned while the side bar is on the left.
        let menu = ContextMenu { anchor: Some(MenuAnchor { owner: "ext-more", bounds: button, align_right: false }), ..menu };
        self.show_context_menu(menu, cx);
    }

    pub(crate) fn check_extension_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let check = installed.update(cx, |s, cx| s.check_for_updates(cx));
        cx.spawn_in(window, async move |this, cx| {
            check.await;
            let _ = this.update_in(cx, |wb, window, cx| {
                if installed.read(cx).outdated().is_empty() {
                    let message = "All extensions are up to date.".to_string();
                    show_dialog(wb, Severity::Info, message, None, vec!["OK".into()], window, cx).detach();
                } else {
                    wb.set_extensions_query("@outdated ", cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn update_all_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let ids: Vec<String> = installed.read(cx).outdated().iter().map(|m| m.id.clone()).collect();
        for id in ids {
            self.update_listed_extension(&id, window, cx);
        }
    }

    /// Code-OSS `updateAutoUpdateForAllExtensions`.
    fn confirm_auto_update(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message = format!("Do you want to {} auto update for extensions?", if on { "enable" } else { "disable" });
        let detail = "This will reset any auto update settings you have set for individual extensions.".to_string();
        let buttons = vec!["Yes".into(), "Cancel".into()];
        let answer = show_dialog(self, Severity::Info, message, Some(detail), buttons, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Some(0) {
                return;
            }
            let _ = this.update_in(cx, |wb, window, cx| {
                if let Some(installed) = installed_global(cx) {
                    installed.update(cx, |s, cx| s.reset_auto_update(on, cx));
                }
                let value = serde_json::Value::from(if on { "on" } else { "off" });
                wb.write_setting(None, "extensions.autoUpdate", Some(&value), window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn install_from_vsix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(test)]
        let picked = std::future::ready(self.extensions.vsix_picked.clone());
        #[cfg(not(test))]
        let picked = {
            let asked = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Install".into()),
            });
            async move { asked.await.ok().and_then(Result::ok).flatten().unwrap_or_default() }
        };
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |wb, window, cx| wb.install_vsix_files(picked, window, cx));
        })
        .detach();
    }

    /// Installs local files. Anything not a `.vsix` is dropped, as gpui's file dialog has no filter.
    pub(crate) fn install_vsix_files(&mut self, files: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let files: Vec<_> = files.into_iter().filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("vsix"))).collect();
        if files.is_empty() {
            return;
        }
        let before = waiting_for_restart(installed.read(cx), cx);
        cx.spawn_in(window, async move |this, cx| {
            let (count, mut failed) = (files.len(), false);
            for path in files {
                let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                let Ok(task) = this.update(cx, |_, cx| installed.update(cx, |s, cx| s.install_vsix(path, cx))) else { return };
                if let Err(error) = task.await {
                    failed = true;
                    let _ = this.update_in(cx, |wb, window, cx| {
                        wb.notify(Severity::Error, format!("{name}: {error}"), vec![], window, cx);
                    });
                }
            }
            if failed {
                return;
            }
            let _ = this.update_in(cx, |wb, window, cx| {
                let restart = !waiting_for_restart(installed.read(cx), cx).is_subset(&before);
                let (what, them) = if count > 1 { ("extensions", "them") } else { ("extension", "it") };
                let mut message = format!("Completed installing {what}.");
                let mut actions = Vec::new();
                if restart {
                    message.push_str(&format!(" Please restart extensions to enable {them}."));
                    actions.push(NotificationAction {
                        id: "workbench.action.restartExtensionHost",
                        label: "Restart Extensions".into(),
                        run: std::rc::Rc::new(|wb, window, cx| {
                            wb.run_command("workbench.action.restartExtensionHost", window, cx);
                        }),
                    });
                }
                wb.notify(Severity::Info, message, actions, window, cx);
            });
        })
        .detach();
    }
}

fn waiting_for_restart(state: &InstalledExtensions, cx: &App) -> std::collections::HashSet<String> {
    state.all().iter().filter(|e| state.needs_restart(&e.id, cx)).map(|e| e.id.clone()).collect()
}
