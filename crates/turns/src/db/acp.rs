use super::TurnsDb;
use diesel::prelude::*;
use diesel::OptionalExtension;
use serde_json::Value;
use store::schema::chat_sessions;
use store::StoredChatSession;
use system::error::{anyhow, Result};
use system::settings::AcpDefinition as Definition;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionState {
    pub launch: Definition,
    pub configuration: serde_json::Value,
}

impl TurnsDb<'_> {
    pub fn save_acp_session_state(self, session_id: &str, state: &AcpSessionState) -> Result<()> {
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

    pub fn ensure_acp_session_state(self, session_id: &str) -> Result<Option<AcpSessionState>> {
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
        if let Some(state) = self.acp_launch_for_session(&session)? {
            self.save_acp_session_state(session_id, &state)?;
        }
        self.acp_session_state(session_id)
    }

    pub fn acp_session_state(self, session_id: &str) -> Result<Option<AcpSessionState>> {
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

    pub fn acp_launch_for_session(
        self,
        session: &StoredChatSession,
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
        let launch = agents::acp::registered_definitions()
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
