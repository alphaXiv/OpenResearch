use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{ApiError, RawError};
use crate::error::Result;
use orx_runs::server;
pub(crate) use orx_runs::server::*;

type RawResult<T> = std::result::Result<T, RawError>;

pub(crate) fn routes(api: Arc<Api>) -> Router {
    let router = super::cmd::frozen::hello(Router::new());
    let router = super::cmd::frozen::older_cli(router);
    super::cmd::frozen::pending_work(router)
        .route("/api/runs", post(create_run))
        .route("/api/run-events", get(server::events))
        .route("/api/runs/{id}/log/read", post(server::read_log_summary))
        .route("/api/runs/{id}/monitor", get(server::monitor))
        .route("/api/runs/{id}/view/chart", patch(server::edit_chart))
        .route("/api/runs/{id}/media", get(server::run_image))
        .route("/api/runs/{id}/flag", post(server::choose_flag))
        .route("/api/runs/{id}/revise", post(server::revise))
        .route("/api/runs/{id}/view/check", post(server::check_view))
        .route("/api/runs/{id}/view/show", get(server::show_view))
        .route(
            "/api/experiments/{id}/view",
            get(server::view).put(server::set_view),
        )
        .route("/api/experiments/{id}/wake", post(server::wake))
        .with_state(api)
}

async fn create_run(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Json(mut args): Json<crate::ExpRunArgs>,
) -> RawResult<Json<Value>> {
    let experiment = crate::local::resolve::resolve_experiment(&api.store(), &args.exp_id)?;
    args.chat_session_id = caller.chat_session_id;
    let (id, backend, warnings) = api
        .launch(&experiment, args)
        .await
        .map_err(super::refused)?;
    let run = api.run(&id).and_then(|run| api.view(&run)).map_err(|error| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Run {id} launched, but orx could not read it back: {error:#}. See it with `orx exp status {}`.",
                experiment.id
            ),
        )
    })?;
    Ok(Json(json!({
        "run": run,
        "backend": backend,
        "warnings": warnings,
        "demoRunLabel": crate::local::demo::run_label(&experiment),
    })))
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct HelloQuery {
    nonce: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Hello {
    instance: String,
    proto: u32,
    version: &'static str,
    proof: String,
}

pub(super) async fn hello(
    State(api): State<Arc<Api>>,
    Query(query): Query<HelloQuery>,
) -> RawResult<Json<Hello>> {
    if query.nonce.len() > 256 || query.nonce.is_empty() {
        return Err(super::bad_request("Supply a discovery nonce").into());
    }
    let proof = crate::commands::remote_host::hello_proof(&api.token, &api.instance, &query.nonce);
    Ok(Json(Hello {
        instance: api.instance.clone(),
        proto: 2,
        version: env!("CARGO_PKG_VERSION"),
        proof,
    }))
}

pub(super) async fn older_cli() -> super::cmd::frozen::Conflict<Json<super::cmd::Message>> {
    super::cmd::frozen::Conflict(Json(super::cmd::Message {
        error: format!(
            "This orx is older than OpenResearch {}, and they must match. Update this orx: run `orx update`, then try again.",
            env!("CARGO_PKG_VERSION")
        ),
    }))
}

#[derive(Default)]
pub(crate) struct Idle {
    since: Option<Duration>,
}
impl Idle {
    pub fn should_exit(&mut self, now: Duration, busy: bool) -> bool {
        if busy {
            self.since = None;
            return false;
        }
        now.saturating_sub(*self.since.get_or_insert(now)) >= Duration::from_secs(600)
    }

    pub async fn check(&mut self, api: &Api, now: Duration) -> Result<bool> {
        Ok(self.should_exit(
            now,
            api.busy().await? || super::ACTIVE.load(Ordering::SeqCst) != 0,
        ))
    }
}
