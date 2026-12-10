//! `dd` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/dd.ts`.

use super::generators::GeneratorSuggestion;

const TO_ASCII: &str =
    "The same as 'unblock' except characters are translated from EBCDIC to ASCII";
const FROM_ASCII: &str = "The same as the 'block' value except that characters are translated from ASCII to EBCDIC after the records are converted";

/// `convValues` (`dd.ts:1-98`).
const CONV_VALUES: &[(&str, &str)] = &[
    ("ascii", TO_ASCII),
    ("oldascii", TO_ASCII),
    (
        "block",
        "Treats the input as a sequence of newline or EOF-terminated variable length records of independent input and output block boundaries",
    ),
    ("ebcdic", FROM_ASCII),
    ("ibm", FROM_ASCII),
    ("oldebcdic", FROM_ASCII),
    ("oldibm", FROM_ASCII),
    ("lcase", "Transform uppercase characters into lowercase characters"),
    ("noerror", "Do not stop processing on an input error"),
    (
        "notrunc",
        "Do not truncate the output file. This will preserve any blocks in the output file not explicitly written by dd",
    ),
    ("osync", "Pad the final output block to the full output block size"),
    (
        "sparse",
        "If one or more output blocks would consist solely of NUL bytes, try to seek the output file by the required space instead of filling them with NULs, resulting in a sparse file",
    ),
    ("swab", "Swap every pair of input bytes"),
    ("sync", "Pad every input block to the input buffer size"),
    ("ucase", "Transform lowercase characters into uppercase characters"),
    (
        "unblock",
        "Treats the input as a sequence of fixed length records independent of input and output block boundaries",
    ),
];

pub(super) fn has_custom(id: &str) -> bool {
    id == "dd:conv"
}

/// `conv=` values (`dd.ts:227-230`).
pub(super) fn custom(id: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_custom(id).then(|| {
        CONV_VALUES
            .iter()
            .map(|(name, desc)| GeneratorSuggestion::described(*name, *desc))
            .collect()
    })
}
