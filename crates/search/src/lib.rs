mod find;
mod query;
mod replace;
mod text;
mod walk;

pub use find::{MATCHES_LIMIT, find_in_buffer, find_in_line};
pub use query::{Matcher, TextQuery};
pub use replace::ReplacePattern;
pub use text::{FileMatch, LineMatch, SearchStats, search};
pub use walk::{SearchOptions, list_files};
