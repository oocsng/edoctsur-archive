//! Extension message service (`MainThreadMessageService.$showMessage`).

use std::cell::Cell;
use std::rc::Rc;

use edoctsur_exthost::host::{Reply, Request};
use gpui::{Context, Window};
use serde_json::{Value, json};

use crate::app::Workbench;
use crate::dialog;
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;
use crate::notifications::{NotificationAction, Severity};

#[derive(Clone, Debug)]
struct MessageCommand {
    title: String,
    is_close_affordance: bool,
    handle: i64,
}

fn parse_severity(val: Option<&Value>) -> Severity {
    match val.and_then(Value::as_u64) {
        Some(2) => Severity::Warning,
        Some(3) => Severity::Error,
        _ => Severity::Info,
    }
}

fn parse_commands(val: Option<&Value>) -> Vec<MessageCommand> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let title = item.get("title").and_then(Value::as_str)?.to_owned();
                    let handle = item.get("handle").and_then(Value::as_i64)?;
                    let is_close_affordance = item
                        .get("isCloseAffordance")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    Some(MessageCommand {
                        title,
                        is_close_affordance,
                        handle,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn handle(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    if req.method != "$showMessage" {
        return Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method)));
    }
    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Ok(Reply::Json(Value::Null)));
    };
    let Some(handle) = eh.read(cx).host_handle() else {
        return Routed::Now(Ok(Reply::Json(Value::Null)));
    };

    let req_id = req.req;
    let severity = parse_severity(req.args.first());
    let message = req
        .args
        .get(1)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let options = req.args.get(2);
    let modal = options
        .and_then(|o| o.get("modal"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let detail = options
        .and_then(|o| o.get("detail"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let source = options
        .and_then(|o| o.get("source"))
        .and_then(|s| s.get("label"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| "Extension".to_owned());
    let commands = parse_commands(req.args.get(3));

    if modal {
        let mut button_labels = Vec::new();
        let mut button_handles: Vec<Option<i64>> = Vec::new();
        let mut cancel_cmd: Option<MessageCommand> = None;

        for cmd in commands {
            if cmd.is_close_affordance {
                cancel_cmd = Some(cmd);
            } else {
                button_labels.push(cmd.title);
                button_handles.push(Some(cmd.handle));
            }
        }
        let cancel_handle = if let Some(c) = cancel_cmd {
            button_labels.push(c.title);
            button_handles.push(Some(c.handle));
            Some(c.handle)
        } else if !button_labels.is_empty() {
            button_labels.push("Cancel".to_owned());
            button_handles.push(None);
            None
        } else {
            button_labels.push("OK".to_owned());
            button_handles.push(None);
            None
        };

        let task = dialog::show_dialog(wb, severity, message, detail, button_labels, window, cx);
        cx.spawn(async move |_, _| {
            let result = task.await;
            let reply_val = match result {
                Some(idx) => button_handles
                    .get(idx)
                    .copied()
                    .flatten()
                    .map_or(Value::Null, |h| json!(h)),
                None => cancel_handle.map_or(Value::Null, |h| json!(h)),
            };
            handle.reply(req_id, Ok(Reply::Json(reply_val)));
        })
        .detach();
        return Routed::Later;
    }

    let replied = Rc::new(Cell::new(false));
    let actions: Vec<NotificationAction> = commands
        .into_iter()
        .map(|cmd| {
            let replied = replied.clone();
            let handle = handle.clone();
            let cmd_handle = cmd.handle;
            NotificationAction {
                id: "exthost.message.action",
                label: cmd.title,
                run: Rc::new(move |_, _, _| {
                    if !replied.replace(true) {
                        handle.reply(req_id, Ok(Reply::Json(json!(cmd_handle))));
                    }
                }),
            }
        })
        .collect();

    let on_close = {
        let replied = replied.clone();
        let handle = handle.clone();
        Rc::new(move || {
            if !replied.replace(true) {
                handle.reply(req_id, Ok(Reply::Json(Value::Null)));
            }
        })
    };

    wb.notify_with_source(
        severity,
        message,
        Some(source),
        actions,
        Some(on_close),
        window,
        cx,
    );
    Routed::Later
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::exthost::{
        ExtHostGlobal, ExtHostService, ExtensionsGlobal, OutputChannels, OutputChannelsGlobal,
        fixture_ext_dir,
    };
    use crate::scale::UiScale;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle, Request};
    use edoctsur_extensions::Extension;
    use edoctsur_theme::Theme;
    use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
    use std::sync::{Arc, Mutex};

    fn boot_fake(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Workbench>,
        Arc<Mutex<Option<FakeHost>>>,
        &mut VisualTestContext,
    ) {
        let slot: Arc<Mutex<Option<FakeHost>>> = Arc::new(Mutex::new(None));
        let slot_c = slot.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            *slot_c.lock().unwrap() = Some(fake);
            Ok((h, rx))
        });
        let ext = Extension {
            id: "acme.msg".into(),
            dir: fixture_ext_dir("acme.msg"),
            builtin: false,
            manifest: json!({
                "name": "msg",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };
        let theme = Theme::load(
            &crate::resources::resources_dir()
                .join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(vec![ext]));
            cx.set_global(OutputChannelsGlobal(oc));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Ready);
        vcx.run_until_parked();
        // Drain startup calls
        let mut guard = slot.lock().unwrap();
        while let Some(cmd) = guard.as_mut().unwrap().try_recv() {
            if let FakeHostCmd::Call { reply, .. } = cmd {
                reply.send(Ok(Reply::Empty));
            }
        }
        drop(guard);
        (wb, slot, vcx)
    }

    fn take_reply(slot: &Arc<Mutex<Option<FakeHost>>>, expected_req: u32) -> Value {
        let mut guard = slot.lock().unwrap();
        let host = guard.as_mut().unwrap();
        while let Some(cmd) = host.try_recv() {
            if let FakeHostCmd::Reply { req, res } = cmd
                && req == expected_req
            {
                return match res.expect("reply should be Ok") {
                    Reply::Json(v) => v,
                    Reply::Empty => Value::Null,
                    Reply::Buffer(_) => panic!("unexpected buffer reply"),
                };
            }
        }
        panic!("no reply for req {expected_req}");
    }

    #[gpui::test]
    fn show_message_resolves_with_clicked_handle(cx: &mut TestAppContext) {
        let (wb, slot, vcx) = boot_fake(cx);

        // 1) Non-modal warning with source "X" and button "A" (handle 0).
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Request(Request {
                req: 10,
                actor: "MainThreadMessageService",
                method: "$showMessage".into(),
                args: vec![
                    json!(2), // Severity::Warning
                    json!("m"),
                    json!({"source": {"identifier": {"value": "acme.x"}, "label": "X"}}),
                    json!([{"title": "A", "isCloseAffordance": false, "handle": 0}]),
                ],
                buffers: Vec::new(),
            }));
        vcx.run_until_parked();

        wb.read_with(vcx, |wb, _| {
            assert_eq!(wb.notifications.items.len(), 1);
            assert_eq!(wb.notifications.items[0].severity, Severity::Warning);
            assert_eq!(wb.notifications.items[0].message, "m");
            assert_eq!(wb.notifications.items[0].source.as_deref(), Some("X"));
            assert_eq!(wb.notifications.items[0].actions[0].label, "A");
        });
        assert!(vcx.debug_bounds("notification-source:0").is_some());
        let btn = vcx
            .debug_bounds("notification-action:0:0")
            .expect("action button A should render");

        vcx.simulate_click(btn.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(take_reply(&slot, 10), json!(0));

        // 2) Second message closed without clicking resolves null.
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Request(Request {
                req: 11,
                actor: "MainThreadMessageService",
                method: "$showMessage".into(),
                args: vec![
                    json!(1),
                    json!("close me"),
                    json!({"source": {"identifier": {"value": "acme.x"}, "label": "X"}}),
                    json!([{"title": "B", "isCloseAffordance": false, "handle": 7}]),
                ],
                buffers: Vec::new(),
            }));
        vcx.run_until_parked();
        let notif_id = wb.read_with(vcx, |wb, _| wb.notifications.items[0].id);
        wb.update(vcx, |wb, cx| wb.close_notification(notif_id, cx));
        vcx.run_until_parked();
        assert_eq!(take_reply(&slot, 11), Value::Null);
    }

    #[gpui::test]
    fn modal_message_uses_dialog(cx: &mut TestAppContext) {
        let (wb, slot, vcx) = boot_fake(cx);

        // Modal with one button and no isCloseAffordance -> adds "Cancel".
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Request(Request {
                req: 20,
                actor: "MainThreadMessageService",
                method: "$showMessage".into(),
                args: vec![
                    json!(2),
                    json!("Delete file?"),
                    json!({"modal": true, "detail": "This cannot be undone."}),
                    json!([{"title": "Delete", "isCloseAffordance": false, "handle": 5}]),
                ],
                buffers: Vec::new(),
            }));
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("dialog-modal").is_some());
        assert!(vcx.debug_bounds("dialog-box").is_some());
        wb.read_with(vcx, |wb, _| {
            let dlg = wb.dialog.as_ref().expect("dialog should be open");
            assert_eq!(dlg.buttons, vec!["Delete", "Cancel"]);
            assert_eq!(dlg.detail.as_deref(), Some("This cannot be undone."));
        });

        let del_btn = vcx
            .debug_bounds("dialog-button:0")
            .expect("Delete button should render");
        vcx.simulate_click(del_btn.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("dialog-modal").is_none());
        assert_eq!(take_reply(&slot, 20), json!(5));

        // Clicking Cancel resolves null.
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Request(Request {
                req: 21,
                actor: "MainThreadMessageService",
                method: "$showMessage".into(),
                args: vec![
                    json!(1),
                    json!("Proceed?"),
                    json!({"modal": true}),
                    json!([{"title": "Go", "isCloseAffordance": false, "handle": 1}]),
                ],
                buffers: Vec::new(),
            }));
        vcx.run_until_parked();
        let cancel_btn = vcx
            .debug_bounds("dialog-button:1")
            .expect("Cancel button should render");
        vcx.simulate_click(cancel_btn.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(take_reply(&slot, 21), Value::Null);
    }
}
