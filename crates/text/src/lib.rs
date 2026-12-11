mod buffer;
mod file;
mod history;
mod position;

pub use buffer::{Buffer, Eol, LoadError, MAX_OPEN_BYTES, TextChange};
pub use file::{load, save_atomic};
pub use position::{Edit, Position, Range};

/// Coarse syntax classification derived from TextMate scopes (mirrors VS Code's `StandardTokenType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StandardTokenType {
    #[default]
    Other,
    Comment,
    String,
    RegEx,
}
