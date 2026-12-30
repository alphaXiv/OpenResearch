#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

pub mod commands;
pub mod events {
    pub mod frames;
    pub mod relay;
    mod sse;
}
pub mod gateway;
pub mod host;
