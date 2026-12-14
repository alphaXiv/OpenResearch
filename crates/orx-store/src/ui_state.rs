use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use super::rows::Lossy;
use super::{schema, Store};
use crate::error::Result;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelection {
    pub profile: Option<String>,
    #[schemars(with = "orx_system::ids::HarnessId")]
    pub harness: String,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub reasoning_level: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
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

#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, Queryable, Selectable, schemars::JsonSchema,
)]
#[diesel(table_name = schema::ui_state, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UiState")]
pub struct StoredUiState<W = serde_json::Value>
where
    Option<W>: From<Lossy<serde_json::Value>>,
{
    pub onboarding_completed: bool,
    pub tour_completed: bool,
    #[diesel(deserialize_as = Lossy<Option<StoredAgentSelection>>)]
    pub preferred_agent: Option<StoredAgentSelection>,
    #[diesel(column_name = workspace_state_json, deserialize_as = Lossy<serde_json::Value>)]
    pub workspace: Option<W>,
    pub nested_delegation: bool,
    pub opencode_free_models: bool,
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
    #[schemars(schema_with = "orx_system::icon_schema::nullable_agent_icon_schema")]
    pub machine_icon: Option<serde_json::Value>,
    #[diesel(deserialize_as = Lossy<BTreeMap<String, String>>)]
    pub machine_names: BTreeMap<String, String>,
}

#[derive(AsChangeset, Default, PartialEq)]
#[diesel(table_name = schema::ui_state)]
pub struct UiStateChanges {
    pub onboarding_completed: Option<bool>,
    pub tour_completed: Option<bool>,
    pub preferred_agent: Option<serde_json::Value>,
    #[diesel(column_name = workspace_state_json)]
    pub workspace: Option<serde_json::Value>,
    pub nested_delegation: Option<bool>,
    pub opencode_free_models: Option<bool>,
    pub opencode_review_model: Option<Option<String>>,
    pub favorite_models: Option<serde_json::Value>,
    pub hidden_models: Option<serde_json::Value>,
    pub hidden_agents: Option<serde_json::Value>,
    pub model_section_order: Option<serde_json::Value>,
    pub collapsed_model_sections: Option<serde_json::Value>,
    pub model_sightings: Option<serde_json::Value>,
    pub run_banner: Option<&'static str>,
    pub run_watching: Option<bool>,
    pub seen_nudges: Option<serde_json::Value>,
    pub status_for_new_chats: Option<bool>,
    pub machine_icon: Option<Option<serde_json::Value>>,
    pub machine_names: Option<serde_json::Value>,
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

pub trait StoredWorkspace: Sized {
    fn from_stored(json: serde_json::Value) -> Option<Self>;
}

impl StoredWorkspace for serde_json::Value {
    fn from_stored(json: serde_json::Value) -> Option<Self> {
        Some(json)
    }
}

impl<W: StoredWorkspace> From<Lossy<serde_json::Value>> for Option<W> {
    fn from(json: Lossy<serde_json::Value>) -> Self {
        W::from_stored(json.0)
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
    pub fn ui_state_raw(&self) -> Result<StoredUiState> {
        self.ui_state_as()
    }

    pub fn ui_state_as<W: StoredWorkspace + 'static>(&self) -> Result<StoredUiState<W>> {
        Ok(schema::ui_state::table
            .find(1)
            .select(StoredUiState::<W>::as_select())
            .first(&mut *self.conn())?)
    }

    pub fn dismiss_announcement(&self, id: &str) -> Result<()> {
        use schema::dismissed_announcements;
        diesel::insert_or_ignore_into(dismissed_announcements::table)
            .values(dismissed_announcements::id.eq(id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn announcement_dismissed(&self, id: &str) -> Result<bool> {
        use schema::dismissed_announcements;
        Ok(
            diesel::select(diesel::dsl::exists(dismissed_announcements::table.find(id)))
                .get_result(&mut *self.conn())?,
        )
    }

    pub fn update_ui_state(&self, changes: &UiStateChanges) -> Result<()> {
        if *changes == UiStateChanges::default() {
            return Ok(());
        }
        diesel::update(schema::ui_state::table.find(1))
            .set(changes)
            .execute(&mut *self.conn())?;
        Ok(())
    }
}
