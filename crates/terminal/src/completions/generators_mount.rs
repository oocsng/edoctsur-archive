//! `mount` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/mount.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(id, "mount:#0" | "mount:#1")
}

pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    let lines = stdout.trim().split('\n');
    Some(match id {
        // `mount.ts:9-22`: `/proc/partitions` has a two-line header.
        "mount:#0" => lines
            .skip(2)
            .filter_map(|line| line.rsplit(' ').next().filter(|blk| !blk.is_empty()))
            .map(|blk| GeneratorSuggestion::described(format!("/dev/{blk}"), "Block device"))
            .collect(),
        // `mount.ts:23-35`
        "mount:#1" => lines
            .filter(|blk| !blk.is_empty())
            .map(|blk| {
                GeneratorSuggestion::described(
                    format!("/dev/mapper/{blk}"),
                    "Mapped block device",
                )
            })
            .collect(),
        _ => return None,
    })
}
