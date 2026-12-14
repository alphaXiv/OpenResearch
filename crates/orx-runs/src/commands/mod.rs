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

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiRun {
    #[serde(flatten)]
    pub run: crate::plane::Run,
    pub project_id: String,
    pub backend: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub lost_reason: Option<String>,
    pub notice_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_collection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_collection_error: Option<String>,
    pub monitor: Option<Value>,
    pub outcome: Option<Value>,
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
            log_collection: collection
                .as_ref()
                .map(|(failed, _)| if *failed { "failed" } else { "pending" }.to_owned()),
            log_collection_error: collection.and_then(|(_, error)| error),
            monitor: run_monitor_summary(store, run),
            outcome: run_outcome(store, run),
        })
    }
}

pub fn run_outcome(store: &Store, run: &StoredRun) -> Option<Value> {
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
    let mut outcome = json!({"by": stop.by, "at": stop.at, "reason": stop.reason});
    if let Some(rule) = stop.rule {
        outcome["rule"] = match crate::engine::rules::parse_rule(&rule) {
            Ok(rule) => rule.shown(),
            Err(_) => rule,
        };
    }
    Some(outcome)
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
