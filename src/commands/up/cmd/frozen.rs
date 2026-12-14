use std::future::Future;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::handler::Handler;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, on, MethodFilter};
use axum::{Json, Router};
use schemars::generate::SchemaGenerator;
use schemars::JsonSchema;
use serde_json::{json, Value};

use crate::commands::up::api_v2::{self, Api};
use crate::commands::up::{self, AppState};
use crate::commands::up_remote::{self, RemoteSession};

macro_rules! frozen {
    (@limit) => { None };
    (@limit $limit:expr) => { Some($limit) };
    ($($name:ident: $method:ident $path:literal on $state:ty => $handler:path $(, limit $limit:expr)?;)*) => {
        $(
            pub(in crate::commands) fn $name(router: Router<$state>) -> Router<$state> {
                add(router, Method::$method, $path, frozen!(@limit $($limit)?), $handler)
            }
        )*

        pub(super) fn describe(inputs: &mut SchemaGenerator, outputs: &mut SchemaGenerator) -> Vec<Value> {
            vec![$(route::<$state, _, _>(Method::$method, $path, $handler, inputs, outputs)),*]
        }
    };
}

frozen! {
    health: Get "/api/health" on AppState => up::health;
    hello: Get "/api/v2/hello" on Arc<Api> => api_v2::hello;
    older_cli: Any "/api/v2/{*rest}" on Arc<Api> => api_v2::older_cli;
    pending_work: Get "/api/pending-work" on Arc<Api> => orx_runs::server::dashboard_pending_work;
    internal_permissions: Post "/api/internal/permissions" on AppState => up::bridge_permission;
    internal_mcp: Post "/api/internal/mcp" on AppState => up::agent_tools::agent_tools;
    app_window: Get "/api/app-window" on AppState => up::app_window_state;
    app_window_quit: Post "/api/app-window/quit" on AppState => up::quit_app_window;
    local_runtime: Get "/_orx/runtime" on AppState => up::local_runtime;
    workspaces: Any "/_orx/workspaces/{id}/{*path}" on AppState => up::remote_workspace;
    keep_alphaxiv: Put "/_orx/alphaxiv" on () => up::keep_forwarded_alphaxiv, limit 16 * 1024;
    forget_alphaxiv: Delete "/_orx/alphaxiv" on () => up::forget_forwarded_alphaxiv, limit 16 * 1024;
    gateway_runtime: Get "/_orx/runtime" on Arc<RemoteSession> => up_remote::gateway_runtime;
    ssh_connect: Get "/_orx/ssh/connect" on Arc<RemoteSession> => up_remote::gateway_ssh_connect;
    ssh_repair: Get "/_orx/ssh/repair" on Arc<RemoteSession> => up_remote::gateway_ssh_repair;
    install: Post "/_orx/install" on Arc<RemoteSession> => up_remote::gateway_install;
    update: Post "/_orx/update" on Arc<RemoteSession> => up_remote::gateway_update;
    reconnect: Post "/_orx/reconnect" on Arc<RemoteSession> => up_remote::gateway_reconnect;
    start_host: Post "/_orx/start-host" on Arc<RemoteSession> => up_remote::gateway_start_new_host;
    disconnect: Post "/_orx/disconnect" on Arc<RemoteSession> => up_remote::gateway_disconnect;
    stop_host_preview: Get "/_orx/stop-host" on Arc<RemoteSession> => up_remote::gateway_stop_host_preview;
    stop_host: Post "/_orx/stop-host" on Arc<RemoteSession> => up_remote::gateway_stop_host;
}

#[derive(Clone, Copy)]
enum Method {
    Get,
    Post,
    Put,
    Delete,
    Any,
}

impl Method {
    fn filter(self) -> Option<MethodFilter> {
        match self {
            Self::Get => Some(MethodFilter::GET),
            Self::Post => Some(MethodFilter::POST),
            Self::Put => Some(MethodFilter::PUT),
            Self::Delete => Some(MethodFilter::DELETE),
            Self::Any => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Any => "ANY",
        }
    }
}

fn add<H, T, S>(
    router: Router<S>,
    method: Method,
    path: &'static str,
    limit: Option<usize>,
    handler: H,
) -> Router<S>
where
    H: Handler<T, S>,
    T: 'static,
    S: Clone + Send + Sync + 'static,
{
    let route = match method.filter() {
        Some(filter) => on(filter, handler),
        None => any(handler),
    };
    let route = match limit {
        Some(limit) => route.layer(DefaultBodyLimit::max(limit)),
        None => route,
    };
    router.route(path, route)
}

trait Server {
    const NAME: &'static str;
}

impl Server for AppState {
    const NAME: &'static str = "dashboard";
}

impl Server for Arc<Api> {
    const NAME: &'static str = "dashboard";
}

impl Server for () {
    const NAME: &'static str = "dashboard";
}

impl Server for Arc<RemoteSession> {
    const NAME: &'static str = "gateway";
}

fn route<S: Server, H: Shape<A>, A>(
    method: Method,
    path: &'static str,
    _: H,
    inputs: &mut SchemaGenerator,
    outputs: &mut SchemaGenerator,
) -> Value {
    json!({
        "server": S::NAME,
        "method": method.as_str(),
        "path": path,
        "input": H::input(inputs),
        "output": H::output(outputs),
    })
}

pub(super) fn covers(path: &str) -> bool {
    path == "/api/health"
        || path == "/api/pending-work"
        || path.starts_with("/api/v2/")
        || path.starts_with("/api/internal/")
        || path.starts_with("/api/app-window")
        || path.starts_with("/_orx/")
}

pub(super) const SNAPSHOT: &str = include_str!("frozen.json");

pub(crate) struct NoContent;

impl IntoResponse for NoContent {
    fn into_response(self) -> Response {
        StatusCode::NO_CONTENT.into_response()
    }
}

pub(crate) struct Accepted<T>(pub(crate) T);

impl<T: IntoResponse> IntoResponse for Accepted<T> {
    fn into_response(self) -> Response {
        (StatusCode::ACCEPTED, self.0).into_response()
    }
}

pub(crate) struct Conflict<T>(pub(crate) T);

impl<T: IntoResponse> IntoResponse for Conflict<T> {
    fn into_response(self) -> Response {
        (StatusCode::CONFLICT, self.0).into_response()
    }
}

trait Reply {
    fn reply(outputs: &mut SchemaGenerator) -> Value;
}

impl<T: JsonSchema> Reply for Json<T> {
    fn reply(outputs: &mut SchemaGenerator) -> Value {
        json!({ "status": StatusCode::OK.as_u16(), "body": outputs.subschema_for::<T>() })
    }
}

impl<T: Reply, E> Reply for Result<T, E> {
    fn reply(outputs: &mut SchemaGenerator) -> Value {
        T::reply(outputs)
    }
}

impl Reply for NoContent {
    fn reply(_: &mut SchemaGenerator) -> Value {
        json!({ "status": StatusCode::NO_CONTENT.as_u16() })
    }
}

impl<T: Reply> Reply for Accepted<T> {
    fn reply(outputs: &mut SchemaGenerator) -> Value {
        let mut reply = T::reply(outputs);
        reply["status"] = StatusCode::ACCEPTED.as_u16().into();
        reply
    }
}

impl<T: Reply> Reply for Conflict<T> {
    fn reply(outputs: &mut SchemaGenerator) -> Value {
        let mut reply = T::reply(outputs);
        reply["status"] = StatusCode::CONFLICT.as_u16().into();
        reply
    }
}

impl Reply for Response {
    fn reply(_: &mut SchemaGenerator) -> Value {
        json!({ "kind": "raw" })
    }
}

trait Part {
    fn part(inputs: &mut SchemaGenerator) -> Option<Value>;
}

impl<S> Part for State<S> {
    fn part(_: &mut SchemaGenerator) -> Option<Value> {
        None
    }
}

impl Part for HeaderMap {
    fn part(_: &mut SchemaGenerator) -> Option<Value> {
        None
    }
}

impl<T> Part for Path<T> {
    fn part(_: &mut SchemaGenerator) -> Option<Value> {
        None
    }
}

impl<T: JsonSchema> Part for Query<T> {
    fn part(inputs: &mut SchemaGenerator) -> Option<Value> {
        Some(json!({ "in": "query", "schema": inputs.subschema_for::<T>() }))
    }
}

impl<T: JsonSchema> Part for Json<T> {
    fn part(inputs: &mut SchemaGenerator) -> Option<Value> {
        Some(json!({ "in": "body", "schema": inputs.subschema_for::<T>() }))
    }
}

impl Part for Bytes {
    fn part(_: &mut SchemaGenerator) -> Option<Value> {
        Some(json!({ "in": "body", "kind": "bytes" }))
    }
}

impl Part for WebSocketUpgrade {
    fn part(_: &mut SchemaGenerator) -> Option<Value> {
        Some(json!({ "in": "websocket" }))
    }
}

impl Part for Request {
    fn part(_: &mut SchemaGenerator) -> Option<Value> {
        Some(json!({ "in": "proxy" }))
    }
}

trait Shape<A> {
    fn input(inputs: &mut SchemaGenerator) -> Vec<Value>;
    fn output(outputs: &mut SchemaGenerator) -> Value;
}

impl<F, Fut, R> Shape<()> for F
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = R>,
    R: Reply,
{
    fn input(_: &mut SchemaGenerator) -> Vec<Value> {
        Vec::new()
    }

    fn output(outputs: &mut SchemaGenerator) -> Value {
        R::reply(outputs)
    }
}

macro_rules! shape {
    ($($part:ident),+) => {
        impl<F, Fut, R, $($part),+> Shape<($($part,)+)> for F
        where
            F: FnOnce($($part),+) -> Fut,
            Fut: Future<Output = R>,
            R: Reply,
            $($part: Part,)+
        {
            fn input(inputs: &mut SchemaGenerator) -> Vec<Value> {
                [$($part::part(inputs)),+].into_iter().flatten().collect()
            }

            fn output(outputs: &mut SchemaGenerator) -> Value {
                R::reply(outputs)
            }
        }
    };
}

shape!(A);
shape!(A, B);
shape!(A, B, C);
shape!(A, B, C, D);
