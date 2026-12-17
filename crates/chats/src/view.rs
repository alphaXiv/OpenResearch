use system::schema::nullable;

pub enum Background {}

impl schemars::JsonSchema for Background {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ChatBackground".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "count": { "type": "integer" },
                "since": { "type": "integer" },
                "tasks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string" },
                            "chat": { "type": "boolean" },
                        },
                        "required": ["id", "name"],
                    },
                },
            },
            "required": ["count", "since"],
        })
    }
}

pub enum QueuedItem {}

impl schemars::JsonSchema for QueuedItem {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "QueuedMessage".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let orx = nullable::<agents::api::OrxSource>(generator);
        let harness = generator.subschema_for::<system::settings::HarnessId>();
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "text": { "type": "string" },
                "orx": orx,
                "images": { "type": "array", "items": { "type": "string" } },
                "annotations": { "type": "array", "items": { "type": "string" } },
                "target": {
                    "type": ["object", "null"],
                    "properties": {
                        "harness": harness,
                        "profile": { "type": ["string", "null"] },
                        "model": { "type": ["string", "null"] },
                    },
                    "required": ["harness", "profile", "model"],
                },
                "planMode": { "type": ["boolean", "null"] },
                "canSteer": { "type": "boolean" },
                "canEdit": { "type": "boolean" },
                "dispatchState": { "enum": ["queued", "retrying", "blocked", "steering"] },
                "nextRetryAt": { "type": ["integer", "null"] },
                "error": { "type": ["string", "null"] },
            },
            "required": ["id", "text", "dispatchState"],
        })
    }
}
