//! The one crate allowed the calls `clippy.toml` bans everywhere else (raw `Command::new`,
//! `dirs::*`, `reqwest` client constructors), so every caller gets the user's environment.

pub mod home;
pub mod net;
pub mod process;
pub mod shell_env;
