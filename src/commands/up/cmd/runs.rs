use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use super::{Command, Cx, Method, ENGINE_BODY_LIMIT};
use crate::commands::up::{api_v2, bad_request, ApiError};
use axum::http::StatusCode;
pub(crate) use orx_runs::commands::runs::*;

commands!(
    ProjectRuns,
    List,
    Get,
    Tensorboard,
    Instances,
    Logs,
    Diff,
    Log,
    Look,
    Abandon,
    Cleanup,
    Backends,
    Compute,
    Hosts,
    RetryHost,
    TrackioRuns,
    TrackioRunMetrics,
    TrackioMetrics,
    TrackioPreflight,
);

pub(crate) struct Compute;

impl Command for Compute {
    const NAME: &'static str = "compute.action";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/compute/{action}";
    const BODY_LIMIT: Option<usize> = Some(ENGINE_BODY_LIMIT);
    type Cx = Cx;
    type Path = String;
    type Input = Value;
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, action: String, mut args: Value) -> Result<Value, ApiError> {
        if !matches!(action.as_str(), "connect" | "test") {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "Unknown compute action".into(),
            ));
        }
        #[derive(Deserialize)]
        struct Endpoint {
            port: u16,
            token: String,
        }
        let api = api_v2::installed()?;
        let endpoint: Option<Endpoint> = args
            .as_object_mut()
            .and_then(|args| args.remove("prompt"))
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::error::Error::from)?;
        let prompt: Option<crate::engine::transport::Prompt> = if let Some(endpoint) = endpoint {
            if action != "connect"
                || endpoint.port == 0
                || endpoint.token.len() < 32
                || endpoint.token.len() > 256
            {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "Incorrect prompt callback".into(),
                ));
            }
            let client = crate::net::loopback_client()
                .build()
                .map_err(crate::error::Error::from)?;
            Some(Arc::new(move |question| {
                let client = client.clone();
                let token = endpoint.token.clone();
                let port = endpoint.port;
                Box::pin(async move {
                    Ok(client
                        .post(format!("http://127.0.0.1:{port}/prompt"))
                        .bearer_auth(token)
                        .json(&question)
                        .send()
                        .await?
                        .error_for_status()?
                        .json::<Option<String>>()
                        .await?)
                })
            }))
        } else {
            None
        };
        api_v2::compute_check(api.commands.as_ref(), &action, args, prompt)
            .await
            .map_err(bad_request)
    }
}

