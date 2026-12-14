use serde_json::{json, Value};

pub fn project_icon_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let root = generator
        .settings()
        .definitions_path
        .trim_end_matches('/')
        .to_owned();
    let color = json!({ "$ref": format!("#{root}/AgentIconColor") });
    let definitions = generator.definitions_mut();
    definitions.insert(
        "AgentIconColor".into(),
        json!({
            "type": "string",
            "enum": ["gray", "red", "orange", "amber", "green", "teal", "blue", "indigo", "purple", "pink"],
        }),
    );
    let mark = |key: &str, schema: Value| json!({ "type": "object", "properties": { key: schema }, "required": [key] });
    definitions.insert(
        "AgentIcon".into(),
        json!({
            "allOf": [
                { "type": "object", "properties": { "color": color } },
                { "anyOf": [
                    mark("brand", json!({ "const": true })),
                    mark("glyph", json!({ "type": "string" })),
                    mark("emoji", json!({ "type": "string" })),
                    mark("image", json!({
                        "type": "object",
                        "properties": {
                            "type": { "type": "string", "enum": ["image/webp", "image/png"] },
                            "data": { "type": "string" },
                        },
                        "required": ["type", "data"],
                    })),
                ] },
            ],
        }),
    );
    definitions.insert(
        "ProjectIcon".into(),
        json!({
            "anyOf": [
                { "$ref": format!("#{root}/AgentIcon") },
                {
                    "type": "object",
                    "properties": { "color": color, "file": { "type": "string" } },
                    "required": ["file"],
                },
            ],
        }),
    );
    schemars::Schema::new_ref(format!("#{root}/ProjectIcon"))
}

pub fn agent_icon_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let root = generator
        .settings()
        .definitions_path
        .trim_end_matches('/')
        .to_owned();
    project_icon_schema(generator);
    schemars::Schema::new_ref(format!("#{root}/AgentIcon"))
}

pub fn nullable_agent_icon_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let icon = agent_icon_schema(generator);
    schemars::json_schema!({ "anyOf": [icon, { "type": "null" }] })
}

pub fn nullable_project_icon_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let icon = project_icon_schema(generator);
    schemars::json_schema!({ "anyOf": [icon, { "type": "null" }] })
}
