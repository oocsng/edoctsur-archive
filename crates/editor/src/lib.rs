mod commands;
mod language;
mod movement;
mod selection;
mod words;

pub use commands::{Command, Effect, EditorState};
pub use language::{LanguageConfig, NoKinds, TokenKinds};
pub use movement::{col_len, col_to_byte, visible_col};
pub use selection::Selection;
pub use words::word_at;

/// VS Code's defaults (tabSize 4, insertSpaces true, the default word separators).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditOptions {
    pub tab_size: u32,
    pub insert_spaces: bool,
    pub word_separators: String,
}

impl Default for EditOptions {
    fn default() -> Self {
        EditOptions { tab_size: 4, insert_spaces: true, word_separators: "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?".to_string() }
    }
}
