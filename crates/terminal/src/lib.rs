//! The integrated terminal: screen model, key encoding and (on Windows) ConPTY.

pub mod cell;
pub mod screen;

pub use cell::{Cell, Color, Flags};
pub use screen::{Modes, Screen};
