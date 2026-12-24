// The backends adopt the shared modules one at a time, and Linux has none.
// Drop these `allow`s once both the macOS and Windows backends use them.
#[allow(dead_code)]
mod input;
#[cfg(any(target_os = "windows", target_os = "macos"))]
mod pos;
#[allow(dead_code)]
mod print_settings;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use macos as platform;

#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub use windows as platform;
