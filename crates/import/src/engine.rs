//! `engines.vscode` against the pinned Code-OSS, as `extensionValidator.ts`.

use edoctsur_extensions::CODE_OSS_VERSION;

/// One of major, minor, patch: its base and whether the product's must equal it.
type Part = (u64, bool);

/// Code-OSS `isEngineValid`. The product has no build date, so a `-yyyyMMdd` suffix never excludes.
pub fn is_engine_valid(engine: &str) -> bool {
    let Some((minimum, mut want)) = parse(engine.trim()) else {
        return false;
    };
    if engine == "*" {
        return true;
    }
    let mut parts = CODE_OSS_VERSION.split('.').map(|n| n.parse().unwrap_or(0));
    let have: [u64; 3] = std::array::from_fn(|_| parts.next().unwrap_or(0));
    // The version must be specific enough: the major, and before 1.0.0 the minor too.
    if !want[0].1 || (want[0].0 == 0 && !want[1].1) {
        return false;
    }
    if minimum {
        return have >= want.map(|(base, _)| base);
    }
    // Anything < 1.0.0 is compatible with >= 1.0.0, except exact matches.
    if have[0] == 1 && want[0].0 == 0 && want.iter().any(|(_, must)| !must) {
        want = [(1, true), (0, false), (0, false)];
    }
    for (have, (base, must_equal)) in have.into_iter().zip(want) {
        if have != base {
            return have > base && !must_equal;
        }
    }
    true
}

/// Code-OSS `VERSION_REGEXP`, or `*`; the flag is `>=`.
fn parse(engine: &str) -> Option<(bool, [Part; 3])> {
    if engine == "*" {
        return Some((false, [(0, false); 3]));
    }
    let (minimum, caret, rest) = if let Some(rest) = engine.strip_prefix(">=") {
        (true, false, rest)
    } else if let Some(rest) = engine.strip_prefix('^') {
        (false, true, rest)
    } else {
        (false, false, engine)
    };
    let core = rest.split_once('-').map_or(rest, |(core, _)| core);
    let mut parts = core.split('.');
    let mut out = [(0, false); 3];
    for part in &mut out {
        let text = parts.next()?;
        if text != "x" {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *part = (text.parse().ok()?, true);
        }
    }
    if parts.next().is_some() {
        return None;
    }
    if caret {
        if out[0].0 != 0 {
            out[1].1 = false;
        }
        out[2].1 = false;
    }
    Some((minimum, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_table() {
        for ok in [
            "*", "^1.143.1", "^1.143.0", "^1.100.0", "1.143.1", "1.x.x", "1.143.x", ">=1.0.0",
            ">=1.143.1", "^0.10.0", "^1.143.1-20300101", " ^1.90.0 ",
        ] {
            assert!(is_engine_valid(ok), "{ok}");
        }
        for bad in [
            "^1.143.2", "^1.144.0", "^2.0.0", "1.143.0", "1.142.x", ">=1.143.2", ">=2.0.0",
            "x.x.x", "0.10.0", "1.143", "~1.143.0", "nonsense", "",
        ] {
            assert!(!is_engine_valid(bad), "{bad}");
        }
    }
}
