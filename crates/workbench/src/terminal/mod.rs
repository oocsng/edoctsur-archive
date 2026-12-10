//! Integrated terminal instances and view in the bottom panel.
mod element;
mod skip_shell;
#[cfg(test)]
mod tests;
mod view;

pub use element::resolve_color;
use skip_shell::should_skip_shell;
pub use view::{TerminalEvent, TerminalInstance, TerminalView, Terminals};
