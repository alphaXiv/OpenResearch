use super::*;

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CompactionSettingsPatch {
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<u64>", range(min = 1, max = 86400))]
    opencode: Option<Option<u64>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<u64>", range(min = 1, max = 86400))]
    codex: Option<Option<u64>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<u64>", range(min = 1, max = 86400))]
    claude_code: Option<Option<u64>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<u64>", range(min = 1, max = 86400))]
    antigravity: Option<Option<u64>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<u64>", range(min = 1, max = 86400))]
    fallback: Option<Option<u64>>,
}

impl CompactionSettingsPatch {
    fn to_settings(self) -> system::settings::CompactionSettings {
        let mut settings = system::settings::CompactionSettings::default();
        settings.opencode = self.opencode.flatten();
        settings.codex = self.codex.flatten();
        settings.claude_code = self.claude_code.flatten();
        settings.antigravity = self.antigravity.flatten();
        settings.fallback = self.fallback.flatten();
        settings
    }

    fn apply(self, settings: &mut system::settings::CompactionSettings) {
        if let Some(value) = self.opencode {
            settings.opencode = value;
        }
        if let Some(value) = self.codex {
            settings.codex = value;
        }
        if let Some(value) = self.claude_code {
            settings.claude_code = value;
        }
        if let Some(value) = self.antigravity {
            settings.antigravity = value;
        }
        if let Some(value) = self.fallback {
            settings.fallback = value;
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetCompactionSettingsReq {
    values: CompactionSettingsPatch,
}

pub(super) struct GetCompactionSettings;

impl command::Command for GetCompactionSettings {
    const NAME: &'static str = "settings.compaction.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/compaction";
    type Path = ();
    type Input = ();
    type Output = system::settings::CompactionSettingsView;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<system::settings::CompactionSettingsView, ApiError> {
        blocking_api(|| {
            let settings = system::settings::read()?;
            Ok(system::settings::CompactionSettingsView::new(&settings)?)
        })
        .await
    }
}

pub(super) struct SetCompactionSettings;

impl command::Command for SetCompactionSettings {
    const NAME: &'static str = "settings.compaction.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/compaction";
    type Path = ();
    type Input = SetCompactionSettingsReq;
    type Output = system::settings::CompactionSettingsView;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetCompactionSettingsReq,
    ) -> std::result::Result<system::settings::CompactionSettingsView, ApiError> {
        req.values
            .to_settings()
            .validate()
            .map_err(|error| bad_request(error.to_string()))?;
        let patch = req.values;
        blocking_api(move || {
            Ok(system::settings::update_with(|settings| {
                let mut compaction = settings.compaction.clone().unwrap_or_default();
                patch.apply(&mut compaction);
                compaction.validate()?;
                settings.set_compaction(compaction);
                system::settings::CompactionSettingsView::new(settings)
            })?)
        })
        .await
    }
}
