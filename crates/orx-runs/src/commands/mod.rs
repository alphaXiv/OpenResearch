use std::sync::Arc;

pub mod compute;
pub mod experiments;
pub mod runs;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::Result;
use crate::store::{RunStoreExt, Store, StoredRun};

#[derive(Clone)]
pub struct Cx {
    pub api: Arc<crate::server::Api>,
    pub trackio: Arc<orx_compute::trackio::LocalServer>,
    pub remote: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiRun {
    #[serde(flatten)]
    pub run: crate::plane::Run,
    pub project_id: String,
    #[schemars(with = "Option<serde_json::Map<String, Value>>")]
    pub backend: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub lost_reason: Option<String>,
    pub notice_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_collection: Option<LogCollection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_collection_error: Option<String>,
    #[schemars(with = "Option<crate::engine::monitor::RunMonitorSummary<'static>>")]
    pub monitor: Option<Value>,
    pub outcome: Option<RunOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LogCollection {
    Pending,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RunOutcome {
    pub by: crate::store::StopBy,
    pub at: i64,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<crate::engine::rules::RunRule>")]
    pub rule: Option<Value>,
}

impl ApiRun {
    pub fn new(store: &Store, run: &StoredRun) -> Result<Self> {
        let launch = store
            .engine_run_state(&run.id)?
            .filter(|_| crate::engine::is_engine_row(run))
            .and_then(|state| state.launch);
        let collection = store.log_collection(&run.id)?;
        Ok(Self {
            run: crate::plane::Run::new(store, run)?,
            project_id: run.project_id.clone(),
            backend: crate::store::public_backend(&run.backend_json, launch.as_ref()),
            command: Some(run.command.clone()).filter(|c| !c.is_empty()),
            lost_reason: run
                .result_markdown
                .as_ref()
                .filter(|_| run.status == "lost")
                .map(|reason| {
                    if reason == crate::engine::reconcile::ABANDONED {
                        "abandoned".into()
                    } else {
                        reason.clone()
                    }
                }),
            notice_error: store.run_notice_error(&run.id)?,
            chat_session_id: run.chat_session_id.clone(),
            log_collection: collection.as_ref().map(|(failed, _)| {
                if *failed {
                    LogCollection::Failed
                } else {
                    LogCollection::Pending
                }
            }),
            log_collection_error: collection.and_then(|(_, error)| error),
            monitor: run_monitor_summary(store, run),
            outcome: run_outcome(store, run),
        })
    }
}

pub fn run_outcome(store: &Store, run: &StoredRun) -> Option<RunOutcome> {
    if run.status != "cancelled" {
        return None;
    }
    let stop = match store.run_stop(&run.id) {
        Ok(stop) => stop?,
        Err(error) => {
            eprintln!("orx up: run {}: {error:#}", run.id);
            return None;
        }
    };
    Some(RunOutcome {
        by: stop.by,
        at: stop.at,
        reason: stop.reason,
        rule: stop
            .rule
            .map(|rule| match crate::engine::rules::parse_rule(&rule) {
                Ok(rule) => json!(rule.shown()),
                Err(_) => rule,
            }),
    })
}

pub fn run_monitor_summary(store: &Store, run: &StoredRun) -> Option<Value> {
    match crate::engine::monitor::current(store, run) {
        Ok(projection) => projection.map(|projection| projection.summary().clone()),
        Err(error) => {
            eprintln!("orx up: run {} monitor: {error:#}", run.id);
            None
        }
    }
}
