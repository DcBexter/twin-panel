//! The icon beside the clock, behind which a minimized window waits when the settings ask for that. Each system has its
//! own way; `set` is what they share.

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(all(unix, not(target_os = "macos")))]
pub use linux::{set, window};
#[cfg(windows)]
pub use windows::set;

#[cfg(target_os = "macos")]
pub fn set(_on: bool, _de: bool) {}
