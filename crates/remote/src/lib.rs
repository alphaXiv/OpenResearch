#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

mod db;
pub mod events {
    pub mod frames;
    pub mod relay;
    mod sse;
}
pub mod gateway;
pub mod host;
pub mod ssh;
pub mod transport;

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
