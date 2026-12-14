use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

pub(crate) use orx_turns::event::UiEvent;

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "event", content = "data")]
pub(crate) enum PageEvent {
    #[serde(rename = "update.status")]
    UpdateStatus(crate::updates::UpdateStatus),
    #[serde(rename = "project.updated")]
    ProjectUpdated {
        project: crate::commands::up::cmd::projects::Project,
    },
    #[serde(rename = "files.updated", rename_all = "camelCase")]
    FilesUpdated { project_id: String },
    #[serde(rename = "experiment.updated")]
    ExperimentUpdated {
        experiment: crate::local::model::LocalExperiment,
    },
    #[serde(rename = "run.updated")]
    RunUpdated { run: Value },
    #[serde(rename = "run.log", rename_all = "camelCase")]
    RunLog {
        run_id: String,
        data_base64: String,
        offset: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        generation: Option<String>,
    },
    #[serde(rename = "run.monitor")]
    RunMonitor(Value),
    #[serde(rename = "host.updated")]
    HostUpdated(crate::commands::up::api_v2::EngineHost),
}

impl PageEvent {
    pub(crate) fn into_parts(self) -> (String, Value) {
        orx_turns::event::parts(&self)
    }
}

pub(crate) struct Events;

impl JsonSchema for Events {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "UiEvent".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut events = UiEvent::json_schema(generator);
        let page = PageEvent::json_schema(generator);
        if let (Some(Value::Array(all)), Some(Value::Array(more))) =
            (events.get_mut("oneOf"), page.get("oneOf"))
        {
            all.extend(more.iter().cloned());
        }
        events
    }
}
