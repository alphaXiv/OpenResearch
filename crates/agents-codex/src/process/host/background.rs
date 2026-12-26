use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use agents_contract::{BackgroundTasks, SessionNote};
use serde::Deserialize;
use serde_json::{json, Value};
use system::error::{anyhow, Result};

use super::CodexClient;

const BACKGROUND_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const BACKGROUND_REFRESH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct BackgroundState {
    unsupported: bool,
    since: i64,
    tasks: Vec<NativeBackgroundTerminal>,
    output: HashMap<String, String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeBackgroundTerminal {
    pub item_id: String,
    pub process_id: String,
    pub command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalPage {
    data: Vec<NativeBackgroundTerminal>,
    next_cursor: Option<String>,
}

impl CodexClient {
    pub(super) fn has_background_tasks(&self) -> bool {
        !self.background.lock().unwrap().tasks.is_empty()
    }

    pub(super) fn cached_background_tasks(&self) -> Option<BackgroundTasks> {
        let background = self.background.lock().unwrap();
        (!background.tasks.is_empty()).then(|| BackgroundTasks {
            session_id: self.session_id.clone(),
            tasks: background
                .tasks
                .iter()
                .map(|task| (task.process_id.clone(), task.command.clone()))
                .collect(),
            since: background.since,
        })
    }

    pub fn background_terminals_unsupported(&self) -> bool {
        self.background.lock().unwrap().unsupported
    }

    pub fn record_background_output(&self, item_id: &str, delta: &str) {
        let mut background = self.background.lock().unwrap();
        if !background.output.contains_key(item_id) && background.output.len() >= 32 {
            if let Some(oldest) = background.output.keys().next().cloned() {
                background.output.remove(&oldest);
            }
        }
        let output = background.output.entry(item_id.to_owned()).or_default();
        output.push_str(delta);
        let start = output.ceil_char_boundary(output.len().saturating_sub(8192));
        if start > 0 {
            output.drain(..start);
        }
    }

    pub async fn list_background_terminals(
        &self,
        thread_id: &str,
    ) -> Result<Vec<NativeBackgroundTerminal>> {
        if self.resumed_thread().as_deref() != Some(thread_id) {
            return Err(anyhow!(
                "Codex background terminal belongs to another thread"
            ));
        }
        if self.background.lock().unwrap().unsupported {
            return Err(anyhow!(
                "This Codex app-server does not support native background terminals."
            ));
        }
        let mut cursor: Option<String> = None;
        let mut seen_cursors = HashSet::new();
        let mut tasks = HashMap::new();
        loop {
            let mut params = json!({ "threadId": thread_id, "limit": 100 });
            if let Some(cursor) = cursor.as_deref() {
                params["cursor"] = Value::String(cursor.to_owned());
            }
            let response = match self
                .try_request_with_timeout(
                    "thread/backgroundTerminals/list",
                    params,
                    BACKGROUND_REQUEST_TIMEOUT,
                )
                .await?
            {
                Ok(response) => response,
                Err(error) if error.code == -32601 => {
                    self.background.lock().unwrap().unsupported = true;
                    return Err(anyhow!(
                        "This Codex app-server does not support native background terminals."
                    ));
                }
                Err(error) => {
                    return Err(anyhow!(
                        "Could not list Codex background terminals: {error}"
                    ))
                }
            };
            let page: TerminalPage = serde_json::from_value(response)
                .map_err(|error| anyhow!("Invalid Codex background terminal list: {error}"))?;
            for terminal in page.data {
                tasks.insert(terminal.process_id.clone(), terminal);
            }
            cursor = page.next_cursor;
            let Some(next) = cursor.as_ref() else { break };
            if !seen_cursors.insert(next.clone()) {
                return Err(anyhow!("Codex repeated a background terminal list cursor."));
            }
        }
        let mut tasks: Vec<_> = tasks.into_values().collect();
        tasks.sort_by(|left, right| left.process_id.cmp(&right.process_id));
        Ok(tasks)
    }

    pub fn sync_background_terminals(self: &Arc<Self>) {
        if self.background_terminals_unsupported() {
            return;
        }
        let client = self.clone();
        tokio::spawn(async move {
            if let Err(error) = client.refresh_background_terminals().await {
                if !client.background_terminals_unsupported() {
                    eprintln!("orx up: could not sync Codex background terminals: {error:#}");
                }
            }
        });
    }

    pub async fn refresh_background_terminals(self: &Arc<Self>) -> Result<()> {
        let _refresh = self.background_refresh.lock().await;
        let Some(thread_id) = self.resumed_thread() else {
            return Ok(());
        };
        let tasks = self.list_background_terminals(&thread_id).await?;
        let changed = {
            let mut background = self.background.lock().unwrap();
            let changed = background.tasks != tasks;
            if changed {
                background.since = if background.tasks.is_empty() && !tasks.is_empty() {
                    system::now_ms()
                } else if tasks.is_empty() {
                    0
                } else {
                    background.since
                };
                background.tasks = tasks;
            }
            changed
        };
        if changed {
            self.events.notify(SessionNote::BackgroundChanged);
        }
        if self.has_background_tasks() {
            self.start_background_poller();
        }
        Ok(())
    }

    fn start_background_poller(self: &Arc<Self>) {
        if self
            .background_polling
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let client = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(BACKGROUND_REFRESH_INTERVAL).await;
                let Some(current) = client.upgrade() else {
                    return;
                };
                if current.terminated.load(Ordering::Acquire) {
                    break;
                }
                if let Err(error) = current.refresh_background_terminals().await {
                    if current.background_terminals_unsupported() {
                        break;
                    }
                    eprintln!("orx up: could not refresh Codex background terminals: {error:#}");
                }
                if !current.has_background_tasks() {
                    break;
                }
            }
            if let Some(current) = client.upgrade() {
                current.background_polling.store(false, Ordering::Release);
                let restart = !current.terminated.load(Ordering::Acquire)
                    && !current.background_terminals_unsupported()
                    && current.has_background_tasks();
                if restart {
                    current.start_background_poller();
                }
            }
        });
    }

    pub async fn terminate_background_terminal(
        &self,
        thread_id: &str,
        process_id: &str,
    ) -> Result<bool> {
        let result = self
            .try_request_with_timeout(
                "thread/backgroundTerminals/terminate",
                json!({ "threadId": thread_id, "processId": process_id }),
                BACKGROUND_REQUEST_TIMEOUT,
            )
            .await?;
        let response = match result {
            Ok(response) => response,
            Err(error) if error.code == -32601 => {
                return Err(anyhow!(
                    "This Codex app-server does not support stopping native background terminals."
                ));
            }
            Err(error) => return Err(anyhow!("Could not stop Codex background terminal: {error}")),
        };
        response
            .get("terminated")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("Codex returned an invalid background terminal stop result."))
    }

    pub fn background_output(&self, item_id: &str) -> Option<String> {
        self.background.lock().unwrap().output.get(item_id).cloned()
    }
}
