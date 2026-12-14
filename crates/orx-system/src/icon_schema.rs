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

pub fn validate_icon(icon: &Value) -> crate::error::Result<()> {
    let object = icon
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Choose an icon"))?;
    let color = object.get("color");
    let known = color.is_none_or(|color| {
        color.as_str().is_some_and(|color| {
            [
                "gray", "red", "orange", "amber", "green", "teal", "blue", "indigo", "purple",
                "pink",
            ]
            .contains(&color)
        })
    });
    if !known || object.len() != 1 + usize::from(color.is_some()) {
        anyhow::bail!("Choose an icon and color");
    }
    let valid = if let Some(brand) = object.get("brand") {
        brand == true
    } else if let Some(glyph) = object.get("glyph") {
        glyph.as_str().is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 40
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
    } else if let Some(emoji) = object.get("emoji") {
        emoji
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 16)
    } else if let Some(image) = object.get("image") {
        image.as_object().is_some_and(|o| o.len() == 2)
            && matches!(image["type"].as_str(), Some("image/webp" | "image/png"))
            && image["data"].as_str().is_some_and(|data| {
                data.len() <= 4 * (65536_usize.div_ceil(3))
                    && base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data)
                        .is_ok_and(|bytes| !bytes.is_empty() && bytes.len() <= 65536)
            })
    } else {
        false
    };
    if !valid {
        anyhow::bail!("Choose an icon, emoji, or PNG or WebP image up to 64 KiB");
    }
    Ok(())
}
