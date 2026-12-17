use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::Text;
use store::schema::chat_sessions;
use system::error::{anyhow, Result};

impl ChatsDb<'_> {
    pub fn apply_acp_configuration_update(
        self,
        session_id: &str,
        update: &serde_json::Value,
    ) -> Result<()> {
        let (path, value) = match update["sessionUpdate"].as_str() {
            Some("config_option_update") if update["configOptions"].is_array() => {
                ("$.configOptions", &update["configOptions"])
            }
            Some("current_mode_update") if update["currentModeId"].is_string() => {
                ("$.modes.currentModeId", &update["currentModeId"])
            }
            _ => return Ok(()),
        };
        self.set_acp_configuration_value(session_id, path, value)
    }

    pub fn set_acp_configuration_value(
        self,
        session_id: &str,
        path: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let changed = diesel::sql_query(
            "UPDATE chat_sessions
             SET acp_configuration = jsonb_set(COALESCE(acp_configuration, jsonb('[]')), ?2, json(?3))
             WHERE id = ?1 AND acp_launch IS NOT NULL",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(path)
        .bind::<Text, _>(value.to_string())
        .execute(&mut *self.conn())?;
        if changed != 1 {
            return Err(anyhow!("ACP session no longer exists"));
        }
        Ok(())
    }

    pub fn set_acp_configuration(
        self,
        session_id: &str,
        configuration: &serde_json::Value,
    ) -> Result<()> {
        let changed = diesel::update(
            chat_sessions::table
                .filter(chat_sessions::id.eq(session_id))
                .filter(chat_sessions::acp_launch.is_not_null()),
        )
        .set(chat_sessions::acp_configuration.eq(configuration))
        .execute(&mut *self.conn())?;
        if changed != 1 {
            return Err(anyhow!("ACP session no longer exists"));
        }
        Ok(())
    }
}
