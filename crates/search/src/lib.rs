mod find;
mod query;
mod replace;

pub use find::{MATCHES_LIMIT, find_in_buffer, find_in_line};
pub use query::{Matcher, TextQuery};
pub use replace::ReplacePattern;
