use serde_json::Value;

pub fn is_acp_auth_required(error: &system::error::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<agent_client_protocol::Error>()
            .is_some_and(|error| error.code == agent_client_protocol::ErrorCode::AuthRequired)
    })
}

pub(super) fn conclusive_launch_failure(error: &system::error::Error) -> bool {
    let Some(launch) = error.downcast_ref::<crate::acp::runtime::host::LaunchError>() else {
        return false;
    };
    launch.source_error().chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(crate::detect::is_broken_spawn_io)
    })
}

pub(super) fn current_model(configuration: &Value) -> Option<&str> {
    configuration["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["category"] == "model"))
        .and_then(|o| o["currentValue"].as_str())
        .or_else(|| configuration["models"]["currentModelId"].as_str())
        .filter(|id| crate::concrete_model(id))
}

pub fn advertised_models(configuration: &Value) -> Vec<crate::ModelInfo> {
    fn choices(options: &Value, models: &mut Vec<crate::ModelInfo>, current: Option<&str>) {
        for option in options.as_array().into_iter().flatten() {
            if option["options"].is_array() {
                choices(&option["options"], models, current);
            } else if let (Some(id), Some(name)) =
                (option["value"].as_str(), option["name"].as_str())
            {
                if !crate::concrete_model(id) {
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
                    crate::ModelInfo::new(id)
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
        return models;
    }
    configuration["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["modelId"].as_str()?;
            if !crate::concrete_model(id) {
                return None;
            }
            Some(
                crate::ModelInfo::new(id)
                    .with_label(model["name"].as_str(), model["description"].as_str()),
            )
        })
        .collect()
}
