//! TextMate grammar loader and core line-by-line tokenizer built on Oniguruma.

mod grammar;
mod regex;
mod rule;
mod state;
mod theme;
mod tokenizer;

pub use grammar::{Grammar, Registry};
pub use state::StateStack;
pub use theme::{FontStyle, TokenStyle, TokenTheme};
pub use tokenizer::{LineTokens, Token};
