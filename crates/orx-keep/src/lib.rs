#![allow(clippy::disallowed_methods)]

mod keeper;
pub mod wire;

#[cfg(unix)]
#[path = "unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

pub use keeper::run;
#[cfg(windows)]
pub use platform::private_stdio;
