pub mod gateway;
pub mod host;
pub mod keep;
pub mod ssh;
pub mod transport;

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
