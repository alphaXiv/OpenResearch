use super::*;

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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute: Option<ComputeDefault>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<StoredAgentSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_lit_sources: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "SlurmDefaults::is_empty")]
    pub slurm: SlurmDefaults,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k8s_namespace: Option<String>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlurmDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<String>,
}

impl SlurmDefaults {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComputeDefault {
    pub backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flavor: Option<String>,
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostTest {
    #[serde(skip_serializing)]
    pub host: String,
    pub reachable: bool,
    pub tools_found: bool,
    pub missing_tools: Vec<String>,
    pub error: Option<String>,
    pub tested_at: i64,
}

impl Store {
    pub fn ui_state(&self) -> Result<StoredUiState> {
        Ok(self.conn.query_row(
            "SELECT onboarding_completed, tour_completed, preferred_harness,
                    preferred_model, preferred_service_tier,
                    preferred_permission_mode, preferred_reasoning_level, workspace_state_json,
                    nested_delegation, opencode_free_models, preferred_profile,
                    favorite_models, hidden_models, model_section_order,
                    collapsed_model_sections, model_sightings, hidden_agents,
                    run_banner, run_watching, seen_nudges,
                    opencode_review_model, created_at, status_for_new_chats, machine_icon,
                    machine_names
             FROM ui_state WHERE id = 1",
            [],
            |row| {
                let profile: Option<String> = row.get(10)?;
                let harness = row.get::<_, Option<String>>(2)?;
                let model = row.get::<_, Option<String>>(3)?;
                let service_tier = row.get::<_, Option<String>>(4)?;
                let permission_mode = row.get::<_, Option<String>>(5)?;
                let reasoning_level = row.get::<_, Option<String>>(6)?;
                let workspace_json = row.get::<_, Option<String>>(7)?;
                let list = |index| -> rusqlite::Result<Vec<String>> {
                    Ok(row
                        .get::<_, Option<String>>(index)?
                        .and_then(|json| serde_json::from_str(&json).ok())
                        .unwrap_or_default())
                };
                Ok(StoredUiState {
                    onboarding_completed: row.get(0)?,
                    tour_completed: row.get(1)?,
                    preferred_agent: harness.map(|harness| StoredAgentSelection {
                        profile,
                        harness,
                        model,
                        service_tier,
                        permission_mode,
                        reasoning_level,
                    }),
                    workspace: workspace_json
                        .as_deref()
                        .and_then(GlobalWorkspaceState::from_stored),
                    nested_delegation: row.get(8)?,
                    opencode_free_models: row.get(9)?,
                    opencode_review_model: row.get(20)?,
                    favorite_models: list(11)?,
                    hidden_models: list(12)?,
                    hidden_agents: list(16)?,
                    model_section_order: list(13)?,
                    collapsed_model_sections: list(14)?,
                    model_sightings: row
                        .get::<_, Option<String>>(15)?
                        .and_then(|json| serde_json::from_str(&json).ok()),
                    run_banner: RunBannerLevel::parse(&row.get::<_, String>(17)?)
                        .unwrap_or(RunBannerLevel::Strip),
                    run_watching: row.get(18)?,
                    seen_nudges: list(19)?,
                    created_at: row.get(21)?,
                    status_for_new_chats: row.get(22)?,
                    machine_icon: row
                        .get::<_, Option<String>>(23)?
                        .and_then(|json| serde_json::from_str(&json).ok()),
                    machine_names: row
                        .get::<_, Option<String>>(24)?
                        .and_then(|json| serde_json::from_str(&json).ok())
                        .unwrap_or_default(),
                })
            },
        )?)
    }

    pub fn set_run_banner(&self, level: RunBannerLevel) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET run_banner = ?1 WHERE id = 1",
            [level.as_str()],
        )?;
        Ok(())
    }

    pub fn set_run_watching(&self, on: bool) -> Result<()> {
        self.conn
            .execute("UPDATE ui_state SET run_watching = ?1 WHERE id = 1", [on])?;
        Ok(())
    }

    pub fn set_machine_icon(&self, icon: Option<&serde_json::Value>) -> Result<()> {
        let json = icon.map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "UPDATE ui_state SET machine_icon = ?1 WHERE id = 1",
            params![json],
        )?;
        Ok(())
    }

    pub fn set_status_for_new_chats(&self, on: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET status_for_new_chats = ?1 WHERE id = 1",
            [on],
        )?;
        Ok(())
    }

    pub fn set_onboarding_completed(&self, completed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET onboarding_completed = ?1 WHERE id = 1",
            params![completed],
        )?;
        Ok(())
    }

    pub fn set_global_workspace_state(&self, workspace: &GlobalWorkspaceState) -> Result<()> {
        workspace.validate()?;
        self.conn.execute(
            "UPDATE ui_state SET workspace_state_json = ?1 WHERE id = 1",
            params![serde_json::to_string(workspace)?],
        )?;
        Ok(())
    }

    pub fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>> {
        let json: Option<String> = self.conn.query_row(
            "SELECT workspace_state_json FROM local_projects WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        Ok(json.as_deref().and_then(WorkspaceState::from_stored))
    }

    pub fn set_project_workspace_state(
        &self,
        id: &str,
        workspace: &WorkspaceState,
    ) -> Result<bool> {
        workspace.validate()?;
        Ok(self.conn.execute(
            "UPDATE local_projects SET workspace_state_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(workspace)?],
        )? > 0)
    }

    pub fn chat_lit_sources(&self, id: &str) -> Result<Option<Vec<String>>> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT lit_sources_json FROM chat_sessions WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        json.map(|json| {
            serde_json::from_str(&json).with_context(|| {
                format!("The literature sources saved for chat {id} are unreadable.")
            })
        })
        .transpose()
    }

    pub fn set_chat_lit_sources(&self, id: &str, disabled: Option<&[String]>) -> Result<bool> {
        let json = disabled.map(serde_json::to_string).transpose()?;
        Ok(self.conn.execute(
            "UPDATE chat_sessions SET lit_sources_json = ?2 WHERE id = ?1",
            params![id, json],
        )? > 0)
    }

    pub fn project_settings(&self, id: &str) -> Result<ProjectSettings> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT settings_json FROM local_projects WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        json.map_or(Ok(ProjectSettings::default()), |json| {
            serde_json::from_str(&json)
                .with_context(|| format!("The settings saved for project {id} are unreadable."))
        })
    }

    pub fn update_project_settings(
        &self,
        id: &str,
        edit: impl FnOnce(&mut ProjectSettings),
    ) -> Result<ProjectSettings> {
        let tx = self.begin_immediate()?;
        if self.get_local_project(id)?.is_none() {
            return Err(anyhow!("Project {id} is not registered in the orx store."));
        }
        let mut settings = self.project_settings(id)?;
        edit(&mut settings);
        self.conn.execute(
            "UPDATE local_projects SET settings_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&settings)?],
        )?;
        tx.commit()?;
        Ok(settings)
    }

    pub fn set_tour_completed(&self, completed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET tour_completed = ?1 WHERE id = 1",
            params![completed],
        )?;
        Ok(())
    }

    pub fn set_nested_delegation(&self, allowed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET nested_delegation = ?1 WHERE id = 1",
            params![allowed],
        )?;
        Ok(())
    }

    pub fn set_ui_json(&self, column: &'static str, value: &impl Serialize) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE ui_state SET {column} = ?1 WHERE id = 1"),
            params![serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn set_opencode_review_model(&self, model: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET opencode_review_model = ?1 WHERE id = 1",
            params![model],
        )?;
        Ok(())
    }

    pub fn set_opencode_free_models(&self, offered: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET opencode_free_models = ?1 WHERE id = 1",
            params![offered],
        )?;
        Ok(())
    }

    pub fn set_preferred_agent(&self, selection: &StoredAgentSelection) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state
             SET preferred_harness = ?1, preferred_model = ?2,
                 preferred_service_tier = ?3,
                 preferred_permission_mode = ?4, preferred_reasoning_level = ?5, preferred_profile = ?6
             WHERE id = 1",
            params![
                selection.harness,
                selection.model,
                selection.service_tier,
                selection.permission_mode,
                selection.reasoning_level,
                selection.profile,
            ],
        )?;
        Ok(())
    }

    pub fn dismiss_announcement(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO dismissed_announcements (id) VALUES (?1)",
            [id],
        )?;
        Ok(())
    }

    pub fn announcement_dismissed(&self, id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM dismissed_announcements WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn upsert_ssh_host_test(&self, t: &SshHostTest) -> Result<()> {
        self.conn.execute(
            "INSERT INTO ssh_host_tests (host, reachable, git_found, tools_found, missing_tools, error, tested_at)
             VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6)
             ON CONFLICT(host) DO UPDATE SET
               reachable = excluded.reachable,
               tools_found = excluded.tools_found,
               missing_tools = excluded.missing_tools,
               error = excluded.error,
               tested_at = excluded.tested_at",
            params![
                t.host,
                t.reachable,
                t.tools_found,
                t.missing_tools.join(","),
                t.error,
                t.tested_at
            ],
        )?;
        Ok(())
    }

    pub fn list_ssh_host_tests(&self) -> Result<Vec<SshHostTest>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT host, reachable, tools_found, missing_tools, error, tested_at FROM ssh_host_tests",
            )?;
        let rows = stmt.query_map([], |row| {
            let missing_tools = row.get::<_, String>(3)?;
            Ok(SshHostTest {
                host: row.get(0)?,
                reachable: row.get(1)?,
                tools_found: row.get(2)?,
                missing_tools: missing_tools
                    .split(',')
                    .filter(|tool| !tool.is_empty())
                    .map(str::to_string)
                    .collect(),
                error: row.get(4)?,
                tested_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}
