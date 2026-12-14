pub use orx_agents::usage::*;

use std::sync::Arc;

use std::time::Instant;

use serde::Serialize;

use crate::local::chat::ChatHost;

use crate::ui_event::UiEvent;

#[derive(Debug, Clone, Default, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    pub plans: Option<Vec<PlanUsage>>,
    pub days: Vec<String>,
    pub agents: Vec<AgentSpend>,
    pub compute: Vec<BackendSpend>,
    pub limits: Vec<crate::store::UsageLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatSpend>,
}

pub fn observed(host: &Arc<ChatHost>, harness: &str, profile: Option<&str>) {
    let now = Instant::now();
    let claimed = PLANS.claim(Some((harness, profile)), now, false);
    let deferred = if claimed.is_empty() {
        match PLANS.defer(harness, profile, now) {
            Some(wait) => Some(wait),
            None => return,
        }
    } else {
        None
    };
    let (host, harness, profile) = (
        host.clone(),
        harness.to_string(),
        profile.map(str::to_string),
    );
    tokio::spawn(async move {
        let claimed = match deferred {
            None => claimed,
            Some(mut wait) => loop {
                tokio::time::sleep(crate::config::paced(wait)).await;
                let now = Instant::now();
                let claimed = PLANS.claim(Some((&harness, profile.as_deref())), now, false);
                if !claimed.is_empty() {
                    break claimed;
                }
                match PLANS.still_deferred(&harness, profile.as_deref(), now) {
                    Some(left) => wait = left,
                    None => return,
                }
            },
        };
        if claimed.is_empty() {
            return;
        }
        PLANS.read(claimed, &host.codex).await;
        host.emit_event(UiEvent::UsageChanged {});
    });
}
