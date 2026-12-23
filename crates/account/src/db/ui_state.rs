use super::schema;
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use store::rows::Lossy;
use system::error::Result;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelection {
    pub profile: Option<String>,
    pub harness: agents_contract::Harness,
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
    pub keep_researching: bool,
    pub machine_icon: Option<serde_json::Value>,
    #[diesel(deserialize_as = Lossy<BTreeMap<String, String>>)]
    pub machine_names: BTreeMap<String, String>,
}

impl From<String> for RunBannerLevel {
    fn from(level: String) -> Self {
        Self::parse(&level).unwrap_or(Self::Strip)
    }
}

pub fn ui_state(store: &store::Store) -> Result<StoredUiState> {
    let mut state = schema::ui_state::table
        .find(1)
        .select(StoredUiState::as_select())
        .first(&mut *store.conn())?;

    for models in [&mut state.favorite_models, &mut state.hidden_models] {
        if models.iter().any(|key| key == "orchestrator") {
            models.retain(|key| key != "orchestrator");
            for planner in ["(neon) orchestrator", "(carbon) orchestrator"] {
                if !models.iter().any(|key| key == planner) {
                    models.push(planner.to_owned());
                }
            }
        }
    }

    Ok(state)
}

pub fn unhide_agent(store: &store::Store, key: &str) -> Result<()> {
    let mut hidden = ui_state(store)?.hidden_agents;
    let before = hidden.len();
    hidden.retain(|hidden| hidden != key);
    if hidden.len() != before {
        diesel::update(schema::ui_state::table.find(1))
            .set(schema::ui_state::hidden_agents.eq(serde_json::to_value(hidden)?))
            .execute(&mut *store.conn())?;
    }
    Ok(())
}

pub fn run_watching() -> store_sql::Fragment<diesel::sql_types::Bool> {
    use schema::ui_state;
    store_sql::fragment(diesel::dsl::exists(
        ui_state::table
            .filter(ui_state::id.eq(1))
            .filter(ui_state::run_watching),
    ))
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
    pub keep_researching: Option<bool>,
    pub machine_icon: Option<Option<serde_json::Value>>,
    pub machine_names: Option<serde_json::Value>,
}

pub fn update_ui_state(store: &store::Store, changes: &UiStateChanges) -> Result<()> {
    if *changes == UiStateChanges::default() {
        return Ok(());
    }
    diesel::update(schema::ui_state::table.find(1))
        .set(changes)
        .execute(&mut *store.conn())?;
    Ok(())
}
