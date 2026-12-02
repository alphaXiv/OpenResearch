use super::*;
use crate::local::acp::Definition;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionState {
    pub launch: Definition,
    pub configuration: serde_json::Value,
}

impl Store {
    pub(super) fn save_acp_session_state(
        &self,
        session_id: &str,
        state: &AcpSessionState,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO acp_sessions (session_id, launch_json, configuration_json) VALUES (?1, ?2, ?3)",
            params![session_id, serde_json::to_string(&state.launch)?, serde_json::to_string(&state.configuration)?],
        )?;
        Ok(())
    }

    pub fn ensure_acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>> {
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

    pub fn acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>> {
        let saved: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT launch_json, configuration_json FROM acp_sessions WHERE session_id = ?1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        saved
            .map(|(launch, configuration)| {
                Ok(AcpSessionState {
                    launch: serde_json::from_str(&launch)?,
                    configuration: serde_json::from_str(&configuration)?,
                })
            })
            .transpose()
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
        let changed = self.conn.execute("UPDATE acp_sessions SET configuration_json = json_set(configuration_json, ?2, json(?3)) WHERE session_id = ?1", params![session_id, path, value.to_string()])?;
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
        let changed = self.conn.execute(
            "UPDATE acp_sessions SET configuration_json = ?2 WHERE session_id = ?1",
            params![session_id, serde_json::to_string(configuration)?],
        )?;
        if changed != 1 {
            return Err(anyhow!("ACP session no longer exists"));
        }
        Ok(())
    }

    pub(super) fn acp_launch_for_session(
        &self,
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
        let launch = crate::local::acp::registered_definitions()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    #[test]
    fn acp_first_turn_repairs_missing_state_without_redirecting_native_sessions() {
        if !crate::config::in_test_child(&[]) {
            return;
        }

        let preset = crate::local::acp::presets().remove(0).launch;
        let mut saved = preset.clone();
        saved.id = format!("acp:{}", uuid::Uuid::new_v4());
        crate::local::acp::save(saved, true).unwrap();

        let dir = std::env::temp_dir().join(format!("orx-acp-repair-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let mut session = chat_session_fixture("legacy-demo");
        session.harness = preset.id;
        store.create_chat_session(&session).unwrap();
        store
            .conn
            .execute(
                "DELETE FROM acp_sessions WHERE session_id = ?1",
                [&session.id],
            )
            .unwrap();
        let repaired = store
            .ensure_acp_session_state(&session.id)
            .unwrap()
            .unwrap();
        assert_eq!(repaired.launch.id, session.harness);
        store
            .conn
            .execute(
                "UPDATE chat_sessions SET native_session_id = 'native' WHERE id = ?1",
                [&session.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "DELETE FROM acp_sessions WHERE session_id = ?1",
                [&session.id],
            )
            .unwrap();
        assert!(store.ensure_acp_session_state(&session.id).is_err());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn acp_side_chat_keeps_launch_snapshot_and_deletes_its_state() {
        let dir = std::env::temp_dir().join(format!("orx-acp-store-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let parent = chat_session_fixture("parent");
        store.create_chat_session(&parent).unwrap();
        let launch = crate::local::acp::Definition {
            id: format!("acp:{}", uuid::Uuid::new_v4()),
            name: "Saved agent".into(),
            executable: "original-agent".into(),
            arguments: vec!["original argument".into()],
            unknown: Default::default(),
        };
        store.conn.execute(
            "INSERT INTO acp_sessions(session_id, launch_json, configuration_json) VALUES (?1, ?2, ?3)",
            params![parent.id, serde_json::to_string(&launch).unwrap(), "[]"],
        ).unwrap();
        let mut side = chat_session_fixture("side");
        side.harness = launch.id.clone();
        side.side_parent_session_id = Some(parent.id.clone());
        store.create_chat_session(&side).unwrap();
        assert_eq!(
            store.acp_session_state("side").unwrap().unwrap().launch,
            launch
        );
        assert!(store
            .get_chat_session("side")
            .unwrap()
            .unwrap()
            .native_session_id
            .is_none());
        let configuration = serde_json::json!([{"id":"model", "currentValue":"native/model"}]);
        store.set_acp_configuration("side", &configuration).unwrap();
        drop(store);
        let store = Store::open_at(dir.clone()).unwrap();
        assert_eq!(
            store
                .acp_session_state("side")
                .unwrap()
                .unwrap()
                .configuration,
            configuration
        );
        store.delete_chat_session("side").unwrap();
        assert!(store.acp_session_state("side").unwrap().is_none());
        assert!(store.acp_session_state("parent").unwrap().is_some());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
