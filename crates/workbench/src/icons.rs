//! Codicon name to code point. Names and values come from Code-OSS (see assets/NOTICE.md).
use std::collections::HashMap;
use std::sync::OnceLock;

pub fn codepoint(name: &str) -> Option<char> {
    static MAP: OnceLock<HashMap<String, u32>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        serde_json::from_str(include_str!("../../../assets/codicons/codicons.json")).expect("codicons.json is valid")
    });
    map.get(name).copied().and_then(char::from_u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_activity_bar_icons() {
        for n in ["files", "search", "source-control", "debug-alt", "extensions", "account", "settings-gear", "chevron-right", "close", "circle-filled"] {
            assert!(codepoint(n).is_some(), "{n}");
        }
    }
}
