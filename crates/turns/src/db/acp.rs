use super::schema::turn_sessions;
use crate::Turns;
use agents::contract::NativeConfiguration;
use diesel::prelude::*;
use diesel::OptionalExtension;
use serde_json::Value;
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::settings::AcpDefinition as Definition;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionState {
    pub launch: Definition,
    pub configuration: serde_json::Value,
}

impl Turns {
    pub fn start_acp(store: &Store, session: &StoredChatSession) -> Result<()> {
        if !session.harness.is_acp() {
            return Ok(());
        }
        let state = match session
            .side_parent_session_id
            .as_deref()
            .map(|parent| Self::acp_state(store, parent))
            .transpose()?
            .flatten()
            .filter(|state| {
                agents::acp_harness(&state.launch).is_ok_and(|id| id == session.harness)
            }) {
            Some(state) => state,
            None => {
                let launch = agents::custom_agent_definitions()
                    .into_iter()
                    .find(|definition| {
                        agents::acp_harness(definition).is_ok_and(|id| id == session.harness)
                    })
                    .ok_or_else(|| anyhow!("This ACP agent is no longer configured"))?;
                launch.validate()?;
                AcpSessionState {
                    launch,
                    configuration: serde_json::json!([]),
                }
            }
        };
        diesel::update(
            turn_sessions::table
                .filter(turn_sessions::session_id.eq(&session.id))
                .filter(turn_sessions::acp_launch.is_null()),
        )
        .set((
            turn_sessions::acp_launch.eq(serde_json::to_value(&state.launch)?),
            turn_sessions::acp_configuration.eq(&state.configuration),
            turn_sessions::updated_at.eq(system::now_ms()),
        ))
        .execute(&mut *store.conn())?;
        Ok(())
    }

    pub fn ensure_acp_state(
        store: &Store,
        chats: &dyn store::ChatTables,
        session_id: &str,
    ) -> Result<Option<AcpSessionState>> {
        if let Some(state) = Self::acp_state(store, session_id)? {
            return Ok(Some(state));
        }
        let Some(session) = chats.get_chat_session(store, session_id)? else {
            return Ok(None);
        };
        if session.native_session_id.is_some() {
            return Err(anyhow!(
                "The ACP chat's saved launch configuration is missing"
            ));
        }
        Self::start_acp(store, &session)?;
        Self::acp_state(store, session_id)
    }

    pub fn acp_state(store: &Store, session_id: &str) -> Result<Option<AcpSessionState>> {
        let saved: Option<(Value, Option<Value>)> = turn_sessions::table
            .filter(turn_sessions::session_id.eq(session_id))
            .filter(turn_sessions::acp_launch.is_not_null())
            .select((
                turn_sessions::acp_launch.assume_not_null(),
                turn_sessions::acp_configuration,
            ))
            .first(&mut *store.conn())
            .optional()?;
        let Some((launch, configuration)) = saved else {
            return Ok(None);
        };
        Ok(Some(AcpSessionState {
            launch: serde_json::from_value(launch)?,
            configuration: configuration.unwrap_or_else(|| serde_json::json!([])),
        }))
    }

    pub fn configure_acp(
        store: &Store,
        session_id: &str,
        change: NativeConfiguration<'_>,
    ) -> Result<()> {
        let (path, value) = match change {
            NativeConfiguration::Replace(configuration) => {
                let changed = diesel::update(
                    turn_sessions::table
                        .filter(turn_sessions::session_id.eq(session_id))
                        .filter(turn_sessions::acp_launch.is_not_null()),
                )
                .set((
                    turn_sessions::acp_configuration.eq(configuration),
                    turn_sessions::updated_at.eq(system::now_ms()),
                ))
                .execute(&mut *store.conn())?;
                if changed != 1 {
                    return Err(anyhow!("ACP session no longer exists"));
                }
                return Ok(());
            }
            NativeConfiguration::Update(update) => match update["sessionUpdate"].as_str() {
                Some("config_option_update") if update["configOptions"].is_array() => {
                    ("$.configOptions", &update["configOptions"])
                }
                Some("current_mode_update") if update["currentModeId"].is_string() => {
                    ("$.modes.currentModeId", &update["currentModeId"])
                }
                _ => return Ok(()),
            },
            NativeConfiguration::Set { path, value } => (path, value),
        };
        let changed = diesel::update(
            turn_sessions::table
                .filter(turn_sessions::session_id.eq(session_id))
                .filter(turn_sessions::acp_launch.is_not_null()),
        )
        .set((
            turn_sessions::acp_configuration.eq(diesel::dsl::jsonb_set_1::<
                diesel::sql_types::Jsonb,
                diesel::sql_types::Json,
                _,
                _,
                _,
            >(
                store_sql::coalesce(turn_sessions::acp_configuration, serde_json::json!([])),
                path,
                diesel::dsl::json::<diesel::sql_types::Text, _>(value.to_string()),
            )
            .nullable()),
            turn_sessions::updated_at.eq(system::now_ms()),
        ))
        .execute(&mut *store.conn())?;
        if changed != 1 {
            return Err(anyhow!("ACP session no longer exists"));
        }
        Ok(())
    }
}
