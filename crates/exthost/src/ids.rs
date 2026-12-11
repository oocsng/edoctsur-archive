//! RPC proxy id table generated from Code-OSS's `extHost.protocol.js`.

use std::collections::HashMap;
use std::sync::OnceLock;

const RPC_IDS_JSON: &str = include_str!("../rpc-ids.json");

struct Table {
    main: Box<[Option<Box<str>>]>,
    ext_host: HashMap<Box<str>, u8>,
}

impl Table {
    fn load() -> Self {
        let root: serde_json::Value =
            serde_json::from_str(RPC_IDS_JSON).expect("embedded rpc-ids.json must be valid JSON");
        let mut main: Vec<Option<Box<str>>> = vec![None; 256];
        for (name, id) in root["main"].as_object().expect("rpc-ids.json missing `main`") {
            let id = u8::try_from(id.as_u64().expect("rpc id must be u8"))
                .expect("rpc id out of u8 range");
            main[id as usize] = Some(name.as_str().into());
        }
        let mut ext_host = HashMap::new();
        for (name, id) in root["extHost"].as_object().expect("rpc-ids.json missing `extHost`") {
            let id = u8::try_from(id.as_u64().expect("rpc id must be u8"))
                .expect("rpc id out of u8 range");
            ext_host.insert(name.as_str().into(), id);
        }
        Self { main: main.into_boxed_slice(), ext_host }
    }

    fn get() -> &'static Self {
        static TABLE: OnceLock<Table> = OnceLock::new();
        TABLE.get_or_init(Self::load)
    }
}

pub struct Ids;

impl Ids {
    pub fn main_name(rpc_id: u8) -> Option<&'static str> {
        Table::get().main[rpc_id as usize].as_deref()
    }

    pub fn ext_host(name: &str) -> Option<u8> {
        Table::get().ext_host.get(name).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_table_has_the_actors_this_plan_uses() {
        let main_actors = [
            "MainThreadWindow",
            "MainThreadStorage",
            "MainThreadExtensionService",
            "MainThreadConsole",
            "MainThreadErrors",
            "MainThreadLogger",
            "MainThreadOutputService",
            "MainThreadTelemetry",
            "MainThreadFileSystem",
            "MainThreadCommands",
            "MainThreadTreeViews",
            "MainThreadConfiguration",
            "MainThreadDocuments",
            "MainThreadTextEditors",
            "MainThreadBulkEdits",
            "MainThreadDiagnostics",
            "MainThreadLanguageFeatures",
            "MainThreadLanguages",
            "MainThreadStatusBar",
            "MainThreadMessageService",
            "MainThreadQuickOpen",
        ];
        for actor in main_actors {
            let found = (1..=u8::MAX).any(|id| Ids::main_name(id) == Some(actor));
            assert!(found, "missing main actor {actor}");
        }
        assert_eq!(Ids::main_name(0), None);

        let ext_host_actors = [
            "ExtHostExtensionService",
            "ExtHostWorkspace",
            "ExtHostConfiguration",
            "ExtHostDocumentsAndEditors",
            "ExtHostDocuments",
            "ExtHostEditors",
            "ExtHostWindow",
            "ExtHostCommands",
            "ExtHostDiagnostics",
            "ExtHostLanguageFeatures",
            "ExtHostQuickOpen",
        ];
        for actor in ext_host_actors {
            assert!(Ids::ext_host(actor).is_some(), "missing extHost actor {actor}");
        }
        assert_eq!(Ids::ext_host("ExtHostDoesNotExist"), None);
    }
}
