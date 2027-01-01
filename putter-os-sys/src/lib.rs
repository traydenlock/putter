//! Safe wrappers for the Windows and macOS calls that Putter needs, kept apart
//! because the other crates allow no `unsafe`. Empty on Linux.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
pub use windows::*;
