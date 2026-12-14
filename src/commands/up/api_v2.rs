use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{ApiError, RawError};
use crate::error::Result;
use orx_runs::server;
pub(crate) use orx_runs::server::*;

type RawResult<T> = std::result::Result<T, RawError>;

pub(crate) fn routes(api: Arc<Api>) -> Router {
    Router::new()
        .route("/api/runs", post(create_run))
        .route("/api/run-events", get(server::events))
        .route(super::cmd::frozen::V2_HELLO, get(hello))
        .route(super::cmd::frozen::V2_OLDER, axum::routing::any(older_cli))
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
        .route(
            super::cmd::frozen::PENDING_WORK,
            get(server::dashboard_pending_work),
        )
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

#[derive(Deserialize)]
struct HelloQuery {
    nonce: String,
}
async fn hello(
    State(api): State<Arc<Api>>,
    Query(query): Query<HelloQuery>,
) -> RawResult<Json<Value>> {
    if query.nonce.len() > 256 || query.nonce.is_empty() {
        return Err(super::bad_request("Supply a discovery nonce").into());
    }
    let proof = crate::commands::remote_host::hello_proof(&api.token, &api.instance, &query.nonce);
    Ok(Json(
        json!({"instance":api.instance, "proto":2, "version":env!("CARGO_PKG_VERSION"), "proof":proof}),
    ))
}

async fn older_cli() -> RawError {
    ApiError(
        StatusCode::CONFLICT,
        format!(
            "This orx is older than OpenResearch {}, and they must match. Update this orx: run `orx update`, then try again.",
            env!("CARGO_PKG_VERSION")
        ),
    ).into()
}

pub(crate) async fn check_compute(
    action: &str,
    args: Value,
    prompt: Option<crate::engine::transport::Prompt>,
) -> Result<Value> {
    compute_check(installed()?.commands.as_ref(), action, args, prompt).await
}

pub(crate) async fn compute_check(
    commands: &dyn Commands,
    action: &str,
    args: Value,
    prompt: Option<crate::engine::transport::Prompt>,
) -> Result<Value> {
    commands.connect(action, &args, prompt).await?;
    super::compute_settings::check(
        args["backend"].as_str().unwrap_or_default(),
        args["host"].as_str().map(str::to_owned),
        args["container"].as_str().map(str::to_owned),
        args["noContainer"] == true,
        args["address"].as_str().map(str::to_owned),
        &serde_json::from_value::<Option<_>>(args["callerPythonOverrides"].clone())?
            .unwrap_or_default(),
    )
    .await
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
