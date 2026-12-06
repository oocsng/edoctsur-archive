//! TextMate grammar loader and core line-by-line tokenizer built on Oniguruma.

mod cache;
mod grammar;
mod regex;
mod rule;
pub mod semantic;
mod state;
mod theme;
mod tokenizer;

pub use cache::{MAX_TOKENIZATION_LINE_LENGTH, StyledToken, TokenCache};
pub use grammar::{Grammar, Registry};
pub use state::StateStack;
pub use theme::{FontStyle, TokenStyle, TokenTheme};
pub use tokenizer::{LineTokens, Token};
