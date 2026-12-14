use schemars::JsonSchema;
use serde_json::Value;

pub(crate) use orx_turns::event::UiEvent;

pub(crate) use orx_runs::feed::PageEvent;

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
