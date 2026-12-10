//! The integrated terminal: screen model, key encoding, shell profiles and (on Windows) ConPTY.

pub mod cell;
pub mod input;
pub mod profiles;
#[cfg(windows)]
pub mod pty;
pub mod screen;

pub use cell::{Cell, Color, Flags};
pub use input::{KeyMods, MouseReport, MouseReportAction, MouseReportButton, encode_key, encode_mouse, encode_paste};
pub use profiles::{Profile, default_profile, windows_profiles};
#[cfg(windows)]
pub use pty::{Pty, PtyEvent};
pub use screen::{CursorShape, Modes, MouseEncoding, MouseProtocol, Screen};
