//! `lsof` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/lsof.ts`.
//! The four `-i` generators; three ignore their `echo` output and build from the typed tokens.

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(id, "lsof:-i#0" | "lsof:-i#1" | "lsof:-i#2" | "lsof:-i#3")
}

pub(super) fn post_process(
    id: &str,
    stdout: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    let first = ctx.tokens.get(1).map_or("", String::as_str);
    let second = ctx.tokens.get(2).map_or("", String::as_str);
    let names: Vec<String> = match id {
        // `lsof.ts:246-253`
        "lsof:-i#0" => vec!["4".to_string(), "6".to_string()],
        // `lsof.ts:255-267`
        "lsof:-i#1" => {
            let prefix = if first.starts_with("-i4") || first.starts_with("-i6") {
                &first[..3]
            } else if second.starts_with(['4', '6']) {
                // Upstream reads a capture group this regex does not have.
                "undefined"
            } else {
                ""
            };
            ["tcp", "udp", "TCP", "UDP"]
                .iter()
                .map(|p| format!("{prefix}{p}"))
                .collect()
        }
        // `lsof.ts:269-290`
        "lsof:-i#2" => {
            // `/@[^:]*$/`: no `:` after the last `@`.
            let host_part = |t: &str| t.rsplit_once('@').is_some_and(|(_, h)| !h.contains(':'));
            let token = [first, second].into_iter().find(|t| host_part(t)).unwrap_or("@");
            let prefix = token.split('@').next().unwrap_or("");
            stdout
                .split('\n')
                .filter(|line| has_inet_word(line))
                .map(|line| format!("{prefix}@{}", line.split(' ').nth(1).unwrap_or("undefined")))
                .collect()
        }
        // `lsof.ts:292-309`
        "lsof:-i#3" => {
            let token = if first.contains(':') {
                first
            } else if second.split(':').skip(1).any(|after| !after.is_empty()) {
                second
            } else {
                ":"
            };
            let prefix = token.split(':').next().unwrap_or("");
            ["http", "https", "who", "time"]
                .iter()
                .map(|p| format!("{prefix}:{p}"))
                .collect()
        }
        _ => return None,
    };
    Some(names.into_iter().map(GeneratorSuggestion::simple).collect())
}

/// `/inet\b/`: `inet` not followed by a word character (so not `inet6`).
fn has_inet_word(line: &str) -> bool {
    line.match_indices("inet").any(|(i, m)| {
        !line[i + m.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    })
}
