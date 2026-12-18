use agents_contract::{Harness, SessionHost};
use serde_json::{json, Value};
use system::error::{anyhow, Result};

use crate::process::native::{harness, registered_definitions, Definition};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    pub launch: Definition,
    pub configuration: Value,
}

impl SessionState {
    pub const EXECUTABLE: &'static str = "$.launch.executable";

    pub fn parse(state: Value) -> Result<Self> {
        let mut state: Self = serde_json::from_value(state)?;
        if state.configuration.is_null() {
            state.configuration = json!([]);
        }
        Ok(state)
    }

    pub fn launched_as(&self, id: &Harness) -> bool {
        launches(&self.launch, id)
    }
}

pub fn start(id: &Harness, parent: Option<Value>) -> Result<Option<Value>> {
    if !id.is_acp() {
        return Ok(None);
    }
    let state = match parent
        .map(SessionState::parse)
        .transpose()?
        .filter(|state| state.launched_as(id))
    {
        Some(state) => state,
        None => {
            let launch =
                definition(id).ok_or_else(|| anyhow!("This ACP agent is no longer configured"))?;
            launch.validate()?;
            SessionState {
                launch,
                configuration: json!([]),
            }
        }
    };
    Ok(Some(serde_json::to_value(state)?))
}

fn launches(definition: &Definition, id: &Harness) -> bool {
    harness(definition).is_ok_and(|launched| launched == *id)
}

pub fn definition(id: &Harness) -> Option<Definition> {
    registered_definitions()
        .into_iter()
        .find(|definition| launches(definition, id))
}

pub(crate) fn configuration(events: &dyn SessionHost) -> Result<Option<Value>> {
    events
        .native_state()?
        .map(|state| Ok(SessionState::parse(state)?.configuration))
        .transpose()
}

pub(crate) fn configure(events: &dyn SessionHost, path: &str, value: &Value) -> Result<()> {
    if !events.set_native_state(&format!("$.configuration{path}"), value)? {
        return Err(anyhow!("ACP session no longer exists"));
    }
    Ok(())
}

pub(crate) fn apply_update(events: &dyn SessionHost, update: &Value) -> Result<()> {
    match update["sessionUpdate"].as_str() {
        Some("config_option_update") if update["configOptions"].is_array() => {
            configure(events, ".configOptions", &update["configOptions"])
        }
        Some("current_mode_update") if update["currentModeId"].is_string() => {
            configure(events, ".modes.currentModeId", &update["currentModeId"])
        }
        _ => Ok(()),
    }
}
