#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

mod db;
pub mod gateway;
pub mod host;
pub mod ssh;
pub mod transport;

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
