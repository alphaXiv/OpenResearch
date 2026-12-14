use std::any::TypeId;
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
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::Serialize;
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
    Patch,
    Put,
    Delete,
}

impl Method {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }

    fn filter(self) -> MethodFilter {
        match self {
            Self::Get => MethodFilter::GET,
            Self::Post => MethodFilter::POST,
            Self::Patch => MethodFilter::PATCH,
            Self::Put => MethodFilter::PUT,
            Self::Delete => MethodFilter::DELETE,
        }
    }

    pub(crate) fn reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Post => reqwest::Method::POST,
            Self::Patch => reqwest::Method::PATCH,
            Self::Put => reqwest::Method::PUT,
            Self::Delete => reqwest::Method::DELETE,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Agent {
    No,
    Tool {
        name: &'static str,
        roles: &'static [Role],
        aliases: &'static [&'static str],
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Role {
    Chat,
    Observer,
    Companion,
    Member,
}

pub(crate) const ENGINE_BODY_LIMIT: usize = 2 * 1024 * 1024;

pub(crate) trait Command: 'static {
    const NAME: &'static str;
    const METHOD: Method;
    const PATH: &'static str;
    const AGENT: Agent = Agent::No;
    const STATUS: StatusCode = StatusCode::OK;
    const SOURCE: Option<Source> = None;
    const BODY_LIMIT: Option<usize> = None;
    type Path: DeserializeOwned + Send;
    type Input: DeserializeOwned + JsonSchema + Send + 'static;
    type Output: Serialize + JsonSchema + Send;
    type Error: IntoErrorBody;
    fn handle(
        cx: Cx,
        path: Self::Path,
        input: Self::Input,
    ) -> impl Future<Output = std::result::Result<Self::Output, Self::Error>> + Send;
    fn tool(_harness: &str, _role: Role) -> Value {
        Value::Null
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    None,
    Query,
    Body,
}

pub(crate) fn source<C: Command>() -> Source {
    if let Some(source) = C::SOURCE {
        source
    } else if TypeId::of::<C::Input>() == TypeId::of::<()>() {
        Source::None
    } else if matches!(C::METHOD, Method::Get | Method::Delete) {
        Source::Query
    } else {
        Source::Body
    }
}

pub(crate) fn params(path: &str) -> Vec<&str> {
    path.split('/')
        .filter_map(|segment| segment.strip_prefix('{')?.strip_suffix('}'))
        .collect()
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

pub(crate) trait IntoErrorBody: Send {
    fn into_error_body(self) -> (StatusCode, ErrorBody);
}

pub(crate) fn respond(error: impl IntoErrorBody) -> Response {
    let (status, body) = error.into_error_body();
    (status, Json(body)).into_response()
}

impl IntoErrorBody for (StatusCode, ErrorBody) {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        self
    }
}

impl IntoErrorBody for ApiError {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        (self.0, ErrorBody::Message(Message { error: self.1 }))
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ErrorBody {
    FileChanged(FileChanged),
    Unlisted(Unlisted),
    Fields(FieldErrors),
    TooSoon(TooSoon),
    Unavailable(PageUnavailable),
    Message(Message),
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Message {
    pub(crate) error: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileChanged {
    pub(crate) error: String,
    pub(crate) code: &'static str,
    pub(crate) current_version: Option<String>,
    pub(crate) exists: bool,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Unlisted {
    pub(crate) error: String,
    pub(crate) code: &'static str,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct FieldErrors {
    pub(crate) error: String,
    pub(crate) fields: BTreeMap<&'static str, Vec<String>>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TooSoon {
    pub(crate) error: String,
    pub(crate) not_before: i64,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct PageUnavailable {
    pub(crate) error: &'static str,
    pub(crate) host: Option<String>,
    pub(crate) since: i64,
    pub(crate) contact: &'static str,
}

async fn dispatch<C: Command>(cx: Cx, request: Request) -> Response {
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
    fn visit<C: Command>(&mut self);
}

struct Routes(Router<AppState>);

impl Visit for Routes {
    fn visit<C: Command>(&mut self) {
        let router = std::mem::take(&mut self.0);
        let route = on(
            C::METHOD.filter(),
            |State(state): State<AppState>, request: Request| dispatch::<C>(Cx(state), request),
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
    fn visit<C: Command>(&mut self) {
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
    found: Option<fn(Cx, String, Value) -> ToolCall>,
}

impl Visit for FindTool<'_> {
    fn visit<C: Command>(&mut self) {
        let Agent::Tool { name, aliases, .. } = C::AGENT else {
            return;
        };
        if self.found.is_none() && (name == self.name || aliases.contains(&self.name)) {
            self.found = Some(|cx, caller, args| Box::pin(call_tool::<C>(cx, caller, args)));
        }
    }
}

async fn call_tool<C: Command>(
    cx: Cx,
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
    Some(call(Cx(state.clone()), caller.to_owned(), args).await)
}

struct Describe {
    outputs: SchemaGenerator,
    inputs: SchemaGenerator,
    commands: BTreeMap<&'static str, Value>,
    problems: Vec<String>,
}

impl Visit for Describe {
    fn visit<C: Command>(&mut self) {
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

pub(crate) fn schema() -> Result<Value> {
    let mut describe = Describe {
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
    };
    visit_all(&mut describe);
    if !describe.problems.is_empty() {
        return Err(anyhow!(
            "The command registry is inconsistent:\n{}",
            describe.problems.join("\n")
        ));
    }
    let errors = describe.outputs.subschema_for::<ErrorBody>();
    let events = describe.outputs.subschema_for::<crate::ui_event::UiEvent>();
    Ok(json!({
        "commands": describe.commands.into_values().collect::<Vec<_>>(),
        "errors": errors,
        "events": events,
        "outputs": sorted(describe.outputs.take_definitions(true)),
        "inputs": sorted(describe.inputs.take_definitions(true)),
    }))
}

pub(crate) mod frozen {
    pub(crate) const HEALTH: &str = "/api/health";
    pub(crate) const V2_HELLO: &str = "/api/v2/hello";
    pub(crate) const V2_OLDER: &str = "/api/v2/{*rest}";
    pub(crate) const PENDING_WORK: &str = "/api/pending-work";
    pub(crate) const INTERNAL_PERMISSIONS: &str = "/api/internal/permissions";
    pub(crate) const INTERNAL_MCP: &str = "/api/internal/mcp";
    pub(crate) const APP_WINDOW: &str = "/api/app-window";
    pub(crate) const APP_WINDOW_QUIT: &str = "/api/app-window/quit";
    pub(crate) const RUNTIME: &str = "/_orx/runtime";
    pub(crate) const WORKSPACES: &str = "/_orx/workspaces/{id}/{*path}";
    pub(crate) const ALPHAXIV: &str = "/_orx/alphaxiv";
    pub(crate) const SSH_CONNECT: &str = "/_orx/ssh/connect";
    pub(crate) const SSH_REPAIR: &str = "/_orx/ssh/repair";
    pub(crate) const INSTALL: &str = "/_orx/install";
    pub(crate) const UPDATE: &str = "/_orx/update";
    pub(crate) const RECONNECT: &str = "/_orx/reconnect";
    pub(crate) const START_HOST: &str = "/_orx/start-host";
    pub(crate) const DISCONNECT: &str = "/_orx/disconnect";

    pub(super) const ROUTES: &[(&str, &str)] = &[
        ("GET", HEALTH),
        ("GET", V2_HELLO),
        ("ANY", V2_OLDER),
        ("GET", PENDING_WORK),
        ("POST", INTERNAL_PERMISSIONS),
        ("POST", INTERNAL_MCP),
        ("GET", APP_WINDOW),
        ("POST", APP_WINDOW_QUIT),
        ("GET", RUNTIME),
        ("ANY", WORKSPACES),
        ("PUT", ALPHAXIV),
        ("DELETE", ALPHAXIV),
        ("GET", SSH_CONNECT),
        ("GET", SSH_REPAIR),
        ("POST", INSTALL),
        ("POST", UPDATE),
        ("POST", RECONNECT),
        ("POST", START_HOST),
        ("POST", DISCONNECT),
    ];

    pub(super) fn covers(path: &str) -> bool {
        path == HEALTH
            || path == PENDING_WORK
            || path.starts_with("/api/v2/")
            || path.starts_with("/api/internal/")
            || path.starts_with(APP_WINDOW)
            || path.starts_with("/_orx/")
    }

    pub(super) const SNAPSHOT: &str = include_str!("cmd/frozen.json");
}

pub(crate) fn frozen_schema() -> Result<Value> {
    let schema = schema()?;
    let commands = schema["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|command| command["path"].as_str().is_some_and(frozen::covers))
        .cloned()
        .collect::<Vec<_>>();
    let refusal = SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<Message>();
    Ok(json!({
        "routes": frozen::ROUTES
            .iter()
            .map(|(method, path)| json!({ "method": method, "path": path }))
            .collect::<Vec<_>>(),
        "commands": commands,
        "refusal": { "status": StatusCode::CONFLICT.as_u16(), "body": refusal },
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
