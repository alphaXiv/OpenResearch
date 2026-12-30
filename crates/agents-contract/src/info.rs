use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const HOSTED_PROVIDER_PREFIX: &str = "openresearch-";

pub fn hosted(id: &str) -> bool {
    id.split_once('/')
        .is_some_and(|(provider, _)| provider.starts_with(HOSTED_PROVIDER_PREFIX))
}

pub fn free(id: &str) -> bool {
    id.ends_with("-free") || id.ends_with(":free") || hosted(id)
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum HarnessAuthState {
    Ready,
    NeedsLogin,
    #[default]
    Unknown,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<crate::options::OptionChoice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_reasoning_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tiers: Option<Vec<crate::options::OptionChoice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_input: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing)]
    pub free: Option<bool>,
}

impl Serialize for ModelInfo {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            #[serde(flatten, with = "ModelInfo")]
            info: &'a ModelInfo,
            free: bool,
        }
        Wire {
            info: self,
            free: self.is_free(),
        }
        .serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for ModelInfo {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        ModelInfo::deserialize(deserializer)
    }
}

impl ModelInfo {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            context_window: None,
            reasoning_levels: None,
            display_name: None,
            description: None,
            default_reasoning_level: None,
            service_tiers: None,
            image_input: None,
            resolved_model: None,
            free: None,
        }
    }

    pub fn is_free(&self) -> bool {
        self.free.unwrap_or_else(|| free(&self.id))
    }

    pub fn with_free(mut self, free: bool) -> Self {
        self.free = Some(free);
        self
    }

    pub fn with_reasoning_default(mut self, ids: &[&str], default: &str) -> Self {
        self.reasoning_levels = Some(crate::options::reasoning_tiers(ids));
        self.default_reasoning_level = ids.contains(&default).then(|| default.to_string());
        self
    }

    pub fn with_label(mut self, display_name: Option<&str>, description: Option<&str>) -> Self {
        self.display_name = display_name.map(str::to_string);
        self.description = description.map(str::to_string);
        self
    }

    pub fn with_reasoning(mut self, ids: &[&str]) -> Self {
        self.reasoning_levels = Some(if ids.is_empty() {
            Vec::new()
        } else {
            crate::options::reasoning_choices(ids)
        });
        self
    }

    pub fn with_image_input(mut self, image_input: Option<bool>) -> Self {
        self.image_input = image_input;
        self
    }

    pub fn with_service_tiers(mut self, tiers: Vec<crate::options::OptionChoice>) -> Self {
        self.service_tiers = Some(tiers);
        self
    }
}

type StaticStr = &'static str;

fn deserialize_auth_method<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<StaticStr>, D::Error> {
    let raw = Option::<String>::deserialize(d)?;
    Ok(["oauth", "apiKey", "thirdParty", "local"]
        .into_iter()
        .find(|&m| raw.as_deref() == Some(m)))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: crate::Harness,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileIdentity>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub install_broken: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin_path: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub authenticated: bool,
    #[serde(default)]
    pub auth_state: HarnessAuthState,
    #[serde(
        default,
        deserialize_with = "deserialize_auth_method",
        skip_serializing_if = "Option::is_none"
    )]
    pub auth_method: Option<StaticStr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_provider: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub login_eligible: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auth_check_failed: bool,
    #[serde(skip)]
    pub auth_observation: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    #[serde(skip)]
    pub auth_unknown_cause: Option<&'static str>,
    #[serde(skip)]
    pub models_failed: bool,
    #[serde(skip)]
    pub disconnected_providers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default)]
    pub agent_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_note: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub setup_url: Option<StaticStr>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub auth_env_key: Option<StaticStr>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_connection_adapter: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adapter_missing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_config_repair: bool,
    #[serde(default)]
    pub supports_steering: bool,
    #[serde(default)]
    pub supports_compaction: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub catalog_pending: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub catalog_empty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip)]
    pub configured_model: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    #[serde(default)]
    pub options: crate::options::HarnessOptions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found_providers: Vec<FoundProvider>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal_logins: Vec<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundProvider {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    #[serde(default)]
    pub removable: bool,
}

impl HarnessInfo {
    pub fn new(id: crate::Harness, name: impl Into<String>) -> Self {
        Self {
            id,
            profile: Default::default(),
            name: name.into(),
            installed: Default::default(),
            install_broken: Default::default(),
            bin_path: Default::default(),
            managed: Default::default(),
            version: Default::default(),
            authenticated: Default::default(),
            auth_state: Default::default(),
            auth_method: Default::default(),
            auth_provider: Default::default(),
            login_eligible: Default::default(),
            auth_check_failed: Default::default(),
            auth_observation: Default::default(),
            auth_unknown_cause: Default::default(),
            models_failed: Default::default(),
            disconnected_providers: Default::default(),
            account: Default::default(),
            account_name: Default::default(),
            org: Default::default(),
            plan: Default::default(),
            agent_ready: Default::default(),
            agent_note: Default::default(),
            setup_url: Default::default(),
            auth_env_key: Default::default(),
            needs_connection_adapter: Default::default(),
            adapter_missing: Default::default(),
            logo: Default::default(),
            needs_config_repair: Default::default(),
            supports_steering: Default::default(),
            supports_compaction: Default::default(),
            catalog_pending: Default::default(),
            catalog_empty: Default::default(),
            default_model: Default::default(),
            configured_model: Default::default(),
            models: Default::default(),
            options: Default::default(),
            found_providers: Default::default(),
            terminal_logins: Default::default(),
        }
    }

    pub fn with_models(mut self, models: Vec<ModelInfo>) -> Self {
        self.models = models;
        self
    }

    pub fn ready(&self) -> bool {
        self.installed && !self.install_broken && self.authenticated
    }

    pub fn broken_note(&self, fix: &str) -> String {
        format!(
            "{} is installed but failed to run. {fix}, then re-check this agent.",
            self.name
        )
    }

    pub fn profile_base(&self, identity: ProfileIdentity) -> HarnessInfo {
        let mut info = HarnessInfo::new(self.id.clone(), &self.name);
        info.profile = Some(identity);
        info.installed = self.installed;
        info.install_broken = self.install_broken;
        info.bin_path = self.bin_path.clone();
        info.managed = self.managed;
        info.version = self.version.clone();
        info.login_eligible = true;
        info.supports_compaction = self.supports_compaction;
        info.options = self.options.clone();
        info
    }

    pub fn await_catalog(&mut self, pending: bool) {
        self.catalog_pending = pending;
        self.auth_state = if pending {
            HarnessAuthState::Unknown
        } else {
            HarnessAuthState::NeedsLogin
        };
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileIdentity {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
}
