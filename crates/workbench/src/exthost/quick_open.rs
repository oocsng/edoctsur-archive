//! Extension quick pick and input box (`MainThreadQuickOpen`).

use std::collections::{HashMap, HashSet};

use edoctsur_exthost::host::{Reply, Request};
use gpui::{Context, Window};
use serde_json::{Value, json};

use crate::app::Workbench;
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;
use crate::notifications::Severity;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtPickItem {
    pub handle: u32,
    pub label: String,
    pub description: Option<String>,
    pub detail: Option<String>,
    pub picked: bool,
    pub always_show: bool,
    pub separator: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct QuickSession {
    pub id: u32,
    pub is_input_box: bool,
    pub title: Option<String>,
    pub placeholder: Option<String>,
    pub prompt: Option<String>,
    pub value: String,
    pub can_select_many: bool,
    pub ignore_focus_out: bool,
    pub match_on_description: bool,
    pub match_on_detail: bool,
    pub items: Vec<ExtPickItem>,
    pub selected_handles: HashSet<u32>,
    pub validation: Option<(Severity, String)>,
    pub visible: bool,
}

#[derive(Default)]
pub struct QuickOpenState {
    sessions: HashMap<u32, QuickSession>,
}

impl QuickOpenState {
    pub fn clear(&mut self) {
        self.sessions.clear();
    }
}

pub fn parse_pick_items(val: Option<&Value>) -> Vec<ExtPickItem> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut pending_sep: Option<String> = None;
    for item in arr {
        if item.get("type").and_then(Value::as_str) == Some("separator") {
            let sep_label = item
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            pending_sep = Some(sep_label);
            continue;
        }
        let Some(handle) = item.get("handle").and_then(Value::as_u64).map(|h| h as u32) else {
            continue;
        };
        let label = item
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let detail = item
            .get("detail")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let picked = item.get("picked").and_then(Value::as_bool).unwrap_or(false);
        let always_show = item
            .get("alwaysShow")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push(ExtPickItem {
            handle,
            label,
            description,
            detail,
            picked,
            always_show,
            separator: pending_sep.take(),
        });
    }
    out
}

pub fn parse_validation_message(val: &Value) -> Option<(Severity, String)> {
    match val {
        Value::String(s) if !s.is_empty() => Some((Severity::Error, s.clone())),
        Value::Object(map) => {
            let content = map
                .get("content")
                .or_else(|| map.get("message"))
                .and_then(Value::as_str)?;
            if content.is_empty() {
                return None;
            }
            let sev = match map.get("severity").and_then(Value::as_u64) {
                Some(1) => Severity::Info,
                Some(2) => Severity::Warning,
                _ => Severity::Error,
            };
            Some((sev, content.to_owned()))
        }
        _ => None,
    }
}

pub fn handle(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Ok(Reply::Empty));
    };

    match req.method.as_str() {
        "$show" => {
            let Some(host_handle) = eh.read(cx).host_handle() else {
                return Routed::Now(Ok(Reply::Json(Value::Null)));
            };
            let instance = req.args.first().and_then(Value::as_u64).unwrap_or(0) as u32;
            let opts = req.args.get(1);
            let title = opts
                .and_then(|o| o.get("title"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let placeholder = opts
                .and_then(|o| o.get("placeHolder"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let prompt = opts
                .and_then(|o| o.get("prompt"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let can_pick_many = opts
                .and_then(|o| o.get("canPickMany"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ignore_focus_out = opts
                .and_then(|o| o.get("ignoreFocusLost"))
                .or_else(|| opts.and_then(|o| o.get("ignoreFocusOut")))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let match_on_description = opts
                .and_then(|o| o.get("matchOnDescription"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let match_on_detail = opts
                .and_then(|o| o.get("matchOnDetail"))
                .and_then(Value::as_bool)
                .unwrap_or(false);

            wb.open_ext_quick_pick(
                instance,
                req.req,
                host_handle,
                title,
                placeholder,
                prompt,
                can_pick_many,
                ignore_focus_out,
                match_on_description,
                match_on_detail,
                window,
                cx,
            );
            Routed::Later
        }
        "$setItems" => {
            let instance = req.args.first().and_then(Value::as_u64).unwrap_or(0) as u32;
            let items = parse_pick_items(req.args.get(1));
            wb.set_ext_quick_pick_items(instance, items, cx);
            Routed::Now(Ok(Reply::Empty))
        }
        "$setError" => {
            let instance = req.args.first().and_then(Value::as_u64).unwrap_or(0) as u32;
            let msg = req
                .args
                .get(1)
                .and_then(|v| {
                    v.as_str()
                        .or_else(|| v.get("message").and_then(Value::as_str))
                })
                .unwrap_or("Quick pick error")
                .to_owned();
            wb.fail_ext_quick_pick(instance, msg, window, cx);
            Routed::Now(Ok(Reply::Empty))
        }
        "$input" => {
            let Some(host_handle) = eh.read(cx).host_handle() else {
                return Routed::Now(Ok(Reply::Json(Value::Null)));
            };
            let opts = req.args.first();
            let validate_input = req.args.get(1).and_then(Value::as_bool).unwrap_or(false);
            let title = opts
                .and_then(|o| o.get("title"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let placeholder = opts
                .and_then(|o| o.get("placeHolder"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let prompt = opts
                .and_then(|o| o.get("prompt"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let value = opts
                .and_then(|o| o.get("value"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let ignore_focus_out = opts
                .and_then(|o| o.get("ignoreFocusOut"))
                .or_else(|| opts.and_then(|o| o.get("ignoreFocusLost")))
                .and_then(Value::as_bool)
                .unwrap_or(false);

            wb.open_ext_input_box(
                req.req,
                host_handle,
                title,
                placeholder,
                prompt,
                value,
                validate_input,
                ignore_focus_out,
                window,
                cx,
            );
            Routed::Later
        }
        "$createOrUpdate" => {
            let Some(params) = req.args.first() else {
                return Routed::Now(Ok(Reply::Empty));
            };
            let Some(session_id) = params.get("id").and_then(Value::as_u64).map(|id| id as u32) else {
                return Routed::Now(Ok(Reply::Empty));
            };

            let (session_snapshot, visible_change) = eh.update(cx, |svc, _| {
                let sess = svc
                    .quick_open_mut()
                    .sessions
                    .entry(session_id)
                    .or_insert_with(|| QuickSession {
                        id: session_id,
                        is_input_box: params.get("type").and_then(Value::as_str) == Some("inputBox"),
                        ..Default::default()
                    });
                if let Some(t) = params.get("type").and_then(Value::as_str) {
                    sess.is_input_box = t == "inputBox";
                }
                if let Some(v) = params.get("title") {
                    sess.title = v.as_str().map(ToOwned::to_owned);
                }
                if let Some(v) = params.get("placeholder") {
                    sess.placeholder = v.as_str().map(ToOwned::to_owned);
                }
                if let Some(v) = params.get("prompt") {
                    sess.prompt = v.as_str().map(ToOwned::to_owned);
                }
                if let Some(v) = params.get("value").and_then(Value::as_str) {
                    sess.value = v.to_owned();
                }
                if let Some(v) = params.get("canSelectMany").and_then(Value::as_bool) {
                    sess.can_select_many = v;
                }
                if let Some(v) = params.get("ignoreFocusOut").and_then(Value::as_bool) {
                    sess.ignore_focus_out = v;
                }
                if let Some(v) = params.get("matchOnDescription").and_then(Value::as_bool) {
                    sess.match_on_description = v;
                }
                if let Some(v) = params.get("matchOnDetail").and_then(Value::as_bool) {
                    sess.match_on_detail = v;
                }
                if params.get("items").is_some() {
                    sess.items = parse_pick_items(params.get("items"));
                }
                if let Some(arr) = params.get("selectedItems").and_then(Value::as_array) {
                    sess.selected_handles = arr
                        .iter()
                        .filter_map(|v| v.as_u64().map(|h| h as u32))
                        .collect();
                }
                if let Some(v) = params.get("validationMessage") {
                    sess.validation = parse_validation_message(v);
                }
                let vis = params.get("visible").and_then(Value::as_bool);
                if let Some(v) = vis {
                    sess.visible = v;
                }
                (sess.clone(), vis)
            });

            match visible_change {
                Some(true) => wb.apply_ext_quick_session(&session_snapshot, true, window, cx),
                Some(false) => wb.hide_ext_quick_session(session_id, true, window, cx),
                None if session_snapshot.visible => {
                    wb.apply_ext_quick_session(&session_snapshot, false, window, cx)
                }
                None => {}
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$dispose" => {
            if let Some(session_id) = req.args.first().and_then(Value::as_u64).map(|id| id as u32) {
                eh.update(cx, |svc, _| {
                    svc.quick_open_mut().sessions.remove(&session_id);
                });
                wb.hide_ext_quick_session(session_id, false, window, cx);
            }
            Routed::Now(Ok(Reply::Empty))
        }
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

pub fn notify_did_change_value(session_id: u32, value: String, cx: &gpui::App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostQuickOpen",
            "$onDidChangeValue",
            vec![json!(session_id), json!(value)],
            cx,
        );
    }
}

pub fn notify_did_accept(session_id: u32, cx: &gpui::App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostQuickOpen",
            "$onDidAccept",
            vec![json!(session_id)],
            cx,
        );
    }
}

pub fn notify_did_hide(session_id: u32, cx: &gpui::App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostQuickOpen",
            "$onDidHide",
            vec![json!(session_id)],
            cx,
        );
    }
}

pub fn notify_did_change_active(session_id: u32, handles: Vec<u32>, cx: &gpui::App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostQuickOpen",
            "$onDidChangeActive",
            vec![json!(session_id), json!(handles)],
            cx,
        );
    }
}

pub fn notify_did_change_selection(session_id: u32, handles: Vec<u32>, cx: &gpui::App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostQuickOpen",
            "$onDidChangeSelection",
            vec![json!(session_id), json!(handles)],
            cx,
        );
    }
}

pub fn notify_item_selected(handle: u32, cx: &gpui::App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostQuickOpen",
            "$onItemSelected",
            vec![json!(handle)],
            cx,
        );
    }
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
    use std::time::Duration;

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
            id: "acme.qp".into(),
            dir: fixture_ext_dir("acme.qp"),
            builtin: false,
            manifest: json!({
                "name": "qp",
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
        let mut guard = slot.lock().unwrap();
        while let Some(cmd) = guard.as_mut().unwrap().try_recv() {
            if let FakeHostCmd::Call { reply, .. } = cmd {
                reply.send(Ok(Reply::Empty));
            }
        }
        drop(guard);
        (wb, slot, vcx)
    }

    fn send_req(
        slot: &Arc<Mutex<Option<FakeHost>>>,
        vcx: &mut VisualTestContext,
        req: u32,
        method: &str,
        args: Vec<Value>,
    ) {
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Request(Request {
                req,
                actor: "MainThreadQuickOpen",
                method: method.to_owned(),
                args,
                buffers: Vec::new(),
            }));
        vcx.run_until_parked();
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
    fn quick_pick_roundtrip(cx: &mut TestAppContext) {
        let (_wb, slot, vcx) = boot_fake(cx);

        // 1) Single-select: $show, then $setItems, then accept item 2 (handle 30).
        send_req(
            &slot,
            vcx,
            100,
            "$show",
            vec![json!(1), json!({"placeHolder": "Pick one"}), Value::Null],
        );
        send_req(
            &slot,
            vcx,
            101,
            "$setItems",
            vec![
                json!(1),
                json!([
                    {"handle": 10, "label": "Alpha"},
                    {"handle": 20, "label": "Beta"},
                    {"handle": 30, "label": "Gamma"},
                ]),
            ],
        );
        let row2 = vcx
            .debug_bounds("quick-row:2")
            .expect("third quick pick item should render");
        vcx.simulate_click(row2.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(take_reply(&slot, 100), json!(30));

        // 2) Multi-select (canPickMany): toggle items 0 and 2, press Enter.
        send_req(
            &slot,
            vcx,
            102,
            "$show",
            vec![
                json!(2),
                json!({"placeHolder": "Pick many", "canPickMany": true}),
                Value::Null,
            ],
        );
        send_req(
            &slot,
            vcx,
            103,
            "$setItems",
            vec![
                json!(2),
                json!([
                    {"handle": 1, "label": "One"},
                    {"handle": 2, "label": "Two"},
                    {"handle": 3, "label": "Three"},
                ]),
            ],
        );
        let r0 = vcx.debug_bounds("quick-row:0").expect("row 0");
        let r2 = vcx.debug_bounds("quick-row:2").expect("row 2");
        vcx.simulate_click(r0.center(), Modifiers::none());
        vcx.run_until_parked();
        vcx.simulate_click(r2.center(), Modifiers::none());
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(take_reply(&slot, 102), json!([1, 3]));

        // 3) Esc resolves null.
        send_req(
            &slot,
            vcx,
            104,
            "$show",
            vec![json!(3), json!({"placeHolder": "Cancel me"}), Value::Null],
        );
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert_eq!(take_reply(&slot, 104), Value::Null);
    }

    #[gpui::test]
    fn input_box_validates(cx: &mut TestAppContext) {
        let (wb, slot, vcx) = boot_fake(cx);

        send_req(
            &slot,
            vcx,
            200,
            "$input",
            vec![
                json!({"placeHolder": "Name", "prompt": "Enter name"}),
                json!(true),
                Value::Null,
            ],
        );
        vcx.simulate_keystrokes("b a d");
        vcx.background_executor.advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();

        // Host receives $validateInput("bad"); reply with an error message.
        let mut validated = false;
        {
            let mut guard = slot.lock().unwrap();
            let host = guard.as_mut().unwrap();
            while let Some(cmd) = host.try_recv() {
                if let FakeHostCmd::Call {
                    actor,
                    method,
                    args,
                    reply,
                    ..
                } = cmd
                    && actor == "ExtHostQuickOpen"
                    && method == "$validateInput"
                {
                    assert_eq!(args, vec![json!("bad")]);
                    reply.send(Ok(Reply::Json(json!("Must not be bad"))));
                    validated = true;
                }
            }
        }
        assert!(validated, "expected ExtHostQuickOpen.$validateInput call");
        vcx.run_until_parked();

        assert!(
            vcx.debug_bounds("quick-input-validation").is_some(),
            "validation message row should render"
        );
        wb.read_with(vcx, |wb, _| {
            let q = wb.quick.as_ref().unwrap();
            assert_eq!(
                q.validation,
                Some((Severity::Error, "Must not be bad".to_owned()))
            );
        });
    }

    #[gpui::test]
    fn create_quick_pick_events(cx: &mut TestAppContext) {
        let (_wb, slot, vcx) = boot_fake(cx);

        send_req(
            &slot,
            vcx,
            300,
            "$createOrUpdate",
            vec![json!({
                "id": 7,
                "type": "quickPick",
                "placeholder": "Filter",
                "items": [
                    {"handle": 0, "label": "Apple"},
                    {"handle": 1, "label": "Apricot"},
                ],
                "visible": true,
            })],
        );
        assert!(vcx.debug_bounds("quick-input").is_some());

        // Type "a" -> $onDidChangeValue(7, "a")
        vcx.simulate_keystrokes("a");
        vcx.run_until_parked();
        // Enter -> $onDidAccept(7)
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        // Escape -> $onDidHide(7)
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();

        let mut events = Vec::new();
        {
            let mut guard = slot.lock().unwrap();
            let host = guard.as_mut().unwrap();
            while let Some(cmd) = host.try_recv() {
                if let FakeHostCmd::Call {
                    actor,
                    method,
                    args,
                    reply,
                    ..
                } = cmd
                {
                    reply.send(Ok(Reply::Empty));
                    if actor == "ExtHostQuickOpen" {
                        events.push((method, args));
                    }
                }
            }
        }
        assert!(
            events
                .iter()
                .any(|(m, a)| m == "$onDidChangeValue" && a == &vec![json!(7), json!("a")]),
            "missing $onDidChangeValue in {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|(m, a)| m == "$onDidAccept" && a == &vec![json!(7)]),
            "missing $onDidAccept in {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|(m, a)| m == "$onDidHide" && a == &vec![json!(7)]),
            "missing $onDidHide in {events:?}"
        );
    }
}
