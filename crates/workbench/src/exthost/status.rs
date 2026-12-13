//! Extension status bar entries (`MainThreadStatusBar`) and language status items
//! (`MainThreadLanguages.$setLanguageStatus` / `$removeLanguageStatus`).

use std::path::Path;

use edoctsur_exthost::host::{Reply, Request};
use gpui::{App, Context, Window};
use serde_json::Value;

use crate::app::Workbench;
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;
use crate::notifications::Severity;

/// Code-OSS `languageStatus.ts` storage key: ids pinned to the status bar.
pub(crate) const PINNED_LANGUAGE_STATUS_KEY: &str = "languageStatus.dedicated";

pub const ERROR_BG_KEY: &str = "statusBarItem.errorBackground";
pub const WARNING_BG_KEY: &str = "statusBarItem.warningBackground";

#[derive(Clone, Debug, PartialEq)]
pub struct ExtStatusEntry {
    pub id: String,
    pub ext_id: Option<String>,
    pub name: String,
    pub text: String,
    pub tooltip: Option<String>,
    pub command: Option<(String, Vec<Value>)>,
    pub color: Option<String>,
    pub background: Option<String>,
    pub align_left: bool,
    pub priority: f64,
    pub(crate) order: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LanguageStatusItem {
    pub handle: u32,
    pub id: String,
    pub name: String,
    pub source: String,
    pub selector: Value,
    pub label: String,
    /// The label's `shortValue`, else the label: what a pinned entry shows.
    pub short_label: String,
    pub detail: String,
    pub severity: Severity,
    pub busy: bool,
    /// `(title, command_id, arguments)`
    pub command: Option<(String, String, Vec<Value>)>,
    pub command_tooltip: Option<String>,
}

#[derive(Default)]
pub struct StatusState {
    entries: Vec<ExtStatusEntry>,
    next_order: u64,
    language_statuses: Vec<LanguageStatusItem>,
}

impl StatusState {
    pub fn set_entry(&mut self, mut entry: ExtStatusEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.id == entry.id) {
            entry.order = existing.order;
            *existing = entry;
        } else {
            self.next_order += 1;
            entry.order = self.next_order;
            self.entries.push(entry);
        }
    }

    pub fn dispose_entry(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn entries(&self) -> &[ExtStatusEntry] {
        &self.entries
    }

    /// Returns entries on one side sorted as in Code-OSS `statusbarModel.ts`:
    /// higher priority further left, stable by insertion order on ties.
    pub fn sorted_entries(&self, align_left: bool) -> Vec<&ExtStatusEntry> {
        let mut out: Vec<&ExtStatusEntry> = self
            .entries
            .iter()
            .filter(|e| e.align_left == align_left)
            .collect();
        out.sort_by(|a, b| {
            b.priority
                .total_cmp(&a.priority)
                .then_with(|| a.order.cmp(&b.order))
        });
        out
    }

    pub fn set_language_status(&mut self, item: LanguageStatusItem) {
        if let Some(existing) = self
            .language_statuses
            .iter_mut()
            .find(|s| s.handle == item.handle)
        {
            *existing = item;
        } else {
            self.language_statuses.push(item);
        }
    }

    pub fn remove_language_status(&mut self, handle: u32) -> bool {
        let before = self.language_statuses.len();
        self.language_statuses.retain(|s| s.handle != handle);
        self.language_statuses.len() != before
    }

    pub fn matching_language_statuses(
        &self,
        lang_id: &str,
        scheme: &str,
        path: Option<&Path>,
    ) -> Vec<&LanguageStatusItem> {
        let mut out: Vec<&LanguageStatusItem> = self
            .language_statuses
            .iter()
            .filter(|s| selector_matches(&s.selector, lang_id, scheme, path))
            .collect();
        out.sort_by(|a, b| {
            severity_rank(b.severity)
                .cmp(&severity_rank(a.severity))
                .then_with(|| a.handle.cmp(&b.handle))
        });
        out
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.language_statuses.clear();
    }
}

fn severity_rank(s: Severity) -> u8 {
    match s {
        Severity::Info => 0,
        Severity::Warning => 1,
        Severity::Error => 2,
    }
}

/// Evaluates a serialized Code-OSS `LanguageSelector` against an editor's language, scheme, and path.
pub fn selector_matches(selector: &Value, lang_id: &str, scheme: &str, path: Option<&Path>) -> bool {
    match selector {
        Value::String(s) => s == "*" || s.eq_ignore_ascii_case(lang_id),
        Value::Array(arr) => arr
            .iter()
            .any(|item| selector_matches(item, lang_id, scheme, path)),
        Value::Object(map) => {
            let has_filter =
                map.contains_key("language") || map.contains_key("scheme") || map.contains_key("pattern");
            if !has_filter {
                return false;
            }
            if let Some(lang) = map.get("language").and_then(Value::as_str)
                && lang != "*"
                && !lang.eq_ignore_ascii_case(lang_id)
            {
                return false;
            }
            if let Some(sc) = map.get("scheme").and_then(Value::as_str)
                && sc != "*"
                && !sc.eq_ignore_ascii_case(scheme)
            {
                return false;
            }
            if let Some(pat) = map.get("pattern") {
                let pat_str = pat
                    .as_str()
                    .or_else(|| pat.get("pattern").and_then(Value::as_str));
                if let Some(pat_str) = pat_str {
                    let Some(p) = path else {
                        return false;
                    };
                    let norm = p.to_string_lossy().replace('\\', "/");
                    if !simple_glob_match(pat_str, &norm) {
                        return false;
                    }
                }
            }
            true
        }
        _ => false,
    }
}

/// Minimal glob matcher supporting `*`, `**`, and `?` over `/`-normalized paths.
fn simple_glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            while pi + 1 < p.len() && p[pi + 1] == '*' {
                pi += 1;
            }
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn parse_tooltip(val: Option<&Value>) -> Option<String> {
    let val = val?;
    if let Some(s) = val.as_str() {
        return (!s.is_empty()).then(|| s.to_owned());
    }
    val.get("value")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn parse_command(val: Option<&Value>) -> Option<(String, Vec<Value>)> {
    let val = val?;
    if let Some(id) = val.as_str() {
        return (!id.is_empty()).then(|| (id.to_owned(), Vec::new()));
    }
    let id = val.get("id").and_then(Value::as_str)?;
    if id.is_empty() {
        return None;
    }
    let args = val
        .get("arguments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Some((id.to_owned(), args))
}

fn parse_color_or_theme(val: Option<&Value>) -> Option<String> {
    let val = val?;
    if let Some(s) = val.as_str() {
        return (!s.is_empty()).then(|| s.to_owned());
    }
    val.get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Only `statusBarItem.errorBackground` and `statusBarItem.warningBackground` are honoured, matching Code-OSS.
pub fn parse_allowed_background(val: Option<&Value>) -> Option<String> {
    let id = parse_color_or_theme(val)?;
    if id == ERROR_BG_KEY || id == WARNING_BG_KEY {
        Some(id)
    } else {
        None
    }
}

fn parse_severity(val: Option<&Value>) -> Severity {
    match val.and_then(Value::as_u64) {
        Some(2) => Severity::Warning,
        Some(3) => Severity::Error,
        _ => Severity::Info,
    }
}

pub fn handle_status_bar(req: &Request, cx: &mut App) -> Routed {
    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Ok(Reply::Empty));
    };
    match req.method.as_str() {
        "$setEntry" => {
            let Some(id) = req.args.first().and_then(Value::as_str) else {
                return Routed::Now(Err("MainThreadStatusBar.$setEntry: missing entryId".into()));
            };
            let ext_id = req.args.get(2).and_then(Value::as_str).map(ToOwned::to_owned);
            let name = req
                .args
                .get(3)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let text = req
                .args
                .get(4)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let tooltip = parse_tooltip(req.args.get(5));
            let command = parse_command(req.args.get(7));
            let color = parse_color_or_theme(req.args.get(8));
            let background = parse_allowed_background(req.args.get(9));
            let align_left = req.args.get(10).and_then(Value::as_bool).unwrap_or(true);
            let priority = req.args.get(11).and_then(Value::as_f64).unwrap_or(0.0);

            eh.update(cx, |svc, cx| {
                svc.status_mut().set_entry(ExtStatusEntry {
                    id: id.to_owned(),
                    ext_id,
                    name,
                    text,
                    tooltip,
                    command,
                    color,
                    background,
                    align_left,
                    priority,
                    order: 0,
                });
                cx.notify();
            });
            Routed::Now(Ok(Reply::Empty))
        }
        "$disposeEntry" => {
            if let Some(id) = req.args.first().and_then(Value::as_str) {
                eh.update(cx, |svc, cx| {
                    if svc.status_mut().dispose_entry(id) {
                        cx.notify();
                    }
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

/// The ids of the language status items pinned to the status bar.
pub(crate) fn pinned_language_statuses(cx: &App) -> Vec<String> {
    cx.try_global::<ExtHostGlobal>()
        .and_then(|g| g.0.read(cx).storage().initialize(true, PINNED_LANGUAGE_STATUS_KEY))
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub(crate) fn toggle_pinned_language_status(id: &str, cx: &mut App) {
    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else { return };
    let mut ids = pinned_language_statuses(cx);
    match ids.iter().position(|i| i == id) {
        Some(at) => {
            ids.remove(at);
        }
        None => ids.push(id.to_owned()),
    }
    eh.update(cx, |svc, cx| {
        if ids.is_empty() {
            svc.storage_mut().remove_value(true, PINNED_LANGUAGE_STATUS_KEY);
        } else {
            svc.storage_mut().set_value(true, PINNED_LANGUAGE_STATUS_KEY.to_owned(), ids.into());
        }
        svc.flush_storage();
        cx.notify();
    });
}

impl Workbench {
    /// Status bar entries for the pinned language status items of the active editor (`languageStatus.ts`).
    pub(crate) fn pinned_language_entries(&self, cx: &App) -> Vec<ExtStatusEntry> {
        let pinned = pinned_language_statuses(cx);
        self.active_language_statuses(cx)
            .into_iter()
            .filter(|s| pinned.contains(&s.id))
            .map(|s| ExtStatusEntry {
                ext_id: None,
                name: format!("{} (Language Status)", s.name),
                text: if s.busy { format!("{}\u{a0}\u{a0}$(loading~spin)", s.short_label) } else { s.short_label },
                tooltip: s.command_tooltip.or_else(|| (!s.detail.is_empty()).then_some(s.detail)),
                command: s.command.map(|(_, id, args)| (id, args)),
                color: None,
                background: match s.severity {
                    Severity::Error => Some(ERROR_BG_KEY.to_owned()),
                    Severity::Warning => Some(WARNING_BG_KEY.to_owned()),
                    Severity::Info => None,
                },
                align_left: false,
                priority: 100.1,
                order: 0,
                id: s.id,
            })
            .collect()
    }
}

pub fn handle_language_status(req: &Request, cx: &mut App) -> Routed {
    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Ok(Reply::Empty));
    };
    match req.method.as_str() {
        "$setLanguageStatus" => {
            let Some(handle) = req.args.first().and_then(Value::as_u64).map(|h| h as u32) else {
                return Routed::Now(Err(
                    "MainThreadLanguages.$setLanguageStatus: missing handle".into(),
                ));
            };
            let Some(obj) = req.args.get(1) else {
                return Routed::Now(Err(
                    "MainThreadLanguages.$setLanguageStatus: missing status".into(),
                ));
            };
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let source = obj
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let selector = obj.get("selector").cloned().unwrap_or(Value::Null);
            let label = match obj.get("label") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Object(m)) => m
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                _ => String::new(),
            };
            let short_label = obj
                .get("label")
                .and_then(|l| l.get("shortValue"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map_or_else(|| label.clone(), ToOwned::to_owned);
            let command_tooltip = parse_tooltip(obj.get("command").and_then(|c| c.get("tooltip")));
            let detail = obj
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let severity = parse_severity(obj.get("severity"));
            let busy = obj.get("busy").and_then(Value::as_bool).unwrap_or(false);
            let command = obj.get("command").and_then(|c| {
                let (cmd_id, args) = parse_command(Some(c))?;
                let title = c
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&cmd_id)
                    .to_owned();
                Some((title, cmd_id, args))
            });

            eh.update(cx, |svc, cx| {
                svc.status_mut().set_language_status(LanguageStatusItem {
                    handle,
                    id,
                    name,
                    source,
                    selector,
                    label,
                    short_label,
                    detail,
                    severity,
                    busy,
                    command,
                    command_tooltip,
                });
                cx.notify();
            });
            Routed::Now(Ok(Reply::Empty))
        }
        "$removeLanguageStatus" => {
            if let Some(handle) = req.args.first().and_then(Value::as_u64).map(|h| h as u32) {
                eh.update(cx, |svc, cx| {
                    if svc.status_mut().remove_language_status(handle) {
                        cx.notify();
                    }
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

/// Runs a status-bar or language-status command.
pub fn execute_status_command(
    cmd_id: &str,
    args: Vec<Value>,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    crate::exthost::commands::execute_and_notify(cmd_id, args, wb, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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

    type FakeHostSlot = Arc<Mutex<Option<FakeHost>>>;

    fn boot_fake(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ExtHostService>,
        Entity<Workbench>,
        FakeHostSlot,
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
            id: "acme.status".into(),
            dir: fixture_ext_dir("acme.status"),
            builtin: false,
            manifest: json!({
                "name": "status",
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
        drain_calls(&slot);
        (eh, wb, slot, vcx)
    }

    fn drain_calls(slot: &Arc<Mutex<Option<FakeHost>>>) -> Vec<(String, String, Vec<Value>)> {
        let mut guard = slot.lock().unwrap();
        let host = guard.as_mut().unwrap();
        let mut out = Vec::new();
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
                out.push((actor, method, args));
            }
        }
        out
    }

    fn send_req(
        slot: &Arc<Mutex<Option<FakeHost>>>,
        vcx: &mut VisualTestContext,
        req_id: u32,
        actor: &'static str,
        method: &str,
        args: Vec<Value>,
    ) {
        slot.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .send_event(HostEvent::Request(Request {
                req: req_id,
                actor,
                method: method.to_owned(),
                args,
                buffers: Vec::new(),
            }));
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn status_entry_order_and_click(cx: &mut TestAppContext) {
        let (_eh, _wb, slot, vcx) = boot_fake(cx);

        // Add priority 10 first, then priority 100 on the left side.
        send_req(
            &slot,
            vcx,
            1,
            "MainThreadStatusBar",
            "$setEntry",
            vec![
                json!("ext.low"),
                json!("ext.low"),
                json!("acme.status"),
                json!("Low"),
                json!("Low10"),
                Value::Null,
                json!(false),
                Value::Null,
                Value::Null,
                Value::Null,
                json!(true),
                json!(10),
                Value::Null,
            ],
        );
        send_req(
            &slot,
            vcx,
            2,
            "MainThreadStatusBar",
            "$setEntry",
            vec![
                json!("ext.high"),
                json!("ext.high"),
                json!("acme.status"),
                json!("High"),
                json!("$(check) High100"),
                json!("High tooltip"),
                json!(false),
                json!({"id": "acme.run", "arguments": [42]}),
                Value::Null,
                Value::Null,
                json!(true),
                json!(100),
                Value::Null,
            ],
        );

        let b_high = vcx
            .debug_bounds("status-bar-ext:ext.high")
            .expect("high-priority entry should render");
        let b_low = vcx
            .debug_bounds("status-bar-ext:ext.low")
            .expect("low-priority entry should render");
        assert!(
            b_high.origin.x < b_low.origin.x,
            "priority 100 ({:?}) should render left of priority 10 ({:?})",
            b_high.origin.x,
            b_low.origin.x
        );

        // Clicking high-priority entry runs its registered command via ExtHostCommands.$executeContributedCommand.
        send_req(
            &slot,
            vcx,
            90,
            "MainThreadCommands",
            "$registerCommand",
            vec![json!("acme.run")],
        );
        drain_calls(&slot);
        vcx.simulate_click(b_high.center(), Modifiers::none());
        vcx.run_until_parked();
        let calls = drain_calls(&slot);
        assert!(
            calls.iter().any(|(a, m, args)| a == "ExtHostCommands"
                && m == "$executeContributedCommand"
                && args == &vec![json!("acme.run"), json!(42)]),
            "expected $executeContributedCommand, got {calls:?}"
        );

        // $disposeEntry removes the entry.
        send_req(
            &slot,
            vcx,
            3,
            "MainThreadStatusBar",
            "$disposeEntry",
            vec![json!("ext.high")],
        );
        assert!(
            vcx.debug_bounds("status-bar-ext:ext.high").is_none(),
            "disposed entry should disappear"
        );
        assert!(vcx.debug_bounds("status-bar-ext:ext.low").is_some());
    }

    #[gpui::test]
    fn background_only_for_error_and_warning(cx: &mut TestAppContext) {
        let (eh, _wb, slot, vcx) = boot_fake(cx);

        for (i, (id, bg)) in [
            ("e.err", json!({"id": "statusBarItem.errorBackground"})),
            ("e.warn", json!({"id": "statusBarItem.warningBackground"})),
            ("e.prom", json!({"id": "statusBarItem.prominentBackground"})),
            ("e.hex", json!("#ff0000")),
        ]
        .into_iter()
        .enumerate()
        {
            send_req(
                &slot,
                vcx,
                (i + 1) as u32,
                "MainThreadStatusBar",
                "$setEntry",
                vec![
                    json!(id),
                    json!(id),
                    json!("acme.status"),
                    json!(id),
                    json!(id),
                    Value::Null,
                    json!(false),
                    Value::Null,
                    Value::Null,
                    bg,
                    json!(true),
                    json!(0),
                    Value::Null,
                ],
            );
        }

        let entries: Vec<(String, Option<String>)> = eh.read_with(vcx, |svc, _| {
            svc.status()
                .entries()
                .iter()
                .map(|e| (e.id.clone(), e.background.clone()))
                .collect()
        });
        assert_eq!(
            entries,
            vec![
                ("e.err".into(), Some("statusBarItem.errorBackground".into())),
                ("e.warn".into(), Some("statusBarItem.warningBackground".into())),
                ("e.prom".into(), None),
                ("e.hex".into(), None),
            ]
        );
    }

    #[gpui::test]
    fn language_status_pin_adds_a_status_bar_entry_and_is_remembered(cx: &mut TestAppContext) {
        let (eh, wb, slot, vcx) = boot_fake(cx);
        let data = tempfile::tempdir().unwrap();
        eh.update(vcx, |s, _| s.set_data_dir(data.path().to_path_buf()));
        let stored = || {
            crate::exthost::storage::ExtensionStorage::new(data.path().join("globalStorage"), None)
                .initialize(true, PINNED_LANGUAGE_STATUS_KEY)
        };
        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.files.newUntitledFile", window, cx);
        });
        vcx.run_until_parked();
        let status = |busy: bool| {
            vec![
                json!(1),
                json!({
                    "id": "acme.py/interpreter",
                    "name": "Python Interpreter",
                    "source": "acme",
                    "selector": [{"$serialized": true, "language": "*"}],
                    "label": {"value": "3.12.1 ('venv')", "shortValue": "3.12"},
                    "detail": "recommended",
                    "severity": 2,
                    "busy": busy,
                    "command": {"title": "Select", "tooltip": "Select Interpreter", "id": "py.select", "arguments": []},
                }),
            ]
        };
        send_req(&slot, vcx, 1, "MainThreadLanguages", "$setLanguageStatus", status(true));
        assert!(vcx.debug_bounds("language-status-busy").is_some(), "an unpinned busy item spins the {{}} item");

        let click = |vcx: &mut VisualTestContext, selector: &'static str| {
            let bounds = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} not rendered"));
            vcx.simulate_click(bounds.center(), Modifiers::none());
            vcx.run_until_parked();
        };
        click(vcx, "status-bar-language-status");
        click(vcx, "language-status-pin:0");
        assert!(vcx.debug_bounds("language-status-hover").is_some(), "pinning keeps the hover open");
        assert!(vcx.debug_bounds("status-bar-ext:acme.py/interpreter").is_some());
        assert!(vcx.debug_bounds("language-status-busy").is_none(), "a pinned busy item spins only itself");
        assert_eq!(stored().as_deref(), Some(r#"["acme.py/interpreter"]"#));

        send_req(&slot, vcx, 2, "MainThreadLanguages", "$setLanguageStatus", status(false));
        let entries = wb.read_with(vcx, |wb, cx| wb.pinned_language_entries(cx));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "3.12");
        assert_eq!(entries[0].name, "Python Interpreter (Language Status)");
        assert_eq!(entries[0].tooltip.as_deref(), Some("Select Interpreter"));
        assert_eq!(entries[0].background.as_deref(), Some(WARNING_BG_KEY));
        assert_eq!(entries[0].command, Some(("py.select".to_string(), Vec::new())));

        click(vcx, "language-status-pin:0");
        assert!(vcx.debug_bounds("status-bar-ext:acme.py/interpreter").is_none());
        assert_eq!(stored(), None, "Code-OSS removes the key when nothing is pinned");

        // Right-click on the pinned entry offers Code-OSS's "Hide '{name}'", which unpins it.
        click(vcx, "status-bar-language-status");
        click(vcx, "language-status-pin:0");
        let at = vcx.debug_bounds("status-bar-ext:acme.py/interpreter").expect("pinned entry").center();
        vcx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
        vcx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
        vcx.run_until_parked();
        let labels: Vec<String> = wb.read_with(vcx, |wb, _| {
            wb.context_menu
                .iter()
                .flat_map(|m| &m.entries)
                .filter_map(|e| match e {
                    crate::context_menu::MenuEntry::Action { label, .. } => Some(label.clone()),
                    _ => None,
                })
                .collect()
        });
        assert_eq!(labels, ["Hide 'Python Interpreter (Language Status)'"]);
        click(vcx, "context-menu-item-0");
        assert!(vcx.debug_bounds("status-bar-ext:acme.py/interpreter").is_none());
        assert_eq!(stored(), None);
    }

    #[gpui::test]
    fn language_status_item(cx: &mut TestAppContext) {
        let (_eh, wb, slot, vcx) = boot_fake(cx);

        // Open an untitled editor (plaintext).
        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.files.newUntitledFile", window, cx);
        });
        vcx.run_until_parked();

        // Non-matching selector (rust) should NOT show the {} item.
        send_req(
            &slot,
            vcx,
            1,
            "MainThreadLanguages",
            "$setLanguageStatus",
            vec![
                json!(10),
                json!({
                    "id": "rust.status",
                    "name": "Rust",
                    "source": "rust-ext",
                    "selector": [{"$serialized": true, "language": "rust"}],
                    "label": "Rust ready",
                    "detail": "ok",
                    "severity": 1,
                    "busy": false,
                }),
            ],
        );
        assert!(vcx.debug_bounds("status-bar-language-status").is_none());

        // Wildcard selector (as Code Spell Checker sends) matches active editor.
        send_req(
            &slot,
            vcx,
            2,
            "MainThreadLanguages",
            "$setLanguageStatus",
            vec![
                json!(0),
                json!({
                    "id": "streetsidesoftware.code-spell-checker/cspell-issues",
                    "name": "Issues",
                    "source": "Code Spell Checker",
                    "selector": [{"$serialized": true, "language": "*"}],
                    "label": "$(repo-sync~spin) Issues",
                    "detail": "0 issues found",
                    "severity": 1,
                    "busy": true,
                    "command": {"title": "Show Issues", "id": "cSpell.showIssues", "arguments": []},
                }),
            ],
        );
        let btn = vcx
            .debug_bounds("status-bar-language-status")
            .expect("{} language status item should render");

        // Open hover popup and verify label, detail, and clickable command link.
        vcx.simulate_click(btn.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("language-status-hover").is_some());
        assert!(vcx.debug_bounds("language-status-item:0").is_some());
        let cmd_bounds = vcx
            .debug_bounds("language-status-cmd:0")
            .expect("command link should render in hover");

        let matched = wb.read_with(vcx, |wb, cx| wb.active_language_statuses(cx));
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].label, "$(repo-sync~spin) Issues");
        assert_eq!(matched[0].detail, "0 issues found");

        send_req(
            &slot,
            vcx,
            90,
            "MainThreadCommands",
            "$registerCommand",
            vec![json!("cSpell.showIssues")],
        );
        drain_calls(&slot);
        vcx.simulate_click(cmd_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        let calls = drain_calls(&slot);
        assert!(
            calls.iter().any(|(a, m, args)| a == "ExtHostCommands"
                && m == "$executeContributedCommand"
                && args == &vec![json!("cSpell.showIssues")]),
            "clicking command link should invoke command, got {calls:?}"
        );

        // Removing the status hides the {} item.
        send_req(
            &slot,
            vcx,
            3,
            "MainThreadLanguages",
            "$removeLanguageStatus",
            vec![json!(0)],
        );
        assert!(vcx.debug_bounds("status-bar-language-status").is_none());
    }
}
