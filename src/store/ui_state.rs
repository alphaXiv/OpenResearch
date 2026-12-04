use diesel::prelude::*;
use diesel::sql_types::Jsonb;
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StoredUiState {
    pub onboarding_completed: bool,
    pub tour_completed: bool,
    pub preferred_agent: Option<StoredAgentSelection>,
    pub workspace: Option<GlobalWorkspaceState>,
    pub nested_delegation: bool,
    pub opencode_free_models: bool,
    pub opencode_review_model: Option<String>,
    pub favorite_models: Vec<String>,
    pub hidden_models: Vec<String>,
    pub hidden_agents: Vec<String>,
    pub model_section_order: Vec<String>,
    pub collapsed_model_sections: Vec<String>,
    pub model_sightings: Option<serde_json::Value>,
    pub run_banner: RunBannerLevel,
    pub run_watching: bool,
    pub seen_nudges: Vec<String>,
    pub created_at: Option<i64>,
    pub status_for_new_chats: bool,
    pub machine_icon: Option<serde_json::Value>,
    pub machine_names: std::collections::BTreeMap<String, String>,
}

impl Store {
    pub fn ui_state(&self) -> Result<StoredUiState> {
        use schema::ui_state;

        #[derive(Queryable, Selectable)]
        #[diesel(table_name = ui_state, check_for_backend(diesel::sqlite::Sqlite))]
        struct UiStateRow {
            onboarding_completed: bool,
            tour_completed: bool,
            preferred_harness: Option<String>,
            preferred_model: Option<String>,
            preferred_service_tier: Option<String>,
            preferred_permission_mode: Option<String>,
            preferred_reasoning_level: Option<String>,
            preferred_profile: Option<String>,
            workspace_state_json: Option<serde_json::Value>,
            nested_delegation: bool,
            opencode_free_models: bool,
            opencode_review_model: Option<String>,
            favorite_models: Option<serde_json::Value>,
            hidden_models: Option<serde_json::Value>,
            hidden_agents: Option<serde_json::Value>,
            model_section_order: Option<serde_json::Value>,
            collapsed_model_sections: Option<serde_json::Value>,
            model_sightings: Option<serde_json::Value>,
            run_banner: String,
            run_watching: bool,
            seen_nudges: Option<serde_json::Value>,
            created_at: Option<i64>,
            status_for_new_chats: bool,
            machine_icon: Option<serde_json::Value>,
            machine_names: Option<serde_json::Value>,
        }

        let row = ui_state::table
            .find(1)
            .select(UiStateRow::as_select())
            .first(&mut *self.conn())?;
        let list = |json: Option<serde_json::Value>| -> Vec<String> {
            json.and_then(|json| serde_json::from_value(json).ok())
                .unwrap_or_default()
        };
        Ok(StoredUiState {
            onboarding_completed: row.onboarding_completed,
            tour_completed: row.tour_completed,
            preferred_agent: row.preferred_harness.map(|harness| StoredAgentSelection {
                profile: row.preferred_profile,
                harness,
                model: row.preferred_model,
                service_tier: row.preferred_service_tier,
                permission_mode: row.preferred_permission_mode,
                reasoning_level: row.preferred_reasoning_level,
            }),
            workspace: row
                .workspace_state_json
                .and_then(GlobalWorkspaceState::from_stored),
            nested_delegation: row.nested_delegation,
            opencode_free_models: row.opencode_free_models,
            opencode_review_model: row.opencode_review_model,
            favorite_models: list(row.favorite_models),
            hidden_models: list(row.hidden_models),
            hidden_agents: list(row.hidden_agents),
            model_section_order: list(row.model_section_order),
            collapsed_model_sections: list(row.collapsed_model_sections),
            model_sightings: row.model_sightings,
            run_banner: RunBannerLevel::parse(&row.run_banner).unwrap_or(RunBannerLevel::Strip),
            run_watching: row.run_watching,
            seen_nudges: list(row.seen_nudges),
            created_at: row.created_at,
            status_for_new_chats: row.status_for_new_chats,
            machine_icon: row.machine_icon,
            machine_names: row
                .machine_names
                .and_then(|json| serde_json::from_value(json).ok())
                .unwrap_or_default(),
        })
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
        use schema::ui_state;
        self.update_ui_state((
            ui_state::preferred_harness.eq(&selection.harness),
            ui_state::preferred_model.eq(&selection.model),
            ui_state::preferred_service_tier.eq(&selection.service_tier),
            ui_state::preferred_permission_mode.eq(&selection.permission_mode),
            ui_state::preferred_reasoning_level.eq(&selection.reasoning_level),
            ui_state::preferred_profile.eq(&selection.profile),
        ))
    }
}
