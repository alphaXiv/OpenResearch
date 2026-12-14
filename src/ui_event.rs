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
        let sidebar = generator
            .subschema_for::<orx_chats::commands::chats::SidebarBatch>()
            .to_value();
        if let Some(Value::Array(all)) = events.get_mut("oneOf") {
            for event in all {
                if event.pointer("/properties/event/const") == Some(&Value::from("chat.sidebar")) {
                    event["properties"]["data"] = sidebar.clone();
                }
            }
        }
        if let (Some(Value::Array(all)), Some(Value::Array(more))) =
            (events.get_mut("oneOf"), page.get("oneOf"))
        {
            all.extend(more.iter().cloned());
        }
        events
    }
}
