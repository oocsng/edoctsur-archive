//! The integrated terminal: screen model, key encoding, shell profiles and (on Windows) ConPTY.

pub mod cell;
pub mod input;
pub mod profiles;
#[cfg(windows)]
pub mod pty;
pub mod screen;

pub use cell::{Cell, Color, Flags};
pub use input::{KeyMods, encode_key, encode_paste};
pub use profiles::{Profile, default_profile, windows_profiles};
#[cfg(windows)]
pub use pty::{Pty, PtyEvent};
pub use screen::{Modes, Screen};
