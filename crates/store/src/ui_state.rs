use super::rows::Lossy;
use super::{schema, Store};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use system::error::Result;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelection {
    pub profile: Option<String>,
    #[schemars(with = "system::settings::HarnessId")]
    pub harness: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub model: Option<String>,
    pub service_tier: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub permission_mode: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub reasoning_level: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunBannerLevel {
    Line,
    Strip,
}

impl RunBannerLevel {
    pub fn parse(level: &str) -> Option<Self> {
        match level {
            "line" => Some(Self::Line),
            "strip" => Some(Self::Strip),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Strip => "strip",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Queryable, Selectable, schemars::JsonSchema)]
#[diesel(table_name = schema::ui_state, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct StoredUiState {
    pub onboarding_completed: bool,
    pub tour_completed: bool,
    #[diesel(deserialize_as = Lossy<Option<StoredAgentSelection>>)]
    #[schemars(schema_with = "system::schema::nullable::<StoredAgentSelection>")]
    pub preferred_agent: Option<StoredAgentSelection>,
    #[diesel(column_name = workspace_state_json)]
    pub workspace: Option<serde_json::Value>,
    pub nested_delegation: bool,
    pub opencode_free_models: bool,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub opencode_review_model: Option<String>,
    #[diesel(deserialize_as = Lossy<Vec<String>>)]
    pub favorite_models: Vec<String>,
    #[diesel(deserialize_as = Lossy<Vec<String>>)]
    pub hidden_models: Vec<String>,
    #[diesel(deserialize_as = Lossy<Vec<String>>)]
    pub hidden_agents: Vec<String>,
    #[diesel(deserialize_as = Lossy<Vec<String>>)]
    pub model_section_order: Vec<String>,
    #[diesel(deserialize_as = Lossy<Vec<String>>)]
    pub collapsed_model_sections: Vec<String>,
    pub model_sightings: Option<serde_json::Value>,
    #[diesel(deserialize_as = String)]
    pub run_banner: RunBannerLevel,
    pub run_watching: bool,
    #[diesel(deserialize_as = Lossy<Vec<String>>)]
    pub seen_nudges: Vec<String>,
    pub created_at: Option<i64>,
    pub status_for_new_chats: bool,
    pub machine_icon: Option<serde_json::Value>,
    #[diesel(deserialize_as = Lossy<BTreeMap<String, String>>)]
    pub machine_names: BTreeMap<String, String>,
}

impl From<String> for RunBannerLevel {
    fn from(level: String) -> Self {
        Self::parse(&level).unwrap_or(Self::Strip)
    }
}

impl From<Lossy<Self>> for Option<StoredAgentSelection> {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

impl From<Lossy<Self>> for Vec<String> {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

impl From<Lossy<Self>> for BTreeMap<String, String> {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

impl Store {
    pub fn ui_state(&self) -> Result<StoredUiState> {
        Ok(schema::ui_state::table
            .find(1)
            .select(StoredUiState::as_select())
            .first(&mut *self.conn())?)
    }

    pub fn unhide_agent(&self, key: &str) -> Result<()> {
        let mut hidden = self.ui_state()?.hidden_agents;
        let before = hidden.len();
        hidden.retain(|hidden| hidden != key);
        if hidden.len() != before {
            diesel::update(schema::ui_state::table.find(1))
                .set(schema::ui_state::hidden_agents.eq(serde_json::to_value(hidden)?))
                .execute(&mut *self.conn())?;
        }
        Ok(())
    }
}
