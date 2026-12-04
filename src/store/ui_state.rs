use diesel::prelude::*;
use diesel::sql_types::Jsonb;
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use super::rows::Lossy;
use super::{schema, Store};
use crate::error::Result;
use crate::workspace_state::GlobalWorkspaceState;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelection {
    pub profile: Option<String>,
    pub harness: String,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub reasoning_level: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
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

    fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Strip => "strip",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Queryable, Selectable)]
#[diesel(table_name = schema::ui_state, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct StoredUiState {
    pub onboarding_completed: bool,
    pub tour_completed: bool,
    #[diesel(deserialize_as = Lossy<Option<StoredAgentSelection>>)]
    pub preferred_agent: Option<StoredAgentSelection>,
    #[diesel(column_name = workspace_state_json, deserialize_as = Lossy<serde_json::Value>)]
    pub workspace: Option<GlobalWorkspaceState>,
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

impl From<Lossy<serde_json::Value>> for Option<GlobalWorkspaceState> {
    fn from(json: Lossy<serde_json::Value>) -> Self {
        GlobalWorkspaceState::from_stored(json.0)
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

    fn update_ui_state<V>(&self, changes: V) -> Result<()>
    where
        V: AsChangeset<Target = schema::ui_state::table>,
        diesel::dsl::Update<diesel::dsl::Find<schema::ui_state::table, i64>, V>:
            diesel::query_builder::AsQuery
                + diesel::query_dsl::methods::ExecuteDsl<SqliteConnection>,
    {
        diesel::update(schema::ui_state::table.find(1))
            .set(changes)
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_run_banner(&self, level: RunBannerLevel) -> Result<()> {
        self.update_ui_state(schema::ui_state::run_banner.eq(level.as_str()))
    }

    pub fn set_run_watching(&self, on: bool) -> Result<()> {
        self.update_ui_state(schema::ui_state::run_watching.eq(on))
    }

    pub fn set_machine_icon(&self, icon: Option<&serde_json::Value>) -> Result<()> {
        self.update_ui_state(schema::ui_state::machine_icon.eq(icon))
    }

    pub fn set_status_for_new_chats(&self, on: bool) -> Result<()> {
        self.update_ui_state(schema::ui_state::status_for_new_chats.eq(on))
    }

    pub fn set_onboarding_completed(&self, completed: bool) -> Result<()> {
        self.update_ui_state(schema::ui_state::onboarding_completed.eq(completed))
    }

    pub fn set_global_workspace_state(&self, workspace: &GlobalWorkspaceState) -> Result<()> {
        workspace.validate()?;
        self.update_ui_state(
            schema::ui_state::workspace_state_json.eq(serde_json::to_value(workspace)?),
        )
    }

    pub fn set_tour_completed(&self, completed: bool) -> Result<()> {
        self.update_ui_state(schema::ui_state::tour_completed.eq(completed))
    }

    pub fn set_nested_delegation(&self, allowed: bool) -> Result<()> {
        self.update_ui_state(schema::ui_state::nested_delegation.eq(allowed))
    }

    pub fn set_ui_json(&self, column: &'static str, value: &impl Serialize) -> Result<()> {
        diesel::sql_query(format!("UPDATE ui_state SET {column} = ?1 WHERE id = 1"))
            .bind::<Jsonb, _>(serde_json::to_value(value)?)
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_opencode_review_model(&self, model: Option<&str>) -> Result<()> {
        self.update_ui_state(schema::ui_state::opencode_review_model.eq(model))
    }

    pub fn set_opencode_free_models(&self, offered: bool) -> Result<()> {
        self.update_ui_state(schema::ui_state::opencode_free_models.eq(offered))
    }

    pub fn set_preferred_agent(&self, selection: &StoredAgentSelection) -> Result<()> {
        self.update_ui_state(schema::ui_state::preferred_agent.eq(serde_json::to_value(selection)?))
    }
}
