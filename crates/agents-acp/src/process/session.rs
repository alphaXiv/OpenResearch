use std::collections::HashMap;
use std::sync::Mutex;

use agent_client_protocol::Responder;
use agents_contract::options::OptionChoice;
use serde_json::{json, Value};
use tokio::sync::mpsc;

pub(super) const REQUEST_META: &str = "orxRequest";

pub(super) const MAX_OUTPUT_TAIL_BYTES: usize = 8192;

pub enum Event {
    Checkpoint,
    Update(Value),
    TerminalOutput { id: String, output: String },
    Permission { id: String, request: Value },
}

pub(super) struct Permission {
    pub(super) responder: Responder,
    pub(super) options: Vec<String>,
    pub(super) auto_option: Option<String>,
}

#[derive(Default)]
pub(super) struct SessionIo {
    pub(super) native_id: Mutex<Option<String>>,
    pub(super) events: Mutex<Option<mpsc::UnboundedSender<Event>>>,
    pub(super) replay: Mutex<Option<Vec<Event>>>,
    pub(super) permissions: Mutex<HashMap<String, Permission>>,
    pub(super) one_shot: std::sync::atomic::AtomicBool,
}

impl SessionIo {
    pub(super) fn owns(&self, params: &Value) -> bool {
        self.native_id
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|id| params["sessionId"].as_str() == Some(id))
    }

    pub(super) fn emit(&self, event: Event) -> bool {
        let events = self.events.lock().unwrap();
        if let Some(sender) = events.as_ref() {
            return sender.send(event).is_ok();
        }
        if matches!(event, Event::Update(_) | Event::TerminalOutput { .. }) {
            if let Some(replay) = self.replay.lock().unwrap().as_mut() {
                replay.push(event);
            }
        }
        false
    }

    pub(super) fn cancel_permissions(&self) {
        for (_, pending) in self.permissions.lock().unwrap().drain() {
            let _ = pending
                .responder
                .respond(json!({"outcome": {"outcome": "cancelled"}}));
        }
    }
}

pub fn current_model(configuration: &Value) -> Option<&str> {
    configuration["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["category"] == "model"))
        .and_then(|o| o["currentValue"].as_str())
        .or_else(|| configuration["models"]["currentModelId"].as_str())
        .filter(|id| agents_shared::models::selection::concrete_model(id))
}

pub fn native_options(configuration: &Value) -> agents_contract::NativeOptions {
    agents_contract::NativeOptions {
        model: current_model(configuration).map(str::to_owned),
        reasoning_level: thought_level(configuration)
            .filter(|level| level.offers(level.current))
            .map(|level| level.current.to_string()),
        models: advertised_models(configuration),
    }
}

pub(crate) struct ThoughtLevel<'a> {
    pub id: &'a str,
    pub current: &'a str,
    option: &'a Value,
}

pub(crate) fn thought_level(configuration: &Value) -> Option<ThoughtLevel<'_>> {
    let level = configuration["configOptions"]
        .as_array()?
        .iter()
        .find(|option| option["category"] == "thought_level" && option["type"] == "select")?;
    Some(ThoughtLevel {
        id: level["id"].as_str()?,
        current: level["currentValue"].as_str()?,
        option: level,
    })
}

impl ThoughtLevel<'_> {
    pub fn offers(&self, value: &str) -> bool {
        super::client::select_has_value(self.option, value)
    }

    fn choices(&self) -> Vec<OptionChoice> {
        self.option["options"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|item| {
                item["options"]
                    .as_array()
                    .map_or(std::slice::from_ref(item), Vec::as_slice)
            })
            .filter_map(|item| {
                Some(OptionChoice {
                    id: item["value"].as_str()?.to_string(),
                    label: item["name"].as_str()?.to_string(),
                    description: item["description"].as_str().map(str::to_owned),
                })
            })
            .collect()
    }
}

pub fn advertised_models(configuration: &Value) -> Vec<agents_contract::ModelInfo> {
    fn choices(
        options: &Value,
        models: &mut Vec<agents_contract::ModelInfo>,
        current: Option<&str>,
    ) {
        for option in options.as_array().into_iter().flatten() {
            if option["options"].is_array() {
                choices(&option["options"], models, current);
            } else if let (Some(id), Some(name)) =
                (option["value"].as_str(), option["name"].as_str())
            {
                if !agents_shared::models::selection::concrete_model(id) {
                    continue;
                }
                let normalized = |name: &str| {
                    name.chars()
                        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
                        .flat_map(char::to_lowercase)
                        .collect::<String>()
                };
                if let Some(model) = models.iter_mut().find(|model| {
                    normalized(model.display_name.as_deref().unwrap_or(&model.id))
                        == normalized(name)
                }) {
                    if Some(id) == current {
                        model.id = id.to_string();
                    }
                    continue;
                }
                models.push(
                    agents_contract::ModelInfo::new(id)
                        .with_label(Some(name), option["description"].as_str()),
                );
            }
        }
    }
    if let Some(options) = configuration["configOptions"].as_array() {
        let mut models = Vec::new();
        for option in options
            .iter()
            .filter(|option| option["category"] == "model" && option["type"] == "select")
        {
            choices(
                &option["options"],
                &mut models,
                current_model(configuration),
            );
        }
        if let (Some(id), Some(level)) =
            (current_model(configuration), thought_level(configuration))
        {
            if let Some(model) = models.iter_mut().find(|model| model.id == id) {
                let choices = level.choices();
                if choices.iter().any(|choice| choice.id == level.current) {
                    model.default_reasoning_level = Some(level.current.to_string());
                    model.reasoning_levels = Some(choices);
                }
            }
        }
        return models;
    }
    configuration["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["modelId"].as_str()?;
            if !agents_shared::models::selection::concrete_model(id) {
                return None;
            }
            Some(
                agents_contract::ModelInfo::new(id)
                    .with_label(model["name"].as_str(), model["description"].as_str()),
            )
        })
        .collect()
}
