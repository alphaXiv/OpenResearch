pub enum Icon {}

impl schemars::JsonSchema for Icon {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentIcon".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": { "color": generator.subschema_for::<IconColor>() },
            "anyOf": [
                {
                    "type": "object",
                    "properties": { "brand": { "const": true } },
                    "required": ["brand"],
                },
                {
                    "type": "object",
                    "properties": { "glyph": { "type": "string" } },
                    "required": ["glyph"],
                },
                {
                    "type": "object",
                    "properties": { "emoji": { "type": "string" } },
                    "required": ["emoji"],
                },
                {
                    "type": "object",
                    "properties": { "image": generator.subschema_for::<IconImage>() },
                    "required": ["image"],
                },
            ],
        })
    }
}

pub enum IconColor {}

impl schemars::JsonSchema for IconColor {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentIconColor".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "enum": ["gray", "red", "orange", "amber", "green", "teal", "blue", "indigo", "purple", "pink"],
        })
    }
}

pub enum IconImage {}

impl schemars::JsonSchema for IconImage {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "IconImage".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "type": { "enum": ["image/webp", "image/png"] },
                "data": { "type": "string" },
            },
            "required": ["type", "data"],
        })
    }
}
