use serde_json::Value;

use crate::registry::agent;
use agents_contract::AgentCaps;
pub use agents_contract::{free, hosted, HOSTED_PROVIDER_PREFIX};
use agents_shared::models::names;
pub use agents_shared::models::names::{canonical, ModelName};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub profile: Option<String>,
    pub name: String,
    pub harness: String,
    pub model: String,
    pub free: bool,
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub routes: Vec<Route>,
}

const AGGREGATORS: &[&str] = &["openrouter"];

fn caps(harness: &str) -> AgentCaps {
    agent(harness)
        .map(|agent| agent.spec().caps)
        .unwrap_or_default()
}

pub fn parse(
    harness: &str,
    id: &str,
    display_name: Option<&str>,
    resolved: Option<&str>,
) -> ModelName {
    names::parse(&caps(harness), id, display_name, resolved)
}

pub fn name_models(harness: &str, models: &mut Value) {
    names::name_models(&caps(harness), models);
}

fn rank(model: &str, route: &Route) -> u8 {
    let first_party = match route.harness.as_str() {
        "claude-code" => model.starts_with("claude-"),
        "codex" => model.starts_with("gpt-"),
        _ => false,
    };
    if first_party {
        return 0;
    }
    if route.harness != "opencode" {
        return 4;
    }
    match route.name.as_str() {
        "opencode-go" => 1,
        "opencode" => 2,
        name if AGGREGATORS.contains(&name) => 5,
        _ => 3,
    }
}

fn harness_route_name(harness: &Value, id: &str, taken: &[String]) -> String {
    if !id.starts_with("acp:") {
        return harness
            .pointer("/profile/id")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();
    }
    let name = harness.get("name").and_then(Value::as_str).unwrap_or(id);
    let slug = name
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() || taken.contains(&slug) {
        id.to_string()
    } else {
        slug
    }
}

pub fn turned_off(harness: &Value, hidden: &[String]) -> bool {
    let key = harness
        .pointer("/profile/id")
        .or_else(|| harness.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    hidden.iter().any(|hidden| hidden == key)
}

pub fn off_providers(harness: &Value, hidden: &[String]) -> Vec<String> {
    let mut off: Vec<String> = hidden
        .iter()
        .filter_map(|key| key.strip_prefix("opencode:"))
        .filter(|id| *id != "opencode")
        .map(str::to_string)
        .collect();
    if hidden.iter().any(|key| key == "opencode") {
        let found = harness["foundProviders"].as_array().into_iter().flatten();
        off.extend(found.filter_map(|found| found["id"].as_str().map(str::to_string)));
    }
    off.sort();
    off.dedup();
    off
}

pub fn filter_agents(
    catalog: &mut Value,
    hidden: &[String],
    requested: Option<&str>,
) -> Result<(), String> {
    let refusal = |route: &str| {
        format!("Agent `{route}` is turned off in Settings → Agents. Choose another route or ask the user to turn it on.")
    };
    let mut names = Vec::new();
    for harness in catalog["harnesses"].as_array_mut().into_iter().flatten() {
        let Some(id) = harness["id"].as_str().map(str::to_string) else {
            continue;
        };
        let name = harness_route_name(harness, &id, &names);
        if harness["agentReady"] == true {
            names.push(name.clone());
        }
        if id == "opencode" && harness["profile"].is_null() {
            let off = off_providers(harness, hidden);
            if let Some(route) = requested.filter(|route| off.iter().any(|id| id == route)) {
                return Err(refusal(route));
            }
            if let Some(entries) = harness["models"].as_array_mut() {
                entries.retain(|entry| {
                    let native = entry["id"].as_str().unwrap_or_default();
                    let provider = native.split('/').next().unwrap_or(native);
                    !off.iter().any(|id| id == provider)
                });
            }
            continue;
        }
        if !turned_off(harness, hidden) {
            continue;
        }
        let profile = !harness["profile"].is_null();
        if let Some(route) = requested.filter(|route| *route == name || (!profile && *route == id))
        {
            return Err(refusal(route));
        }
        if let Some(entries) = harness["models"].as_array_mut() {
            entries.clear();
        }
    }
    Ok(())
}

pub fn models(catalog: &Value, hidden: &[String]) -> Vec<Model> {
    let mut models: Vec<Model> = Vec::new();
    let mut harness_names: Vec<String> = Vec::new();
    let harnesses = catalog.get("harnesses").and_then(Value::as_array);
    for harness in harnesses.into_iter().flatten() {
        if harness.get("agentReady").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(harness_id) = harness.get("id").and_then(Value::as_str) else {
            continue;
        };
        let harness_name = harness_route_name(harness, harness_id, &harness_names);
        harness_names.push(harness_name.clone());
        let entries = harness.get("models").and_then(Value::as_array);
        for entry in entries.into_iter().flatten() {
            let Some(native) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !agents_shared::models::selection::concrete_model(native) {
                continue;
            }
            let display_name = entry.get("displayName").and_then(Value::as_str);
            let resolved = entry.get("resolvedModel").and_then(Value::as_str);
            if hidden.contains(&parse(harness_id, native, display_name, resolved).key) {
                continue;
            }
            let id = canonical(resolved.unwrap_or(native));
            let name = match harness_id {
                "opencode" => native.split('/').next().unwrap_or(native),
                _ => harness_name.as_str(),
            };
            let efforts = entry
                .get("reasoningLevels")
                .or_else(|| harness.pointer("/options/reasoningLevels"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|level| level.get("id").and_then(Value::as_str))
                .filter(|id| *id != agents_contract::options::REASONING_DEFAULT_ID)
                .map(str::to_string)
                .collect();
            let route = Route {
                profile: harness
                    .pointer("/profile/id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                name: name.to_string(),
                harness: harness_id.to_string(),
                model: native.to_string(),
                free: free(native),
                efforts,
            };
            let index = match models.iter().position(|model| model.id == id) {
                Some(index) => index,
                None => {
                    models.push(Model {
                        id,
                        routes: Vec::new(),
                    });
                    models.len() - 1
                }
            };
            let routes = &mut models[index].routes;
            match routes
                .iter_mut()
                .find(|existing| existing.name == route.name)
            {
                Some(existing) if existing.free && !route.free => *existing = route,
                Some(_) => {}
                None => routes.push(route),
            }
        }
    }
    for model in &mut models {
        let id = model.id.clone();
        model.routes.sort_by_key(|route| rank(&id, route));
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models
}

pub fn resolve(models: &[Model], id: &str, route: Option<&str>) -> Result<Route, String> {
    let wanted = canonical(id);
    let Some(model) = models.iter().find(|model| model.id == wanted) else {
        let query = id.trim().to_ascii_lowercase();
        let similar: Vec<&str> = models
            .iter()
            .map(|model| model.id.as_str())
            .filter(|candidate| candidate.contains(&query) || query.contains(*candidate))
            .collect();
        return Err(if similar.is_empty() {
            format!("No route can run `{id}`. Call `models` for the versioned models available.")
        } else {
            format!("Name a versioned model: {}.", similar.join(", "))
        });
    };
    match route {
        None => Ok(model.routes[0].clone()),
        Some(name) => model
            .routes
            .iter()
            .find(|candidate| candidate.name == name)
            .cloned()
            .ok_or_else(|| {
                let names: Vec<&str> = model.routes.iter().map(|r| r.name.as_str()).collect();
                format!("`{}` runs only on: {}.", model.id, names.join(", "))
            }),
    }
}

pub fn listing(models: &[Model]) -> String {
    models
        .iter()
        .map(|model| {
            let routes: Vec<String> = model
                .routes
                .iter()
                .map(|route| {
                    if route.free {
                        format!("{} (free)", route.name)
                    } else {
                        route.name.clone()
                    }
                })
                .collect();
            let efforts = &model.routes[0].efforts;
            if efforts.is_empty() {
                format!("{}  {}", model.id, routes.join(" · "))
            } else {
                format!(
                    "{}  {}  effort: {}",
                    model.id,
                    routes.join(" · "),
                    efforts.join(" ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub enum OwnWatcher {
    Fixed {
        label: &'static str,
    },
    Catalog {
        agent: &'static str,
        family: &'static str,
    },
}

pub fn own_watcher(harness: &str) -> Option<OwnWatcher> {
    match harness {
        "claude-code" => Some(OwnWatcher::Fixed {
            label: "Claude Haiku",
        }),
        "codex" => Some(OwnWatcher::Catalog {
            agent: "Codex",
            family: "GPT Luna",
        }),
        _ => None,
    }
}

fn cheap_name(model: &str) -> Option<&'static str> {
    let canonical = canonical(model);
    if canonical.starts_with("claude-") {
        Some("haiku")
    } else if canonical.starts_with("gpt-") {
        Some("luna")
    } else {
        None
    }
}

fn cheap_kind(model: &str) -> Option<&'static str> {
    let canonical = canonical(model);
    if canonical == "haiku" {
        return Some("haiku");
    }
    cheap_name(model).filter(|name| canonical.split('-').any(|part| part == *name))
}

pub fn watch_rank(harness: &str, model: &str) -> Option<u8> {
    // Claude Code's one-shot runs Haiku whatever model it is given.
    if harness == "claude-code" && cheap_kind(model) != Some("haiku") {
        return None;
    }
    Some(match model {
        model if cheap_kind(model).is_some() => 0,
        model if free(model) => 1,
        _ => 2,
    })
}

pub enum WatchPick {
    Own { harness: String, chat_profile: bool },
    ChatModel,
    Route(usize),
    ReadingRoutes,
    NeedsPick,
}

pub fn pick_watcher<R>(
    harness: &str,
    model: &str,
    routes: Option<&[R]>,
    route: impl Fn(&R) -> (&str, bool, &str),
) -> WatchPick {
    if own_watcher(harness).is_some() {
        return WatchPick::Own {
            harness: harness.into(),
            chat_profile: true,
        };
    }
    if let Some(agent) = std::env::var("ORX_WATCH_WITH")
        .ok()
        .filter(|id| !id.is_empty())
    {
        return WatchPick::Own {
            harness: agent,
            chat_profile: false,
        };
    }
    if harness == "opencode" && free(model) {
        return WatchPick::ChatModel;
    }
    let Some(cheap) = cheap_name(model) else {
        return WatchPick::NeedsPick;
    };
    let Some(routes) = routes else {
        return WatchPick::ReadingRoutes;
    };
    let provider = model.split_once('/').map(|(provider, _)| provider);
    let same_provider = |(route_harness, _, route_model): (&str, bool, &str)| {
        harness == "opencode"
            && route_harness == "opencode"
            && route_model.split_once('/').map(|(provider, _)| provider) == provider
    };
    let own_agent = if cheap == "haiku" {
        "claude-code"
    } else {
        "codex"
    };
    routes
        .iter()
        .enumerate()
        .filter(|(_, candidate)| cheap_kind(route(candidate).2) == Some(cheap))
        .filter(|(_, candidate)| {
            let candidate = route(candidate);
            same_provider(candidate) || candidate.0 == own_agent
        })
        .min_by_key(|(_, candidate)| {
            let candidate = route(candidate);
            let newest = std::cmp::Reverse(canonical(candidate.2));
            (!same_provider(candidate), candidate.1, newest)
        })
        .map_or(WatchPick::NeedsPick, |(index, _)| WatchPick::Route(index))
}
