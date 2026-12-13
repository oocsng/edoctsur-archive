//! `MainThreadCommands` service: command registration, execution, activation-on-command, and `_setContext`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use edoctsur_exthost::activation;
use edoctsur_exthost::host::{Reply, Request};
use gpui::{App, Context, Entity, Task, Window};
use serde_json::{Value, json};

use crate::app::{ContributionsGlobal, Workbench};
use crate::commands::COMMANDS;
use crate::exthost::router::Routed;
use crate::exthost::{ExtHostGlobal, ExtHostService, code_extensions};
use crate::keymap::{KEYMAP, WHEN_KEYMAP};
use crate::notifications::Severity;
use crate::when::ContextKeys;

const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct CommandRegistry {
    registered: HashSet<String>,
    waiters: HashMap<String, Vec<async_channel::Sender<bool>>>,
    context: ContextKeys,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, id: String) {
        self.registered.insert(id.clone());
        if let Some(txs) = self.waiters.remove(&id) {
            for tx in txs {
                let _ = tx.try_send(true);
            }
        }
    }

    pub fn unregister(&mut self, id: &str) {
        self.registered.remove(id);
    }

    pub fn is_registered(&self, id: &str) -> bool {
        self.registered.contains(id)
    }

    pub fn registered(&self) -> &HashSet<String> {
        &self.registered
    }

    pub fn wait_for(&mut self, id: &str) -> async_channel::Receiver<bool> {
        let (tx, rx) = async_channel::bounded(1);
        self.waiters.entry(id.to_owned()).or_default().push(tx);
        rx
    }

    pub fn set_context(&mut self, key: &str, value: &Value) {
        self.context.set_json(key, value);
    }

    pub fn context(&self) -> &ContextKeys {
        &self.context
    }

    pub fn reset_host_state(&mut self) {
        self.registered.clear();
        self.waiters.clear();
        self.context = ContextKeys::new();
    }
}

fn is_set_context(id: &str) -> bool {
    id == "_setContext" || id == "setContext"
}

fn set_context_from_args(args: &[Value], cx: &mut App) {
    let Some(key) = args.first().and_then(Value::as_str) else {
        return;
    };
    let val = args.get(1).unwrap_or(&Value::Null);
    let updated_ctx = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()).map(|eh| {
        eh.update(cx, |svc, _| {
            svc.commands_mut().set_context(key, val);
            svc.commands().context().clone()
        })
    });
    if let (Some(ctx), Some(oc)) = (updated_ctx, cx.try_global::<super::output::OutputChannelsGlobal>().map(|g| g.0.clone())) {
        oc.update(cx, |c, cx| {
            if c.sync_when(&ctx) {
                cx.notify();
            }
        });
    }
}

fn is_contributed_command(id: &str, cx: &App) -> bool {
    let declared = cx
        .try_global::<ContributionsGlobal>()
        .is_some_and(|g| g.0.commands.iter().any(|c| c.command == id));
    if declared {
        return true;
    }
    let event = format!("onCommand:{id}");
    !activation::matching(&code_extensions(cx), &event).is_empty()
}

fn is_builtin_command(id: &str) -> bool {
    is_set_context(id)
        || COMMANDS.iter().any(|c| c.id == id)
        || KEYMAP.iter().any(|(_, c)| *c == id)
        || WHEN_KEYMAP.iter().any(|(_, c, _)| *c == id)
}

fn run_builtin(
    id: &str,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> bool {
    if wb.run_command(id, window, cx) {
        return true;
    }
    if let Some(view) = wb.area.active_view().cloned()
        && view.update(cx, |v, cx| v.run_command(id, window, cx))
    {
        return true;
    }
    false
}

/// True when `id` can be handled by the extension command pipeline (context key, registered, or contributed).
pub fn can_execute(id: &str, cx: &App) -> bool {
    if is_set_context(id) {
        return true;
    }
    let registered = cx
        .try_global::<ExtHostGlobal>()
        .is_some_and(|g| g.0.read(cx).commands().is_registered(id));
    registered || is_contributed_command(id, cx)
}

fn call_contributed(
    eh: &Entity<ExtHostService>,
    id: &str,
    args: Vec<Value>,
    cx: &App,
) -> Option<edoctsur_exthost::host::Call> {
    let mut rpc_args = Vec::with_capacity(1 + args.len());
    rpc_args.push(json!(id));
    rpc_args.extend(args);
    eh.read(cx)
        .call("ExtHostCommands", "$executeContributedCommand", rpc_args)
}

fn reply_to_value(res: Result<Reply, edoctsur_exthost::host::RpcError>) -> Result<Value, String> {
    match res {
        Ok(Reply::Json(v)) => Ok(v),
        Ok(Reply::Empty | Reply::Buffer(_)) => Ok(Value::Null),
        Err(e) => Err(e.to_string()),
    }
}

/// Executes a command: registered extension command, else activates a contributed command and waits
/// up to 10s for `$registerCommand`, else runs built-in `Workbench::run_command`, else errors.
pub fn execute(
    id: &str,
    args: Vec<Value>,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Task<Result<Value, String>> {
    if is_set_context(id) {
        set_context_from_args(&args, cx);
        cx.notify();
        return Task::ready(Ok(Value::Null));
    }

    if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        if eh.read(cx).commands().is_registered(id) {
            return match call_contributed(&eh, id, args, cx) {
                Some(call) => cx.background_executor().spawn(async move { reply_to_value(call.await) }),
                None => Task::ready(Err(format!("command '{id}' not found"))),
            };
        }

        if is_contributed_command(id, cx) {
            let rx = eh.update(cx, |svc, _| svc.commands_mut().wait_for(id));
            let event = format!("onCommand:{id}");
            eh.update(cx, |svc, cx| svc.fire(&event, cx));
            let id_owned = id.to_owned();
            return cx.spawn(async move |_, cx| {
                let bg = cx.background_executor().clone();
                let (done_tx, done_rx) = async_channel::bounded::<bool>(1);
                let rx_tx = done_tx.clone();
                let _wait_task = bg.spawn(async move {
                    let ok = matches!(rx.recv().await, Ok(true));
                    let _ = rx_tx.try_send(ok);
                });
                let timer_bg = bg.clone();
                let _timeout_task = bg.spawn(async move {
                    timer_bg.timer(REGISTER_TIMEOUT).await;
                    let _ = done_tx.try_send(false);
                });
                let registered = matches!(done_rx.recv().await, Ok(true));
                if !registered {
                    return Err(format!("command '{id_owned}' not found"));
                }
                let call = cx.update(|cx| call_contributed(&eh, &id_owned, args, cx));
                match call {
                    Some(call) => reply_to_value(call.await),
                    None => Err(format!("command '{id_owned}' not found")),
                }
            });
        }
    }

    // Takes arguments, which `run_builtin` has no room for.
    if id == "workbench.extensions.installExtension" {
        let Some(extension) = args.first().and_then(Value::as_str) else {
            return Task::ready(Err(format!("command '{id}' needs an extension id")));
        };
        let pre_release = args.get(1).is_some_and(|options| options["installPreReleaseVersion"] == true);
        let task = wb.install_by_id(extension, pre_release, cx);
        return cx.spawn(async move |_, _| task.await.map(|()| Value::Null));
    }

    if id == crate::lsp::apply::CONFIGURE_DEFAULT_FORMATTER_CMD {
        crate::lsp::apply::configure_default_formatter_for_active(wb, window, cx);
        return Task::ready(Ok(Value::Null));
    }

    if run_builtin(id, wb, window, cx) {
        return Task::ready(Ok(Value::Null));
    }

    Task::ready(Err(format!("command '{id}' not found")))
}

/// Runs `execute` and shows an Error notification if it fails (for palette, keybindings, menus).
pub fn execute_and_notify(
    id: &str,
    args: Vec<Value>,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    let task = execute(id, args, wb, window, cx);
    cx.spawn_in(window, async move |this, cx| {
        if let Err(err) = task.await {
            let _ = this.update_in(cx, |wb, window, cx| {
                wb.notify(Severity::Error, err, Vec::new(), window, cx);
            });
        }
    })
    .detach();
}

pub fn handle(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    match req.method.as_str() {
        "$registerCommand" => {
            if let Some(id) = req.args.first().and_then(Value::as_str)
                && !id.is_empty()
                && let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone())
            {
                eh.update(cx, |svc, _| svc.commands_mut().register(id.to_owned()));
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$unregisterCommand" => {
            if let Some(id) = req.args.first().and_then(Value::as_str)
                && let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone())
            {
                eh.update(cx, |svc, _| svc.commands_mut().unregister(id));
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$getCommands" => {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            let mut push = |id: &str| {
                if seen.insert(id.to_owned()) {
                    out.push(id.to_owned());
                }
            };
            push("_setContext");
            push("setContext");
            for cmd in COMMANDS {
                push(cmd.id);
            }
            for &(_, id) in KEYMAP {
                push(id);
            }
            for &(_, id, _) in WHEN_KEYMAP {
                push(id);
            }
            if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
                for id in eh.0.read(cx).commands().registered() {
                    push(id);
                }
            }
            Routed::Now(Ok(Reply::Json(json!(out))))
        }
        "$executeCommand" => {
            let Some(id) = req.args.first().and_then(Value::as_str) else {
                return Routed::Now(Err("missing command id".to_owned()));
            };
            let cmd_args = req
                .args
                .get(1)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let retry = req.args.get(2).and_then(Value::as_bool).unwrap_or(false);

            if is_set_context(id) {
                set_context_from_args(&cmd_args, cx);
                cx.notify();
                return Routed::Now(Ok(Reply::Empty));
            }

            let is_registered = cx
                .try_global::<ExtHostGlobal>()
                .is_some_and(|g| g.0.read(cx).commands().is_registered(id));

            if retry && !cmd_args.is_empty() && !is_registered && !is_builtin_command(id) {
                if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                    let event = format!("onCommand:{id}");
                    eh.update(cx, |svc, cx| svc.fire(&event, cx));
                }
                return Routed::Now(Err("$executeCommand:retry".to_owned()));
            }

            if !is_registered && !is_contributed_command(id, cx) && run_builtin(id, wb, window, cx) {
                return Routed::Now(Ok(Reply::Empty));
            }

            let req_id = req.req;
            let task = execute(id, cmd_args, wb, window, cx);
            let eh = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone());
            cx.spawn(async move |_, cx| {
                let res = task.await;
                let reply = res.map(|v| if v.is_null() { Reply::Empty } else { Reply::Json(v) });
                if let Some(eh) = eh {
                    cx.update(|cx| eh.read(cx).reply(req_id, reply));
                }
            })
            .detach();
            Routed::Later
        }
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::exthost::{ExtensionsGlobal, OutputChannels, OutputChannelsGlobal};
    use crate::scale::UiScale;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle};
    use edoctsur_extensions::{CommandContribution, Contributions, Extension, MenuItem};
    use edoctsur_theme::Theme;
    use gpui::{AppContext, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir()
                .join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    fn drain_calls(host: &mut FakeHost) -> Vec<(String, String, Vec<Value>)> {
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

    fn drain_replies(host: &mut FakeHost) -> Vec<(u32, Result<Reply, String>)> {
        let mut out = Vec::new();
        while let Some(cmd) = host.try_recv() {
            if let FakeHostCmd::Reply { req, res } = cmd {
                out.push((req, res));
            }
        }
        out
    }

    type FakeHostList = Rc<RefCell<Vec<FakeHost>>>;

    fn setup(
        cx: &mut TestAppContext,
        exts: Vec<Extension>,
        contribs: Contributions,
    ) -> (
        Entity<ExtHostService>,
        Entity<Workbench>,
        FakeHostList,
        &mut VisualTestContext,
    ) {
        let fakes: FakeHostList = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
            cx.set_global(ContributionsGlobal(contribs));
            cx.set_global(ExtensionsGlobal(exts));
            cx.set_global(OutputChannelsGlobal(oc));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        (eh, wb, fakes, vcx)
    }

    #[gpui::test]
    fn contributed_commands_in_palette(cx: &mut TestAppContext) {
        let mut menus = HashMap::new();
        menus.insert(
            "commandPalette".to_owned(),
            vec![MenuItem {
                command: "acme.hidden".into(),
                when: Some("false".into()),
                group: None,
            }],
        );
        let contribs = Contributions {
            commands: vec![
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.visible".into(),
                    title: "Do Thing".into(),
                    category: Some("Acme".into()),
                    enablement: None,
                    icon: None,
                },
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.hidden".into(),
                    title: "Hidden Thing".into(),
                    category: Some("Acme".into()),
                    enablement: None,
                    icon: None,
                },
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.gated".into(),
                    title: "Gated Thing".into(),
                    category: Some("Acme".into()),
                    enablement: Some("acme.enabled".into()),
                    icon: None,
                },
            ],
            menus,
            ..Default::default()
        };

        let (eh, wb, _fakes, vcx) = setup(cx, Vec::new(), contribs);

        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">Acme", window, cx));
        vcx.run_until_parked();

        let labels: Vec<String> = wb.read_with(vcx, |wb, _| {
            wb.quick_items().iter().map(|i| i.label.clone()).collect()
        });
        assert!(labels.contains(&"Acme: Do Thing".to_owned()), "{labels:?}");
        assert!(!labels.contains(&"Acme: Hidden Thing".to_owned()), "{labels:?}");
        assert!(!labels.contains(&"Acme: Gated Thing".to_owned()), "{labels:?}");

        // Enabling the context key makes the enablement-gated command appear.
        eh.update(vcx, |svc, _| {
            svc.commands_mut().set_context("acme.enabled", &json!(true));
        });
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">Acme", window, cx));
        vcx.run_until_parked();
        let labels2: Vec<String> = wb.read_with(vcx, |wb, _| {
            wb.quick_items().iter().map(|i| i.label.clone()).collect()
        });
        assert!(labels2.contains(&"Acme: Gated Thing".to_owned()), "{labels2:?}");
    }

    #[gpui::test]
    fn execute_activates_then_runs(cx: &mut TestAppContext) {
        let ext = Extension {
            id: "acme.cmd".into(),
            dir: crate::exthost::fixture_ext_dir("acme.cmd"),
            builtin: false,
            manifest: json!({
                "name": "cmd",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "contributes": {
                    "commands": [{ "command": "acme.x", "title": "Run X" }]
                }
            }),
        };
        let contribs = edoctsur_extensions::contributions(std::slice::from_ref(&ext));
        let (_eh, wb, fakes, vcx) = setup(cx, vec![ext], contribs);

        let task = wb.update_in(vcx, |wb, window, cx| {
            execute("acme.x", Vec::new(), wb, window, cx)
        });
        vcx.run_until_parked();

        assert_eq!(fakes.borrow().len(), 1, "host should start lazily");
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();

        let startup_calls = drain_calls(&mut fakes.borrow_mut()[0]);
        assert!(
            startup_calls.iter().any(|(a, m, args)| {
                a == "ExtHostExtensionService"
                    && m == "$activateByEvent"
                    && args.first() == Some(&json!("onCommand:acme.x"))
            }),
            "expected onCommand:acme.x activation: {startup_calls:?}"
        );

        // Fake host registers the command; execute should then invoke $executeContributedCommand.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadCommands",
            method: "$registerCommand".into(),
            args: vec![json!("acme.x")],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();

        let mut called = false;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                args,
                reply,
                ..
            } = cmd
                && actor == "ExtHostCommands"
                && method == "$executeContributedCommand"
            {
                assert_eq!(args, vec![json!("acme.x")]);
                reply.send(Ok(Reply::Json(json!("ok"))));
                called = true;
            }
        }
        assert!(called, "expected $executeContributedCommand call");
        vcx.run_until_parked();
        let res = futures::executor::block_on(task);
        assert_eq!(res, Ok(json!("ok")));
    }

    #[gpui::test]
    fn set_context_from_extension(cx: &mut TestAppContext) {
        let ext = Extension {
            id: "acme.spell".into(),
            dir: crate::exthost::fixture_ext_dir("acme.spell"),
            builtin: false,
            manifest: json!({
                "name": "spell",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };
        let (eh, wb, fakes, vcx) = setup(cx, vec![ext], Contributions::default());

        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 10,
            actor: "MainThreadCommands",
            method: "$executeCommand".into(),
            args: vec![
                json!("_setContext"),
                json!(["cSpell.context.showDecorations", true]),
                json!(true),
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();

        let replies = drain_replies(&mut fakes.borrow_mut()[0]);
        assert!(
            replies.iter().any(|(id, r)| *id == 10 && r.is_ok()),
            "expected OK reply: {replies:?}"
        );

        let is_set = wb.update_in(vcx, |wb, window, cx| {
            wb.context_keys(window, cx)
                .get_bool("cSpell.context.showDecorations")
        });
        assert!(is_set);

        // null removes the key.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 11,
            actor: "MainThreadCommands",
            method: "$executeCommand".into(),
            args: vec![
                json!("setContext"),
                json!(["cSpell.context.showDecorations", null]),
                json!(false),
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        let is_set_after = wb.update_in(vcx, |wb, window, cx| {
            wb.context_keys(window, cx)
                .get_bool("cSpell.context.showDecorations")
        });
        assert!(!is_set_after);
    }

    #[gpui::test]
    fn execute_builtin_from_extension(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("demo.txt");
        std::fs::write(&file, "before").unwrap();

        let ext = Extension {
            id: "acme.saver".into(),
            dir: crate::exthost::fixture_ext_dir("acme.saver"),
            builtin: false,
            manifest: json!({
                "name": "saver",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };
        let (eh, wb, fakes, vcx) = setup(cx, vec![ext], Contributions::default());

        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        // Open file and edit it so it is dirty.
        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(file.clone(), false, window, cx);
            let view = wb.area.active_view().unwrap().clone();
            view.update(cx, |v, cx| {
                v.state.exec(edoctsur_editor::Command::Type("after ".into()));
                v.edited(cx);
            });
        });
        vcx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");

        // Extension executes built-in save command.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 20,
            actor: "MainThreadCommands",
            method: "$executeCommand".into(),
            args: vec![json!("workbench.action.files.save"), json!([]), json!(false)],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();

        let replies = drain_replies(&mut fakes.borrow_mut()[0]);
        assert!(
            replies.iter().any(|(id, r)| *id == 20 && r.is_ok()),
            "expected OK reply: {replies:?}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after before");
    }
}
