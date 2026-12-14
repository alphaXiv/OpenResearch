use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel::OptionalExtension;
use serde_json::Value;

use super::schema::chat_sessions;
use super::{Store, StoredChatSession};
use crate::error::{anyhow, Result};
use orx_system::settings::AcpDefinition as Definition;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionState {
    pub launch: Definition,
    pub configuration: serde_json::Value,
}

impl Store {
    pub fn save_acp_session_state(&self, session_id: &str, state: &AcpSessionState) -> Result<()> {
        diesel::update(
            chat_sessions::table
                .filter(chat_sessions::id.eq(session_id))
                .filter(chat_sessions::acp_launch.is_null()),
        )
        .set((
            chat_sessions::acp_launch.eq(serde_json::to_value(&state.launch)?),
            chat_sessions::acp_configuration.eq(&state.configuration),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn ensure_acp_session_state_with(
        &self,
        session_id: &str,
        definitions: impl FnOnce() -> Vec<Definition>,
    ) -> Result<Option<AcpSessionState>> {
        if let Some(state) = self.acp_session_state(session_id)? {
            return Ok(Some(state));
        }
        let Some(session) = self.get_chat_session(session_id)? else {
            return Ok(None);
        };
        if session.native_session_id.is_some() {
            return Err(anyhow!(
                "The ACP chat's saved launch configuration is missing"
            ));
        }
        if let Some(state) = self.acp_launch_for_session(&session, definitions)? {
            self.save_acp_session_state(session_id, &state)?;
        }
        self.acp_session_state(session_id)
    }

    pub fn acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>> {
        let saved: Option<(Value, Option<Value>)> = chat_sessions::table
            .filter(chat_sessions::id.eq(session_id))
            .filter(chat_sessions::acp_launch.is_not_null())
            .select((
                chat_sessions::acp_launch.assume_not_null(),
                chat_sessions::acp_configuration,
            ))
            .first(&mut *self.conn())
            .optional()?;
        let Some((launch, configuration)) = saved else {
            return Ok(None);
        };
        Ok(Some(AcpSessionState {
            launch: serde_json::from_value(launch)?,
            configuration: configuration.unwrap_or_else(|| serde_json::json!([])),
        }))
    }

    pub fn apply_acp_configuration_update(
        &self,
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
        &self,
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
        &self,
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

    pub fn acp_launch_for_session(
        &self,
        session: &StoredChatSession,
        definitions: impl FnOnce() -> Vec<Definition>,
    ) -> Result<Option<AcpSessionState>> {
        if !session.harness.starts_with("acp:") {
            return Ok(None);
        }
        if let Some(parent) = session.side_parent_session_id.as_deref() {
            if let Some(state) = self.acp_session_state(parent)? {
                if state.launch.id == session.harness {
                    return Ok(Some(state));
                }
            }
        }
        let launch = definitions()
            .into_iter()
            .find(|definition| definition.id == session.harness)
            .ok_or_else(|| anyhow!("This ACP agent is no longer configured"))?;
        launch.validate()?;
        Ok(Some(AcpSessionState {
            launch,
            configuration: serde_json::json!([]),
        }))
    }
}
