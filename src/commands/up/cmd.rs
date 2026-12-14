use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{on, MethodFilter};
use axum::{Json, Router};
use schemars::generate::{SchemaGenerator, SchemaSettings};
use serde_json::{json, Value};

use super::{ApiError, AppState};
use crate::error::{anyhow, Result};
use crate::local::chat::ChatHost;

macro_rules! areas {
    ($($area:ident),* $(,)?) => {
        $(pub(crate) mod $area;)*

        fn visit_all(visit: &mut impl Visit) {
            $($area::visit(visit);)*
        }
    };
}

macro_rules! commands {
    ($($command:ident),* $(,)?) => {
        pub(super) fn visit(visit: &mut impl super::Visit) {
            $(visit.visit::<$command>();)*
        }
    };
}

pub(crate) mod frozen;

areas!(
    projects,
    settings,
    compute,
    app,
    remote,
    experiments,
    runs,
    files,
    git,
    chats,
    agents,
    tools
);

pub(crate) use orx_system::command::{
    params, source, Acknowledged, Agent, Command, ErrorBody, IntoErrorBody, Message, Method, Role,
    Source,
};

fn filter(method: Method) -> MethodFilter {
    match method {
        Method::Get => MethodFilter::GET,
        Method::Post => MethodFilter::POST,
        Method::Patch => MethodFilter::PATCH,
        Method::Put => MethodFilter::PUT,
        Method::Delete => MethodFilter::DELETE,
    }
}

#[derive(Clone)]
pub(crate) struct Cx(AppState);

impl Cx {
    pub(super) fn app(&self) -> &AppState {
        &self.0
    }

    pub(crate) fn chat(&self) -> &Arc<ChatHost> {
        &self.0.chat
    }
}

pub(crate) trait Provide<T> {
    fn provide(&self) -> T;
}

impl Provide<Cx> for AppState {
    fn provide(&self) -> Cx {
        Cx(self.clone())
    }
}

impl Provide<orx_projects::commands::Cx> for AppState {
    fn provide(&self) -> orx_projects::commands::Cx {
        orx_projects::commands::Cx {
            gates: self.gates(),
        }
    }
}

impl Provide<orx_turns::commands::Cx> for AppState {
    fn provide(&self) -> orx_turns::commands::Cx {
        orx_turns::commands::Cx {
            harnesses: self.catalog.clone(),
            gates: self.gates(),
            opencode_signins: self.opencode_signins.clone(),
        }
    }
}

impl Provide<orx_runs::commands::Cx> for AppState {
    fn provide(&self) -> orx_runs::commands::Cx {
        orx_runs::commands::Cx {
            api: self.api.clone(),
            trackio: self.trackio.clone(),
            remote: self.remote_instance_id.is_some(),
        }
    }
}

impl Provide<orx_chats::commands::Cx> for AppState {
    fn provide(&self) -> orx_chats::commands::Cx {
        orx_chats::commands::Cx {
            chat: self.chat.clone(),
            harnesses: self.catalog.clone(),
            gates: self.gates(),
            swarm_coordinator: self.swarm_coordinator.clone(),
            project_creation_lock: self.project_creation_lock.clone(),
        }
    }
}

pub(crate) use orx_runs::http::{respond, ApiErrorResponse};

async fn dispatch<C: Command>(cx: C::Cx, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    let path = if params(C::PATH).is_empty() {
        match serde_json::from_value(Value::Null) {
            Ok(path) => path,
            Err(error) => {
                return respond(ApiError::from(anyhow!(
                    "{} has no path parameters to read: {error}",
                    C::NAME
                )))
            }
        }
    } else {
        match Path::<C::Path>::from_request_parts(&mut parts, &()).await {
            Ok(Path(path)) => path,
            Err(rejection) => return rejection.into_response(),
        }
    };
    let input = match source::<C>() {
        Source::None => match serde_json::from_value(Value::Null) {
            Ok(input) => input,
            Err(error) => {
                return respond(ApiError::from(anyhow!(
                    "{} reads no input: {error}",
                    C::NAME
                )))
            }
        },
        Source::Query => match Query::<C::Input>::from_request_parts(&mut parts, &()).await {
            Ok(Query(input)) => input,
            Err(rejection) => return rejection.into_response(),
        },
        Source::Body => {
            match Json::<C::Input>::from_request(Request::from_parts(parts, body), &()).await {
                Ok(Json(input)) => input,
                Err(rejection) => return rejection.into_response(),
            }
        }
    };
    match C::handle(cx, path, input).await {
        Ok(_) if C::STATUS == StatusCode::NO_CONTENT => StatusCode::NO_CONTENT.into_response(),
        Ok(output) => (C::STATUS, Json(output)).into_response(),
        Err(error) => respond(error),
    }
}

pub(super) trait Visit {
    fn visit<C: Command>(&mut self)
    where
        AppState: Provide<C::Cx>;
}

struct Routes(Router<AppState>);

impl Visit for Routes {
    fn visit<C: Command>(&mut self)
    where
        AppState: Provide<C::Cx>,
    {
        let router = std::mem::take(&mut self.0);
        let route = on(
            filter(C::METHOD),
            |State(state): State<AppState>, request: Request| {
                dispatch::<C>(state.provide(), request)
            },
        );
        self.0 = match C::BODY_LIMIT {
            Some(limit) => router.route(C::PATH, route.layer(DefaultBodyLimit::max(limit))),
            None => router.route(C::PATH, route),
        };
    }
}

pub(super) fn routes(router: Router<AppState>) -> Router<AppState> {
    let mut routes = Routes(router);
    visit_all(&mut routes);
    routes.0
}

struct Tools<'a> {
    harness: &'a str,
    role: Role,
    list: Vec<Value>,
}

impl Visit for Tools<'_> {
    fn visit<C: Command>(&mut self)
    where
        AppState: Provide<C::Cx>,
    {
        let Agent::Tool { name, roles, .. } = C::AGENT else {
            return;
        };
        if !roles.contains(&self.role) {
            return;
        }
        let mut tool = serde_json::Map::new();
        tool.insert("name".into(), json!(name));
        if let Value::Object(description) = C::tool(self.harness, self.role) {
            tool.extend(description);
        }
        self.list.push(Value::Object(tool));
    }
}

pub(crate) fn tools(harness: &str, role: Role) -> Vec<Value> {
    let mut tools = Tools {
        harness,
        role,
        list: Vec::new(),
    };
    visit_all(&mut tools);
    tools.list
}

type ToolCall = Pin<Box<dyn Future<Output = std::result::Result<String, String>> + Send>>;

struct FindTool<'a> {
    name: &'a str,
    found: Option<fn(&AppState, String, Value) -> ToolCall>,
}

impl Visit for FindTool<'_> {
    fn visit<C: Command>(&mut self)
    where
        AppState: Provide<C::Cx>,
    {
        let Agent::Tool { name, aliases, .. } = C::AGENT else {
            return;
        };
        if self.found.is_none() && (name == self.name || aliases.contains(&self.name)) {
            self.found =
                Some(|state, caller, args| Box::pin(call_tool::<C>(state.provide(), caller, args)));
        }
    }
}

async fn call_tool<C: Command>(
    cx: C::Cx,
    caller: String,
    args: Value,
) -> std::result::Result<String, String> {
    let path = serde_json::from_value(Value::String(caller)).map_err(|error| error.to_string())?;
    let input = serde_json::from_value(args).map_err(|error| error.to_string())?;
    match C::handle(cx, path, input).await {
        Ok(output) => match serde_json::to_value(output) {
            Ok(Value::String(text)) => Ok(text),
            Ok(other) => Ok(other.to_string()),
            Err(error) => Err(error.to_string()),
        },
        Err(error) => {
            let (_, body) = error.into_error_body();
            Err(match serde_json::to_value(body) {
                Ok(Value::Object(mut body)) => match body.remove("error") {
                    Some(Value::String(message)) => message,
                    _ => Value::Object(body).to_string(),
                },
                Ok(other) => other.to_string(),
                Err(error) => error.to_string(),
            })
        }
    }
}

pub(super) async fn call(
    state: &AppState,
    caller: &str,
    name: &str,
    args: Value,
) -> Option<std::result::Result<String, String>> {
    let mut find = FindTool { name, found: None };
    visit_all(&mut find);
    let call = find.found?;
    Some(call(state, caller.to_owned(), args).await)
}

struct Describe {
    outputs: SchemaGenerator,
    inputs: SchemaGenerator,
    commands: BTreeMap<&'static str, Value>,
    problems: Vec<String>,
    keep: fn(&str) -> bool,
}

impl Visit for Describe {
    fn visit<C: Command>(&mut self)
    where
        AppState: Provide<C::Cx>,
    {
        if !(self.keep)(C::PATH) {
            return;
        }
        let params = params(C::PATH);
        if params.is_empty() && serde_json::from_value::<C::Path>(Value::Null).is_err() {
            self.problems.push(format!(
                "{} has no path parameters, so its Path type must be ()",
                C::NAME
            ));
        }
        let input = match source::<C>() {
            Source::None => json!({ "in": "none" }),
            Source::Query => {
                json!({ "in": "query", "schema": self.inputs.subschema_for::<C::Input>() })
            }
            Source::Body => {
                json!({ "in": "body", "schema": self.inputs.subschema_for::<C::Input>() })
            }
        };
        let command = json!({
            "name": C::NAME,
            "method": C::METHOD.as_str(),
            "path": C::PATH,
            "params": params,
            "agent": C::AGENT,
            "status": C::STATUS.as_u16(),
            "input": input,
            "output": self.outputs.subschema_for::<C::Output>(),
        });
        if self.commands.insert(C::NAME, command).is_some() {
            self.problems
                .push(format!("{} is registered twice", C::NAME));
        }
    }
}

fn sorted(definitions: serde_json::Map<String, Value>) -> BTreeMap<String, Value> {
    definitions.into_iter().collect()
}

impl Describe {
    fn new(keep: fn(&str) -> bool) -> Self {
        Self {
            outputs: SchemaSettings::draft2020_12()
                .for_serialize()
                .with(|settings| settings.definitions_path = "/outputs".into())
                .into_generator(),
            inputs: SchemaSettings::draft2020_12()
                .for_deserialize()
                .with(|settings| settings.definitions_path = "/inputs".into())
                .into_generator(),
            commands: BTreeMap::new(),
            problems: Vec::new(),
            keep,
        }
    }
}

pub(crate) fn schema() -> Result<Value> {
    let mut describe = Describe::new(|_| true);
    visit_all(&mut describe);
    if !describe.problems.is_empty() {
        return Err(anyhow!(
            "The command registry is inconsistent:\n{}",
            describe.problems.join("\n")
        ));
    }
    let errors = describe.outputs.subschema_for::<ErrorBody>();
    let events = describe.outputs.subschema_for::<crate::ui_event::Events>();
    Ok(json!({
        "commands": describe.commands.into_values().collect::<Vec<_>>(),
        "errors": errors,
        "events": events,
        "outputs": sorted(describe.outputs.take_definitions(true)),
        "inputs": sorted(describe.inputs.take_definitions(true)),
    }))
}

pub(crate) fn frozen_schema() -> Result<Value> {
    let mut describe = Describe::new(frozen::covers);
    visit_all(&mut describe);
    let routes = frozen::describe(&mut describe.inputs, &mut describe.outputs);
    for route in &routes {
        if !route["path"].as_str().is_some_and(frozen::covers) {
            describe
                .problems
                .push(format!("{} is not under a frozen prefix", route["path"]));
        }
    }
    if !describe.problems.is_empty() {
        return Err(anyhow!(
            "The frozen routes are inconsistent:\n{}",
            describe.problems.join("\n")
        ));
    }
    let refusal = describe.outputs.subschema_for::<Message>();
    Ok(json!({
        "routes": routes,
        "commands": describe.commands.into_values().collect::<Vec<_>>(),
        "refusal": { "status": StatusCode::CONFLICT.as_u16(), "body": refusal },
        "outputs": sorted(describe.outputs.take_definitions(true)),
        "inputs": sorted(describe.inputs.take_definitions(true)),
    }))
}

pub(crate) fn check_frozen() -> Result<()> {
    let current = frozen_schema()?;
    let committed: Value = serde_json::from_str(frozen::SNAPSHOT)
        .map_err(|error| anyhow!("src/commands/up/cmd/frozen.json is not JSON: {error}"))?;
    if current == committed {
        return Ok(());
    }
    Err(anyhow!(
        "A frozen route changed. Older clients call these routes, so they must stay as src/commands/up/cmd/frozen.json records them. If the change is deliberate, run `orx schema --frozen > src/commands/up/cmd/frozen.json` and say why in the pull request."
    ))
}
