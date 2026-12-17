use super::AppDb;
use diesel::prelude::*;
use store::schema;
use system::error::Result;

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

impl AppDb<'_> {
    pub fn update_ui_state(self, changes: &UiStateChanges) -> Result<()> {
        if *changes == UiStateChanges::default() {
            return Ok(());
        }
        diesel::update(schema::ui_state::table.find(1))
            .set(changes)
            .execute(&mut *self.conn())?;
        Ok(())
    }
}
