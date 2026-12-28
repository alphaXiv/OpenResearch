use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::mpsc;

use agents_contract::transcript::{SteerMessage, WirePart};
use agents_shared::Turn;
use serde_json::Value;

use super::state::pending_steer;
use crate::process::host::ClaudeClient;

fn running_shell(part: &WirePart) -> bool {
    part.tool.as_deref() == Some("Bash")
        && part.state.as_ref().is_some_and(|state| {
            state.status == "running"
                && !state
                    .input
                    .as_ref()
                    .is_some_and(|input| input["run_in_background"] == true)
        })
}

#[derive(Default)]
pub(super) struct ForegroundShells {
    running: HashSet<String>,
    inflight: HashSet<String>,
}

impl ForegroundShells {
    pub(super) fn restore(&mut self, ctx: &mut Turn<'_>) {
        self.running.extend(
            ctx.sink
                .parts()
                .iter()
                .filter(|p| running_shell(p))
                .map(|p| p.id.clone()),
        );
    }

    pub(super) fn observe(
        &mut self,
        ctx: &mut Turn<'_>,
        client: &Arc<ClaudeClient>,
        event: &Value,
        sent: &[SteerMessage],
        results: &mpsc::UnboundedSender<(String, bool)>,
    ) {
        if event["type"] != "system" {
            return;
        }
        let Some(tool) = event["tool_use_id"].as_str() else {
            return;
        };
        match event["subtype"].as_str() {
            Some("task_started")
                if event["task_type"] == "local_bash" && event["is_backgrounded"] == false =>
            {
                self.running.insert(tool.to_string());
                self.background_if_waiting(ctx, client, sent, results);
            }
            Some("task_notification" | "task_started") => {
                self.running.remove(tool);
                self.inflight.remove(tool);
            }
            _ => {}
        }
    }

    pub(super) fn background_if_waiting(
        &mut self,
        ctx: &mut Turn<'_>,
        client: &Arc<ClaudeClient>,
        sent: &[SteerMessage],
        results: &mpsc::UnboundedSender<(String, bool)>,
    ) {
        if !sent.is_empty()
            && pending_steer(ctx, |steer| {
                steer.orx.is_none() && sent.iter().any(|item| item.id == steer.id)
            })
            .is_some()
        {
            self.background(ctx, client, results);
        }
    }

    pub(super) fn background(
        &mut self,
        ctx: &mut Turn<'_>,
        client: &Arc<ClaudeClient>,
        results: &mpsc::UnboundedSender<(String, bool)>,
    ) {
        for part in ctx
            .sink
            .parts()
            .iter()
            .filter(|part| self.running.contains(&part.id) && running_shell(part))
        {
            if self.inflight.insert(part.id.clone()) {
                client.background_shell(part.id.clone(), results.clone());
            }
        }
    }

    pub(super) fn confirmed(&mut self, result: &(String, bool)) {
        self.inflight.remove(&result.0);
        if result.1 {
            self.running.remove(&result.0);
        }
    }
}
