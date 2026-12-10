//! The integrated terminal: screen model, key encoding and (on Windows) ConPTY.

pub mod cell;
pub mod input;
pub mod screen;

pub use cell::{Cell, Color, Flags};
pub use input::{KeyMods, encode_key, encode_paste};
pub use screen::{Modes, Screen};
