use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{any, get};
use axum::Router;
use schemars::{JsonSchema, SchemaGenerator};
use serde_json::{json, Map, Value};
use system::error::{anyhow, bail, Context, Result};
use tower::ServiceExt;

use super::caller::VERSION_HEADER;

pub(super) const API_PREFIX: &str = "/api/";
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const SNAPSHOT: &str = "crates/orx/src/commands/up/frozen.json";
const PREFIXES: [&str; 6] = [
    "/api/v2/",
    "/_orx/",
    "/api/health",
    "/api/internal/",
    "/api/app-window",
    "/api/pending-work",
];
const METHODS: [&str; 9] = [
    "get", "post", "put", "patch", "delete", "head", "options", "trace", "any",
];
const SERVER: &str = "server";
const GATEWAY: &str = "workspace gateway";

fn frozen(path: &str) -> bool {
    PREFIXES.iter().any(|prefix| path.starts_with(prefix))
}

pub(crate) async fn write() -> Result<()> {
    let snapshot = live().await?;
    let path = Path::new(ROOT).join(SNAPSHOT);
    std::fs::write(
        &path,
        format!("{}\n", serde_json::to_string_pretty(&snapshot)?),
    )
    .with_context(|| format!("Couldn't write {}", path.display()))?;
    println!(
        "Wrote {} frozen routes to {SNAPSHOT}.",
        snapshot["routes"].as_array().map_or(0, Vec::len)
    );
    Ok(())
}

pub(crate) async fn check() -> Result<()> {
    let path = Path::new(ROOT).join(SNAPSHOT);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("Couldn't read the frozen API snapshot {}", path.display()))?;
    let snapshot: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let current = live().await?;
    let problems = compare(&snapshot, &current);
    if problems.is_empty() {
        println!(
            "The {} frozen routes match {SNAPSHOT}.",
            snapshot["routes"].as_array().map_or(0, Vec::len)
        );
        return Ok(());
    }
    for problem in &problems {
        eprintln!("{problem}");
    }
    bail!(
        "{} change(s) break routes that older clients call. Restore them, or, if the break is deliberate and every shipped client copes with it, run `orx schema --write-frozen` and commit {SNAPSHOT}.",
        problems.len()
    )
}

async fn live() -> Result<Value> {
    let mut generator = SchemaGenerator::default();
    let mut routes = Vec::new();
    for command in super::command::describe(&mut generator) {
        let command = serde_json::to_value(command)?;
        let (Some(method), Some(path)) = (command["method"].as_str(), command["path"].as_str())
        else {
            continue;
        };
        if !frozen(path) {
            continue;
        }
        routes.push(json!({
            "method": method,
            "path": path,
            "router": SERVER,
            "command": command["name"],
            "params": command["params"],
            "input": command["input"],
            "output": command["output"],
            "error": command["error"],
        }));
    }
    let refusal = refusal().await?;
    routes.extend(raw(&mut generator, &refusal).await?);
    record_mounts(&mut routes)?;
    routes.sort_by_key(key);
    let definitions = generator.take_definitions(true);
    let mut used = BTreeMap::new();
    let mut pending: Vec<String> = Vec::new();
    references(&Value::Array(routes.clone()), &mut pending);
    while let Some(name) = pending.pop() {
        if used.contains_key(&name) {
            continue;
        }
        let definition = definitions
            .get(&name)
            .cloned()
            .ok_or_else(|| anyhow!("The schema refers to {name}, which has no definition"))?;
        references(&definition, &mut pending);
        used.insert(name, definition);
    }
    Ok(json!({
        "refusal": refusal,
        "routes": routes,
        "$defs": used,
    }))
}

async fn refusal() -> Result<Value> {
    let probe = Router::new()
        .route("/probe", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/v2/{*rest}", any(super::api_v2::older_cli))
        .layer(axum::middleware::from_fn(
            super::caller::refuse_other_versions,
        ));
    let middleware = respond(
        probe.clone(),
        Request::get("/probe")
            .header(VERSION_HEADER, "0.0.1")
            .body(Body::empty())?,
    )
    .await?;
    let older = respond(probe, Request::get("/api/v2/runs").body(Body::empty())?).await?;
    if middleware != older {
        bail!(
            "The version refusal differs between the {VERSION_HEADER} check ({middleware}) and /api/v2/* ({older}); both must send the same body"
        );
    }
    Ok(json!({
        "header": VERSION_HEADER,
        "status": middleware["status"],
        "body": middleware["body"],
    }))
}

async fn respond(router: Router, request: Request<Body>) -> Result<Value> {
    let response = router.oneshot(request).await?;
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024).await?;
    let body: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("The version refusal ({status}) is not JSON"))?;
    Ok(json!({ "status": status, "body": shape(&body) }))
}

fn shape(value: &Value) -> Value {
    match value {
        Value::Object(fields) => json!({
            "type": "object",
            "properties": fields.iter().map(|(name, field)| (name.clone(), shape(field))).collect::<Map<_, _>>(),
            "required": fields.keys().collect::<Vec<_>>(),
        }),
        Value::Array(items) => match items.first() {
            Some(item) => json!({ "type": "array", "items": shape(item) }),
            None => json!({ "type": "array" }),
        },
        Value::String(_) => json!({ "type": "string" }),
        Value::Number(_) => json!({ "type": "number" }),
        Value::Bool(_) => json!({ "type": "boolean" }),
        Value::Null => json!({ "type": "null" }),
    }
}

fn subschema<T: JsonSchema>(generator: &mut SchemaGenerator) -> Value {
    generator.subschema_for::<T>().to_value()
}

fn object(fields: &[(&str, Value)], optional: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": fields.iter().map(|(name, field)| (name.to_string(), field.clone())).collect::<Map<_, _>>(),
        "required": fields.iter().map(|(name, _)| *name).filter(|name| !optional.contains(name)).collect::<Vec<_>>(),
    })
}

fn route(method: &str, path: &str, router: &str, request: Value, response: Value) -> Value {
    json!({
        "method": method,
        "path": path,
        "router": router,
        "request": request,
        "response": response,
    })
}

async fn raw(generator: &mut SchemaGenerator, refusal: &Value) -> Result<Vec<Value>> {
    let string = || json!({ "type": "string" });
    let integer = || json!({ "type": "integer" });
    let anything = || json!(true);
    let none = || json!({ "type": "null" });
    let session = subschema::<remote_app::gateway::RemoteSessionInfo>(generator);
    let install_paths = subschema::<remote_app::gateway::RemoteInstallPathsInfo>(generator);
    let restart_stops = subschema::<Option<remote_app::host::RestartReq>>(generator);
    let counts = [
        "activeTurnCount",
        "queuedMessageCount",
        "pendingPermissionCount",
        "activeRunCount",
        "attachmentCount",
    ];
    let preview = object(&counts.map(|name| (name, integer())), &[]);
    let with_counts = |mut fields: Vec<(&'static str, Value)>| {
        fields.extend(counts.map(|name| (name, integer())));
        object(&fields, &[])
    };
    let stop_preview = with_counts(vec![("instanceId", string())]);
    let gateway_error = object(&[("error", string())], &[]);
    let local_runtime = shape(&serde_json::json!(super::local_runtime().await.0));
    Ok(vec![
        route("GET", "/_orx/runtime", SERVER, none(), local_runtime),
        route(
            "ANY",
            "/_orx/workspaces/{id}/{*path}",
            SERVER,
            anything(),
            anything(),
        ),
        route(
            "PUT",
            "/_orx/alphaxiv",
            SERVER,
            object(
                &[
                    ("apiUrl", string()),
                    ("accessToken", string()),
                    ("expiresAtMs", integer()),
                ],
                &[],
            ),
            none(),
        ),
        route("DELETE", "/_orx/alphaxiv", SERVER, none(), none()),
        route(
            "POST",
            "/api/internal/permissions",
            SERVER,
            object(
                &[
                    ("sessionId", string()),
                    ("token", string()),
                    ("toolName", string()),
                    ("toolInput", anything()),
                    ("toolUseId", json!({ "type": ["string", "null"] })),
                ],
                &["toolInput", "toolUseId"],
            ),
            json!({
                "oneOf": [
                    object(
                        &[("behavior", json!({ "const": "allow" })), ("updatedInput", anything())],
                        &["updatedInput"],
                    ),
                    object(
                        &[("behavior", json!({ "const": "deny" })), ("message", string())],
                        &[],
                    ),
                ]
            }),
        ),
        route(
            "POST",
            "/api/internal/mcp",
            SERVER,
            object(
                &[
                    ("sessionId", string()),
                    ("token", string()),
                    ("method", json!({ "enum": ["tools/list", "tools/call"] })),
                    (
                        "params",
                        object(
                            &[("name", string()), ("arguments", anything())],
                            &["name", "arguments"],
                        ),
                    ),
                ],
                &["params"],
            ),
            json!({
                "anyOf": [
                    object(&[("tools", json!({ "type": "array" }))], &[]),
                    object(
                        &[
                            (
                                "content",
                                json!({
                                    "type": "array",
                                    "items": object(&[("type", json!({ "const": "text" })), ("text", string())], &[]),
                                }),
                            ),
                            ("isError", json!({ "type": "boolean" })),
                        ],
                        &[],
                    ),
                ]
            }),
        ),
        route(
            "GET",
            "/api/v2/hello",
            SERVER,
            object(&[("nonce", string())], &[]),
            object(
                &[
                    ("instance", string()),
                    ("proto", integer()),
                    ("version", string()),
                    ("proof", string()),
                ],
                &[],
            ),
        ),
        route(
            "ANY",
            "/api/v2/{*rest}",
            SERVER,
            anything(),
            refusal["body"].clone(),
        ),
        route(
            "GET",
            "/_orx/runtime",
            GATEWAY,
            none(),
            object(
                &[
                    ("kind", json!({ "const": "ssh" })),
                    ("version", string()),
                    ("buildChannel", string()),
                    ("session", session.clone()),
                ],
                &[],
            ),
        ),
        route(
            "POST",
            "/_orx/install",
            GATEWAY,
            install_paths,
            json!({ "anyOf": [session.clone(), gateway_error.clone()] }),
        ),
        route(
            "POST",
            "/_orx/update",
            GATEWAY,
            restart_stops,
            json!({ "anyOf": [session.clone(), gateway_error.clone()] }),
        ),
        route("POST", "/_orx/reconnect", GATEWAY, none(), session.clone()),
        route("POST", "/_orx/start-host", GATEWAY, none(), session.clone()),
        route(
            "POST",
            "/_orx/disconnect",
            GATEWAY,
            none(),
            json!({ "anyOf": [session, gateway_error.clone()] }),
        ),
        route(
            "GET",
            "/_orx/stop-host",
            GATEWAY,
            none(),
            json!({ "anyOf": [stop_preview.clone(), gateway_error.clone()] }),
        ),
        route(
            "POST",
            "/_orx/stop-host",
            GATEWAY,
            object(
                &[
                    ("expectedInstanceId", string()),
                    ("expectedPreview", preview),
                ],
                &[],
            ),
            json!({
                "anyOf": [
                    object(&[("accepted", json!({ "const": true }))], &[]),
                    with_counts(vec![("error", string()), ("instanceId", string())]),
                    gateway_error,
                ]
            }),
        ),
        route(
            "GET",
            "/_orx/ssh/connect",
            GATEWAY,
            object(&[("session", string())], &[]),
            json!({ "description": "WebSocket" }),
        ),
        route(
            "GET",
            "/_orx/ssh/repair",
            GATEWAY,
            none(),
            json!({ "description": "WebSocket" }),
        ),
    ])
}

fn key(route: &Value) -> (String, String, String) {
    let text = |name: &str| route[name].as_str().unwrap_or_default().to_owned();
    (text("path"), text("method"), text("router"))
}

fn references(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            if let Some(name) = fields
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|reference| reference.strip_prefix("#/$defs/"))
            {
                found.push(name.to_owned());
            }
            fields.values().for_each(|field| references(field, found));
        }
        Value::Array(items) => items.iter().for_each(|item| references(item, found)),
        _ => {}
    }
}

fn record_mounts(routes: &mut Vec<Value>) -> Result<()> {
    let mut listed: BTreeMap<(String, String), usize> = BTreeMap::new();
    for route in routes.iter().filter(|route| route.get("command").is_none()) {
        let (path, method, _) = key(route);
        *listed.entry((path, method)).or_default() += 1;
    }
    let mut mounted: BTreeMap<(String, String), (usize, Vec<String>)> = BTreeMap::new();
    for Mount {
        method,
        path,
        router,
        file,
    } in mounts()?
    {
        if !frozen(&path) {
            routes.push(json!({ "method": method, "path": path, "router": router }));
            continue;
        }
        let entry = mounted.entry((path, method)).or_default();
        entry.0 += 1;
        entry.1.push(file);
    }
    let mut problems = Vec::new();
    for ((path, method), (count, files)) in &mounted {
        let expected = listed
            .get(&(path.clone(), method.clone()))
            .copied()
            .unwrap_or(0);
        if *count > expected {
            problems.push(format!(
                "{method} {path} is mounted {count} time(s) ({}) but crates/orx/src/commands/up/frozen.rs records it {expected} time(s): record its request and response there",
                files.join(", ")
            ));
        }
    }
    for ((path, method), expected) in &listed {
        let count = mounted
            .get(&(path.clone(), method.clone()))
            .map_or(0, |(count, _)| *count);
        if count < *expected {
            problems.push(format!(
                "{method} {path} is recorded {expected} time(s) in crates/orx/src/commands/up/frozen.rs but no router mounts it {}",
                if count == 0 { "at all".to_owned() } else { format!("more than {count} time(s)") }
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        bail!("{}", problems.join("\n"))
    }
}

struct Mount {
    method: String,
    path: String,
    router: &'static str,
    file: String,
}

fn mounts() -> Result<Vec<Mount>> {
    let mut found = Vec::new();
    let this = Path::new(ROOT).join(file!());
    for file in rust_files(Path::new(ROOT))?
        .into_iter()
        .filter(|file| *file != this)
    {
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("Couldn't read {}", file.display()))?;
        let name = file
            .strip_prefix(ROOT)
            .unwrap_or(&file)
            .display()
            .to_string();
        let router = if file.ends_with("src/commands/up_remote.rs")
            || file.ends_with("crates/remote-app/src/gateway/routes.rs")
        {
            GATEWAY
        } else {
            SERVER
        };
        for (path, methods) in routes_in(&text).with_context(|| format!("In {name}"))? {
            found.extend(methods.into_iter().map(|method| Mount {
                method,
                path: path.clone(),
                router,
                file: name.clone(),
            }));
        }
    }
    Ok(found)
}

pub(super) fn dashboard_route_paths() -> Result<BTreeSet<String>> {
    Ok(mounts()?
        .into_iter()
        .filter(|mount| mount.router == SERVER && !frozen(&mount.path))
        .map(|mount| mount.path)
        .collect())
}

fn rust_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![root.join("crates")];
    while let Some(dir) = pending.pop() {
        let entries =
            std::fs::read_dir(&dir).with_context(|| format!("Couldn't list {}", dir.display()))?;
        for entry in entries {
            let path = entry
                .with_context(|| format!("Couldn't list {}", dir.display()))?
                .path();
            let hidden_or_built = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.') || name == "target");
            if hidden_or_built {
                continue;
            }
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

fn routes_in(text: &str) -> Result<Vec<(String, BTreeSet<String>)>> {
    let mut found = Vec::new();
    for (start, _) in text.match_indices(".route(") {
        let arguments = balanced(&text[start + ".route".len()..])
            .ok_or_else(|| anyhow!("a .route( call at byte {start} never closes"))?;
        let (first, second) = split_first(arguments);
        let Some(path) = literal(first.trim()) else {
            continue;
        };
        if !path.starts_with(API_PREFIX) && !frozen(&path) {
            continue;
        }
        let mut expression = second.trim().to_owned();
        if expression.chars().all(|c| c.is_alphanumeric() || c == '_') {
            let binding = format!("let {expression} =");
            let at = text
                .find(&binding)
                .ok_or_else(|| anyhow!("{path} is mounted with `{expression}`, whose definition isn't in the same file"))?;
            let rest = &text[at + binding.len()..];
            expression = rest[..statement_end(rest)].to_owned();
        }
        let methods = calls(&expression)
            .into_iter()
            .filter(|name| METHODS.contains(&name.as_str()))
            .map(|name| name.to_uppercase())
            .collect::<BTreeSet<_>>();
        if methods.is_empty() {
            bail!("can't tell which HTTP methods mount {path}: `{expression}`");
        }
        found.push((path, methods));
    }
    Ok(found)
}

fn balanced(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => skip_string(&mut chars),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[1..index]);
                }
            }
            _ => {}
        }
    }
    None
}

fn skip_string(chars: &mut std::str::CharIndices) {
    while let Some((_, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => return,
            _ => {}
        }
    }
}

fn split_first(arguments: &str) -> (&str, &str) {
    let mut depth = 0usize;
    let mut chars = arguments.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => skip_string(&mut chars),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return (&arguments[..index], &arguments[index + 1..]),
            _ => {}
        }
    }
    (arguments, "")
}

fn statement_end(text: &str) -> usize {
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => skip_string(&mut chars),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return index,
            _ => {}
        }
    }
    text.len()
}

fn literal(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains(['"', '\\'])).then(|| inner.to_owned())
}

fn calls(expression: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut word = String::new();
    let mut depth = 0usize;
    let mut chars = expression.char_indices();
    while let Some((_, c)) = chars.next() {
        if depth == 0 && (c.is_alphanumeric() || c == '_') {
            word.push(c);
            continue;
        }
        match c {
            '"' => skip_string(&mut chars),
            '(' => {
                if depth == 0 && !word.is_empty() {
                    names.push(word.clone());
                }
                depth += 1;
            }
            '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if !c.is_whitespace() {
            word.clear();
        }
    }
    names
}

fn compare(snapshot: &Value, current: &Value) -> Vec<String> {
    let empty = Map::new();
    let mut schemas = Schemas {
        old: snapshot["$defs"].as_object().unwrap_or(&empty),
        new: current["$defs"].as_object().unwrap_or(&empty),
        seen: HashSet::new(),
    };
    let mut problems = Vec::new();
    let refusal = (&snapshot["refusal"], &current["refusal"]);
    for field in ["header", "status"] {
        if refusal.0[field] != refusal.1[field] {
            problems.push(format!(
                "The version refusal's {field} changed from {} to {}",
                refusal.0[field], refusal.1[field]
            ));
        }
    }
    problems.extend(schemas.compare(
        &refusal.0["body"],
        &refusal.1["body"],
        "The version refusal body",
        Direction::Out,
    ));
    let (old, new) = (routes(snapshot), routes(current));
    for ((path, method, router), route) in &old {
        let label = format!("{method} {path} ({router})");
        let Some(next) = new.get(&(path.clone(), method.clone(), router.clone())) else {
            let others = new
                .keys()
                .filter(|(other, _, at)| other == path && at == router)
                .map(|(_, method, _)| method.as_str())
                .collect::<Vec<_>>();
            problems.push(if others.is_empty() {
                format!("{label} was removed")
            } else {
                format!("{label} changed method to {}", others.join(", "))
            });
            continue;
        };
        if route["command"] != next["command"] {
            problems.push(format!(
                "{label} is now served by {} instead of {}",
                next["command"], route["command"]
            ));
        }
        for part in ["params", "input", "output", "error", "request", "response"] {
            if let Some(schema) = route.get(part) {
                let direction = match part {
                    "params" | "input" | "request" => Direction::In,
                    _ => Direction::Out,
                };
                problems.extend(schemas.compare(
                    schema,
                    next.get(part).unwrap_or(&Value::Bool(true)),
                    &format!("{label} {part}"),
                    direction,
                ));
            }
        }
    }
    for (path, method, router) in new.keys().filter(|key| !old.contains_key(*key)) {
        problems.push(format!(
            "{method} {path} ({router}) is a frozen route missing from {SNAPSHOT}: run `orx schema --write-frozen` to guard it"
        ));
    }
    problems
}

fn routes(value: &Value) -> BTreeMap<(String, String, String), &Value> {
    value["routes"]
        .as_array()
        .map(|routes| routes.iter().map(|route| (key(route), route)).collect())
        .unwrap_or_default()
}

#[derive(Clone)]
struct Schemas<'a> {
    old: &'a Map<String, Value>,
    new: &'a Map<String, Value>,
    seen: HashSet<(Direction, String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Direction {
    In,
    Out,
}

fn types(schema: &Value) -> Option<Vec<&str>> {
    match schema.get("type")? {
        Value::String(name) => Some(vec![name.as_str()]),
        Value::Array(names) => Some(names.iter().filter_map(Value::as_str).collect()),
        _ => None,
    }
}

fn accepts(types: &[&str], name: &str) -> bool {
    types.contains(&name) || (name == "integer" && types.contains(&"number"))
}

fn reference(schema: &Value) -> Option<&str> {
    schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix("#/$defs/"))
}

fn resolve<'a>(mut schema: &'a Value, defs: &'a Map<String, Value>) -> &'a Value {
    let mut steps = 0;
    while let Some(next) = reference(schema).and_then(|name| defs.get(name)) {
        schema = next;
        steps += 1;
        if steps > 32 {
            break;
        }
    }
    schema
}

fn names(schema: &Value, field: &str) -> BTreeSet<String> {
    schema[field]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn variants(schema: &Value) -> Option<&Vec<Value>> {
    schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
}

fn values(schema: &Value) -> Option<Vec<Value>> {
    if let Some(value) = schema.get("const") {
        return Some(vec![value.clone()]);
    }
    schema.get("enum").and_then(Value::as_array).cloned()
}

impl Schemas<'_> {
    fn compare(&mut self, old: &Value, new: &Value, at: &str, direction: Direction) -> Vec<String> {
        if let (Some(before), Some(after)) = (reference(old), reference(new)) {
            if !self
                .seen
                .insert((direction, before.to_owned(), after.to_owned()))
            {
                return Vec::new();
            }
        }
        let old = resolve(old, self.old);
        let new = resolve(new, self.new);
        let mut problems = Vec::new();
        if let Some(fields) = old.get("properties").and_then(Value::as_object) {
            let next = new.get("properties").and_then(Value::as_object);
            let (was, now) = (names(old, "required"), names(new, "required"));
            for (name, field) in fields {
                let path = format!("{at}.{name}");
                match next.and_then(|next| next.get(name)) {
                    None => problems.push(format!("{path} was removed")),
                    Some(after) => {
                        if !was.contains(name) && now.contains(name) {
                            problems.push(format!("{path} became required"));
                        }
                        if direction == Direction::Out && was.contains(name) && !now.contains(name)
                        {
                            problems.push(format!("{path} became optional"));
                        }
                        problems.extend(self.compare(field, after, &path, direction));
                    }
                }
            }
        }
        if direction == Direction::In {
            let was = names(old, "required");
            let known = old.get("properties").and_then(Value::as_object);
            for name in names(new, "required") {
                if !was.contains(&name) && known.is_none_or(|known| !known.contains_key(&name)) {
                    problems.push(format!("{at}.{name} is new and required"));
                }
            }
        }
        if let (Some(before), Some(after)) = (types(old), types(new)) {
            let (from, to) = match direction {
                Direction::In => (&before, &after),
                Direction::Out => (&after, &before),
            };
            if !from.iter().all(|name| accepts(to, name)) {
                problems.push(format!(
                    "{at} changed type from {} to {}",
                    before.join("|"),
                    after.join("|")
                ));
            }
        }
        let (sent, accepted) = match direction {
            Direction::In => (values(old), values(new)),
            Direction::Out => (values(new), values(old)),
        };
        match (sent, accepted) {
            (Some(sent), Some(allowed)) => {
                for value in sent.iter().filter(|value| !allowed.contains(value)) {
                    problems.push(match direction {
                        Direction::In => format!("{at} no longer accepts {value}"),
                        Direction::Out => format!("{at} can now return {value}"),
                    });
                }
            }
            (None, Some(_)) => problems.push(match direction {
                Direction::In => format!("{at} now accepts only a fixed set of values"),
                Direction::Out => format!("{at} no longer limits the values it can return"),
            }),
            _ => {}
        }
        for (part, suffix) in [("items", "[]"), ("additionalProperties", "{}")] {
            if let (Some(before), Some(after)) = (old.get(part), new.get(part)) {
                if before.is_object() && after.is_object() {
                    problems.extend(self.compare(
                        before,
                        after,
                        &format!("{at}{suffix}"),
                        direction,
                    ));
                }
            }
        }
        if let (Some(before), Some(after)) = (
            old.get("allOf").and_then(Value::as_array),
            new.get("allOf").and_then(Value::as_array),
        ) {
            for (index, (before, after)) in before.iter().zip(after).enumerate() {
                problems.extend(self.compare(before, after, &format!("{at}&{index}"), direction));
            }
        }
        if let (Direction::Out, Some(after)) = (direction, variants(new)) {
            let previous = variants(old).map_or(std::slice::from_ref(old), Vec::as_slice);
            for (index, variant) in after.iter().enumerate() {
                if !previous.iter().any(|candidate| {
                    self.clone()
                        .compare(candidate, variant, at, direction)
                        .is_empty()
                }) {
                    problems.push(format!(
                        "{at} variant {} is incompatible with older clients",
                        index + 1
                    ));
                }
            }
        }
        if let Some(before) = variants(old) {
            let single = [new.clone()];
            let after = variants(new).map_or(&single[..], Vec::as_slice);
            for (index, variant) in before.iter().enumerate() {
                problems.extend(self.variant(variant, after, at, index, direction));
            }
        }
        problems
    }

    fn variant(
        &mut self,
        variant: &Value,
        after: &[Value],
        at: &str,
        index: usize,
        direction: Direction,
    ) -> Vec<String> {
        let resolved = resolve(variant, self.old);
        let tag = resolved
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|fields| {
                fields.iter().find_map(|(name, field)| {
                    let value = values(resolve(field, self.old))?;
                    (value.len() == 1).then(|| (name.clone(), value[0].clone()))
                })
            });
        if let Some((name, value)) = &tag {
            let label = format!("{at}{{{name}={value}}}");
            let matching = after.iter().find(|candidate| {
                let candidate = resolve(candidate, self.new);
                candidate["properties"]
                    .get(name)
                    .and_then(|field| values(resolve(field, self.new)))
                    .is_some_and(|values| values.contains(value))
            });
            return match matching {
                Some(candidate) => self.compare(variant, candidate, &label, direction),
                None => vec![format!("{label} was removed")],
            };
        }
        let label = format!("{at}|{index}");
        let mut best: Option<Vec<String>> = None;
        for candidate in after {
            let problems = self.clone().compare(variant, candidate, &label, direction);
            if problems.is_empty() {
                return problems;
            }
            if best.as_ref().is_none_or(|best| problems.len() < best.len()) {
                best = Some(problems);
            }
        }
        best.unwrap_or_else(|| vec![format!("{label} was removed")])
    }
}
