pub use orx_chats::report;
pub use orx_runs::engine::watch::*;

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::error::Result;
use crate::local::harness::{Harness, OneShot, OneShotReply};

struct ChatAgents;

impl LookAgents for ChatAgents {
    fn agent(&self, harness: &str) -> Option<Box<dyn LookAgent>> {
        crate::local::harness::chat_harness(harness)
            .map(|agent| Box::new(ChatAgent(agent)) as Box<dyn LookAgent>)
    }
}

struct ChatAgent(Box<dyn Harness>);

#[async_trait]
impl LookAgent for ChatAgent {
    fn name(&self) -> &str {
        self.0.name()
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        self.0.one_shot_without_tools(request).await
    }
}

pub(crate) async fn keep_watching<Agents, Detected>(
    agents: Agents,
    stop: tokio::sync::watch::Receiver<()>,
) where
    Agents: Fn() -> Detected,
    Detected: std::future::Future<Output = Value>,
{
    orx_runs::engine::watch::keep_watching(Arc::new(ChatAgents), agents, stop).await
}
