use super::*;

/// An experiment a chat created, launched a run of, or asked to be woken for.
/// Listed live first, then unarchived before archived, each newest activity first.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperiment {
    pub experiment: LocalExperiment,
    pub project_name: String,
    /// Its newest live run, else its newest run; `None` until it has been run.
    /// A forced relaunch can leave an older run live, so the newest run alone
    /// could hide work still in flight.
    pub current_run: Option<StoredRun>,
}

#[derive(Debug, Clone)]
pub struct ProjectActivitySummary {
    pub project_id: String,
    pub total_agents: usize,
    pub running_experiments: usize,
    pub total_experiments: usize,
    pub last_message_at: Option<i64>,
    pub last_activity_at: i64,
}

/// The Overleaf project one `.tex` file pushes to. Per file, not per project:
/// a checkout can hold a paper and a rebuttal, and they are different Overleaf
/// projects.
#[derive(Debug, Clone)]
pub struct OverleafLink {
    pub overleaf_project_id: String,
    /// `www.overleaf.com`, or a Server Pro site.
    pub host: String,
    /// Overleaf's HEAD at the last sync. A poll that sees the same sha knows
    /// nothing moved there, and can skip the clone.
    pub head: String,
    /// What both sides agreed on at the last sync (path to content hash) — the
    /// only thing that gives a later difference a direction.
    pub baseline: std::collections::BTreeMap<String, String>,
    /// The checkout the baseline was taken from. A session worktree and the hub
    /// clone hold different copies of the same path, and an agreement made
    /// against one says nothing about the other.
    pub root: String,
}

impl OverleafLink {
    pub fn project(&self) -> crate::local::overleaf::Project {
        crate::local::overleaf::Project {
            id: self.overleaf_project_id.clone(),
            host: self.host.clone(),
        }
    }
}

/// A new project a chat waits to move into once its turn ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProjectMove {
    pub name: String,
    pub path: String,
    /// The proposal the user confirmed, as [`LocalProject::proposal`] records it.
    pub proposal: Option<String>,
    pub requested_at: i64,
    /// Whether the chat had no project when asked; older versions leave it out.
    pub scratch: Option<bool>,
}

impl ChatProjectMove {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get(0)?,
            path: row.get(1)?,
            proposal: row.get(2)?,
            requested_at: row.get(3)?,
            scratch: row.get(4)?,
        })
    }
}

const PROJECT_COLS: &str = "id, name, slug, github_owner, github_repo, github_sync_enabled, \
                            baseline_branch, repo_path, run_command, paper_id, created_at, updated_at, icon_json, \
                            proposal_id";

fn project_found(id: &str, changed: usize) -> Result<()> {
    if changed == 0 {
        return Err(anyhow!("Project {id} was not found."));
    }
    Ok(())
}

/// The one insert of a project row, so every column `PROJECT_COLS` names gets its value.
fn insert_local_project(conn: &rusqlite::Connection, p: &LocalProject) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO local_projects ({PROJECT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
        params![
            p.id, p.name, p.slug, p.github_owner, p.github_repo,
            p.github_sync_enabled, p.baseline_branch, p.repo_path, p.run_command, p.paper_id,
            p.created_at, p.updated_at, p.icon.as_ref().map(|icon| icon.to_string()), p.proposal,
        ],
    )?;
    Ok(())
}

const EXPERIMENT_COLS: &str = "id, project_id, parent_experiment_id, slug, branch_name, \
                               title, description, run_command, agent_status, created_at, \
                               updated_at, chat_session_id, archived";

impl Store {
    /// Atomically install a fully-materialized demo project. The project id is
    /// the idempotency key: a completed prior seed is left byte-for-byte intact.
    pub fn create_demo_snapshot(
        &self,
        project: &LocalProject,
        experiments: &[crate::local::model::LocalExperiment],
        run: &StoredRun,
        sessions: &[StoredChatSession],
        messages: &[StoredChatMessage],
    ) -> Result<bool> {
        let tx = self.begin()?;
        let inserted = tx.execute(
            &format!("INSERT OR IGNORE INTO local_projects ({PROJECT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
            params![
                project.id,
                project.name,
                project.slug,
                project.github_owner,
                project.github_repo,
                project.github_sync_enabled,
                project.baseline_branch,
                project.repo_path,
                project.run_command,
                project.paper_id,
                project.created_at,
                project.updated_at,
                project.icon.as_ref().map(|icon| icon.to_string()),
                project.proposal,
            ],
        )?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(false);
        }
        for experiment in experiments {
            tx.execute(
                &format!("INSERT INTO local_experiments ({EXPERIMENT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"),
                params![
                    experiment.id,
                    experiment.project_id,
                    experiment.parent_experiment_id,
                    experiment.slug,
                    experiment.branch_name,
                    experiment.title,
                    experiment.description,
                    experiment.run_command,
                    experiment.agent_status,
                    experiment.created_at,
                    experiment.updated_at,
                    experiment.chat_session_id,
                    experiment.archived,
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, command,
                               created_at, updated_at, ended_at, exit_code, commit_sha,
                               result_markdown, cancel_requested, chat_session_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                run.id,
                run.experiment_id,
                run.project_id,
                run.status,
                run.backend_json,
                run.command,
                run.created_at,
                run.updated_at,
                run.ended_at,
                run.exit_code,
                run.commit_sha,
                run.result_markdown,
                run.cancel_requested,
                run.chat_session_id,
            ],
        )?;
        for session in sessions {
            tx.execute(
                "INSERT INTO chat_sessions (id, project_id, harness, native_session_id, title,
                                            title_source, model, service_tier, permission_mode, plan_mode,
                                            plan_reset_pending, reasoning_level,
                                            archived, context_usage_json, bootstrap_context,
                                            active_leaf_id, created_at, updated_at, side_parent_session_id, side_parent_leaf_id, profile_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    session.id,
                    session.project_id,
                    session.harness,
                    session.native_session_id,
                    session.title,
                    session.title_source,
                    session.model,
                    session.service_tier,
                    session.permission_mode,
                    session.plan_mode,
                    session.plan_reset_pending,
                    session.reasoning_level,
                    session.archived,
                    session.context_usage_json,
                    session.bootstrap_context,
                    session.active_leaf_id,
                    session.created_at,
                    session.updated_at,
                    session.side_parent_session_id,
                    session.side_parent_leaf_id,
                    session.profile_id,
                ],
            )?;
            if let Some(state) = self.acp_launch_for_session(session)? {
                self.save_acp_session_state(&session.id, &state)?;
            }
        }
        for message in messages {
            tx.execute(
                "INSERT INTO chat_messages (id, session_id, role, parts_json, created_at,
                                            parent_id, base_native_session_id,
                                            result_native_session_id, completed_at, native_harness)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                         COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                             AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
                params![
                    message.id,
                    message.session_id,
                    message.role,
                    message.parts_json,
                    message.created_at,
                    message.parent_id,
                    message.base_native_session_id,
                    message.result_native_session_id,
                    message.completed_at,
                    message.native_harness,
                ],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn create_local_project(&self, p: &LocalProject) -> Result<()> {
        insert_local_project(&self.conn, p)
    }

    fn project_cols(&self) -> Result<String> {
        Ok(if self.has_column("local_projects", "proposal_id")? {
            PROJECT_COLS.to_string()
        } else {
            PROJECT_COLS.replace("proposal_id", "NULL AS proposal_id")
        })
    }

    pub fn get_local_project(&self, id: &str) -> Result<Option<LocalProject>> {
        let p = self
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM local_projects WHERE id = ?1",
                    self.project_cols()?
                ),
                params![id],
                LocalProject::from_row,
            )
            .optional()?;
        Ok(p)
    }

    #[allow(dead_code)]
    pub fn get_local_project_by_slug(&self, slug: &str) -> Result<Option<LocalProject>> {
        let p = self
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM local_projects WHERE slug = ?1",
                    self.project_cols()?
                ),
                params![slug],
                LocalProject::from_row,
            )
            .optional()?;
        Ok(p)
    }

    pub fn list_local_projects(&self) -> Result<Vec<LocalProject>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM local_projects ORDER BY updated_at DESC",
            self.project_cols()?
        ))?;
        let rows = stmt.query_map([], LocalProject::from_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Delete a childless experiment with its runs' rows and local artifacts, queueing their
    /// remote dirs. `before_rows` runs once the checks pass, so a refusal leaves it undone.
    pub fn delete_local_experiment(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.while_deleting("experiment", || {
            self.delete_local_experiment_locked(id, before_rows)
        })
    }

    fn delete_local_experiment_locked(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        // A concurrent delete may have won, and a new experiment may now own its branch.
        if self.get_local_experiment(id)?.is_none() {
            return Err(anyhow!("Experiment {id} not found."));
        }
        let children: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM local_experiments WHERE parent_experiment_id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        if children > 0 {
            return Err(anyhow!(
                "Experiment {id} has {children} child experiment(s); delete them or move them with `orx exp move` first."
            ));
        }
        let runs = self.list_runs_by_experiment(id)?;
        if runs
            .iter()
            .any(|run| !crate::local::is_terminal(&run.status))
        {
            return Err(anyhow!(
                "Cannot delete this experiment while its runs are still in flight."
            ));
        }
        // Refuse what cleanup would, such as a supervisor still winding down, before `before_rows` acts.
        validate_deleted_runs(&runs)?;
        self.validate_run_artifact_roots()?;
        for run in &runs {
            self.orphan_fate(&run.id, true)?;
        }
        before_rows()?;
        // Keep rows on filesystem errors so deletion can be retried with the same handles.
        self.cleanup_deleted_run_artifacts(&runs, "experiment")?;
        let tx = self.begin()?;
        queue_remote_cleanups(&tx, "experiment_id", id, true)?;
        tx.execute("DELETE FROM runs WHERE experiment_id = ?1", params![id])?;
        tx.execute("DELETE FROM local_experiments WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    /// Delete a project, its rows, run artifacts and chat attachments; its artifacts folder is the caller's. GitHub repo and cache clone are kept.
    /// Blocks up to [`RUN_ARTIFACTS_WAIT`] while a submission or orphan scan holds the artifacts lock.
    /// `native_purge` runs under the native-deletion lock after run-artifact cleanup, just before the rows go.
    pub fn delete_local_project_with(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        self.while_deleting("project", || {
            self.delete_local_project_locked(id, native_purge)
        })
    }

    fn delete_local_project_locked(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        let _native_deletion = native_purge
            .is_some()
            .then(|| self.lock_native_deletion())
            .transpose()?;
        // Keep rows on filesystem errors so deletion can be retried with the same handles.
        self.cleanup_deleted_run_artifacts(&self.list_runs_by_project(id)?, "project")?;
        if let Some(purge) = native_purge {
            purge()?;
        }
        // A deferred read-to-write upgrade can skip SQLite's busy timeout.
        let tx = self.begin_immediate()?;
        let attachments = self
            .chat_attachment_names_where(
                "m.session_id IN (SELECT id FROM chat_sessions WHERE project_id = ?1)",
                [id],
            )
            .unwrap_or_default();
        tx.execute(
            "DELETE FROM overleaf_links WHERE project_id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_queued_messages WHERE session_id IN
               (SELECT id FROM chat_sessions WHERE project_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_turns WHERE session_id IN
               (SELECT id FROM chat_sessions WHERE project_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_messages WHERE session_id IN
               (SELECT id FROM chat_sessions WHERE project_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_sessions WHERE project_id = ?1",
            params![id],
        )?;
        queue_remote_cleanups(&tx, "project_id", id, true)?;
        tx.execute("DELETE FROM runs WHERE project_id = ?1", params![id])?;
        tx.execute(
            "DELETE FROM local_experiments WHERE project_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM local_projects WHERE id = ?1", params![id])?;
        tx.commit()?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    /// A scratch project becomes a project at its new folder, created as of now,
    /// in one write so a failure leaves the record as it was.
    pub fn promote_local_project(&self, p: &LocalProject) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET name = ?2, repo_path = ?3, created_at = ?4, updated_at = ?5,
                    proposal_id = ?6
             WHERE id = ?1",
            params![
                p.id,
                p.name,
                p.repo_path,
                p.created_at,
                p.updated_at,
                p.proposal
            ],
        )?;
        if changed == 0 {
            return Err(anyhow!("Project {} was not found.", p.id));
        }
        Ok(())
    }

    /// Bump updated_at only — records a visit for the recency sort and fires
    /// the SSE project.updated diff.
    pub fn touch_local_project(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE local_projects SET updated_at = ?2 WHERE id = ?1",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    /// The user's edits; `None` leaves a field as it is, `Some(None)` clears it.
    /// Each writer names only the columns it changes, so one holding an older
    /// read cannot revert another's write, such as a promotion's new folder.
    pub fn edit_local_project(
        &self,
        id: &str,
        name: Option<&str>,
        run_command: Option<Option<&str>>,
        icon: Option<Option<&serde_json::Value>>,
    ) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET name = COALESCE(?2, name),
                    run_command = CASE WHEN ?3 THEN ?4 ELSE run_command END,
                    icon_json = CASE WHEN ?5 THEN ?6 ELSE icon_json END,
                    updated_at = ?7
             WHERE id = ?1",
            params![
                id,
                name,
                run_command.is_some(),
                run_command.flatten(),
                icon.is_some(),
                icon.flatten().map(|icon| icon.to_string()),
                now_ms(),
            ],
        )?;
        project_found(id, changed)
    }

    pub fn set_project_baseline_branch(&self, id: &str, branch: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET baseline_branch = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, branch, now_ms()],
        )?;
        project_found(id, changed)
    }

    /// A project gets a new GitHub repository with syncing off until its first push lands.
    pub fn set_project_github_repository(&self, id: &str, owner: &str, repo: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET github_owner = ?2, github_repo = ?3,
                    github_sync_enabled = 0, updated_at = ?4
             WHERE id = ?1",
            params![id, owner, repo, now_ms()],
        )?;
        project_found(id, changed)
    }

    pub fn set_project_github_sync(&self, id: &str, enabled: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET github_sync_enabled = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, enabled, now_ms()],
        )?;
        project_found(id, changed)
    }

    /// A child takes a snapshot of its parent's run view, as it does of the run command; a later
    /// edit to the parent leaves it as it was.
    pub fn create_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO local_experiments ({EXPERIMENT_COLS}, run_monitor_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                         (SELECT run_monitor_json FROM local_experiments WHERE id = ?3))"
            ),
            params![
                e.id,
                e.project_id,
                e.parent_experiment_id,
                e.slug,
                e.branch_name,
                e.title,
                e.description,
                e.run_command,
                e.agent_status,
                e.created_at,
                e.updated_at,
                e.chat_session_id,
                e.archived,
            ],
        )?;
        Ok(())
    }

    pub fn get_local_experiment(&self, id: &str) -> Result<Option<LocalExperiment>> {
        let e = self
            .conn
            .query_row(
                &format!("SELECT {EXPERIMENT_COLS} FROM local_experiments WHERE id = ?1"),
                params![id],
                LocalExperiment::from_row,
            )
            .optional()?;
        Ok(e)
    }

    pub fn list_experiments_by_project(&self, project_id: &str) -> Result<Vec<LocalExperiment>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EXPERIMENT_COLS} FROM local_experiments WHERE project_id = ?1 ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map(params![project_id], LocalExperiment::from_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_experiments_by_chat_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionExperiment>> {
        let mut stmt = self.conn.prepare(&format!(
            "WITH related AS (
                 SELECT id AS related_id FROM local_experiments WHERE chat_session_id = ?1
                 UNION SELECT experiment_id FROM runs WHERE chat_session_id = ?1
                 UNION SELECT runs.experiment_id FROM chat_run_wakeups w
                       JOIN runs ON runs.id = w.run_id WHERE w.chat_session_id = ?1
                 UNION SELECT runs.experiment_id FROM run_subscriptions s
                       JOIN runs ON runs.id = s.run_id WHERE s.chat_session_id = ?1
             ), headline AS (
                 SELECT experiment_id AS current_experiment_id, id AS current_run_id, status AS current_status,
                        created_at AS current_created_at, ended_at AS current_ended_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY experiment_id
                            ORDER BY status IN ('submitting', 'starting', 'running') DESC, created_at DESC, id DESC
                        ) AS current_rank
                 FROM runs WHERE experiment_id IN (SELECT related_id FROM related)
             )
             SELECT {EXPERIMENT_COLS}, project_name, current_run_id
             FROM local_experiments e
             JOIN related ON related_id = e.id
             JOIN (SELECT id AS owner_id, name AS project_name FROM local_projects)
                  ON owner_id = e.project_id
             LEFT JOIN headline ON current_experiment_id = e.id AND current_rank = 1
             ORDER BY COALESCE(current_status IN ('submitting', 'starting', 'running'), 0) DESC,
                      e.archived ASC,
                      COALESCE(current_ended_at, current_created_at, e.created_at) DESC,
                      e.id ASC"
        ))?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok((
                LocalExperiment::from_row(row)?,
                row.get::<_, String>(13)?,
                row.get::<_, Option<String>>(14)?,
            ))
        })?;
        let rows = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(experiment, project_name, run_id)| {
                let current_run = run_id.map(|id| self.get_run(&id)).transpose()?.flatten();
                Ok(SessionExperiment {
                    experiment,
                    project_name,
                    current_run,
                })
            })
            .collect()
    }

    /// Full-row update by id (title / description / run_command / agent_status).
    ///
    /// `chat_session_id` is deliberately omitted: session ownership is stamped
    /// once at creation and is immutable thereafter. The parent changes only
    /// through `set_experiment_parent`, so a stale row cannot undo a move.
    pub fn update_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        self.conn.execute(
            "UPDATE local_experiments SET slug = ?2, branch_name = ?3,
                    title = ?4, description = ?5, run_command = ?6, agent_status = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                e.id, e.slug, e.branch_name,
                e.title, e.description, e.run_command, e.agent_status, now_ms(),
            ],
        )?;
        Ok(())
    }

    pub fn set_experiment_parent(&self, id: &str, parent: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE local_experiments SET parent_experiment_id = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
            params![id, parent, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_experiments_archived(
        &mut self,
        ids: &[String],
        archived: bool,
    ) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut changed = Vec::new();
        for id in ids {
            let rows = tx.execute(
                "UPDATE local_experiments SET archived = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1 AND archived != ?2",
                params![id, archived, now_ms()],
            )?;
            if rows > 0 {
                changed.push(id.clone());
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Project totals include archived sessions so the agent count reflects
    /// every agent that has worked on the project, not only the visible rail.
    pub fn list_project_activity_summaries(&self) -> Result<Vec<ProjectActivitySummary>> {
        let mut stmt = self.conn.prepare(
            &format!(
                "WITH agent_counts AS (
                 SELECT project_id, COUNT(*) AS total_agents
                 FROM chat_sessions
                 WHERE {TOP_LEVEL_CHATS}
                 GROUP BY project_id
             ),
             experiment_counts AS (
                 SELECT project_id, COUNT(*) AS total_experiments
                 FROM local_experiments
                 GROUP BY project_id
             ),
             running_experiment_counts AS (
                 SELECT runs.project_id, COUNT(DISTINCT runs.experiment_id) AS running_experiments
                 FROM runs
                 JOIN local_experiments
                   ON local_experiments.id = runs.experiment_id
                  AND local_experiments.project_id = runs.project_id
                 WHERE runs.status IN ('starting', 'running')
                 GROUP BY runs.project_id
             ),
             latest_messages AS (
                 SELECT chat_sessions.project_id, MAX(chat_messages.created_at) AS last_message_at
                 FROM chat_messages
                 JOIN chat_sessions ON chat_sessions.id = chat_messages.session_id
                 WHERE chat_messages.role IN ('user', 'assistant')
                 GROUP BY chat_sessions.project_id
             )
             , latest_activity AS (
                 SELECT project_id, MAX(updated_at) AS last_activity_at FROM (
                     SELECT id AS project_id, updated_at FROM local_projects
                     UNION ALL SELECT project_id, updated_at FROM chat_sessions
                     UNION ALL SELECT project_id, updated_at FROM local_experiments
                     UNION ALL SELECT project_id, updated_at FROM runs
                     UNION ALL
                     SELECT chat_sessions.project_id, chat_messages.created_at
                     FROM chat_messages JOIN chat_sessions ON chat_sessions.id = chat_messages.session_id
                 ) GROUP BY project_id
             )
             SELECT local_projects.id,
                    COALESCE(agent_counts.total_agents, 0),
                    COALESCE(running_experiment_counts.running_experiments, 0),
                    COALESCE(experiment_counts.total_experiments, 0),
                    latest_messages.last_message_at,
                    latest_activity.last_activity_at
             FROM local_projects
             LEFT JOIN agent_counts ON agent_counts.project_id = local_projects.id
             LEFT JOIN experiment_counts ON experiment_counts.project_id = local_projects.id
             LEFT JOIN running_experiment_counts
               ON running_experiment_counts.project_id = local_projects.id
             LEFT JOIN latest_messages ON latest_messages.project_id = local_projects.id
             JOIN latest_activity ON latest_activity.project_id = local_projects.id"
            ),
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ProjectActivitySummary {
                project_id: row.get(0)?,
                total_agents: row.get::<_, i64>(1)? as usize,
                running_experiments: row.get::<_, i64>(2)? as usize,
                total_experiments: row.get::<_, i64>(3)? as usize,
                last_message_at: row.get(4)?,
                last_activity_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Records a move of `project_id`'s files before it touches any, so a start
    /// after a crash can finish or undo it.
    /// Returns `false`, recording nothing, when the request was cancelled or replaced.
    pub fn begin_project_move(
        &self,
        project_id: &str,
        state_json: &str,
        session_id: &str,
        requested_at: i64,
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        let unfinished: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_moves_in_flight WHERE project_id = ?1)",
            params![project_id],
            |row| row.get(0),
        )?;
        if unfinished {
            return Err(anyhow!(
                "An earlier move of this project didn't finish. Restart OpenResearch to finish or undo it, then try again."
            ));
        }
        let taken = tx.execute(
            "DELETE FROM chat_project_moves WHERE session_id = ?1 AND requested_at = ?2",
            params![session_id, requested_at],
        )?;
        if taken == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO project_moves_in_flight (project_id, state_json) VALUES (?1, ?2)",
            params![project_id, state_json],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn end_project_move(&self, project_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM project_moves_in_flight WHERE project_id = ?1",
            params![project_id],
        )?;
        Ok(())
    }

    /// Each move still recorded, as its project id and state.
    pub fn project_moves_in_flight(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT project_id, state_json FROM project_moves_in_flight")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// A new project the user asked a chat to move into once it is idle.
    pub fn set_chat_project_move(
        &self,
        session_id: &str,
        name: &str,
        path: &str,
        proposal: Option<&str>,
        scratch: Option<bool>,
    ) -> Result<i64> {
        // Distinct for every request, even two in one millisecond, so the time names one request.
        use std::sync::atomic::{AtomicI64, Ordering};
        static LAST: AtomicI64 = AtomicI64::new(0);
        let requested_at = loop {
            let last = LAST.load(Ordering::SeqCst);
            let next = now_ms().max(last + 1);
            if LAST
                .compare_exchange(last, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break next;
            }
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO chat_project_moves (session_id, name, path, requested_at, proposal_id, scratch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![session_id, name, path, requested_at, proposal, scratch],
        )?;
        Ok(requested_at)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT name, path, {} FROM chat_project_moves WHERE session_id = ?1",
                    self.project_move_cols()?
                ),
                params![session_id],
                ChatProjectMove::from_row,
            )
            .optional()?)
    }

    fn project_move_cols(&self) -> Result<&'static str> {
        Ok(if self.has_column("chat_project_moves", "scratch")? {
            "proposal_id, requested_at, scratch"
        } else {
            "NULL, requested_at, NULL"
        })
    }

    pub fn chat_project_move_sessions(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT session_id FROM chat_project_moves")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Removes the waiting move, or only the one requested at `requested_at`,
    /// returning it: whoever takes it owns it.
    pub fn take_chat_project_move(
        &self,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<Option<ChatProjectMove>> {
        let mut stmt = self.conn.prepare(
            "DELETE FROM chat_project_moves WHERE session_id = ?1 AND (?2 IS NULL OR requested_at = ?2)
             RETURNING name, path, proposal_id, requested_at, scratch",
        )?;
        // Stepped to the end, so the delete has committed before the row is returned.
        let rows = stmt
            .query_map(params![session_id, requested_at], ChatProjectMove::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().next())
    }

    /// Creates `p` and moves chats, with their transcripts, into it at once.
    pub fn create_local_project_for_chats(
        &self,
        p: &LocalProject,
        session_ids: &[String],
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        insert_local_project(&tx, p)?;
        for id in session_ids {
            tx.execute(
                "UPDATE chat_sessions SET project_id = ?2 WHERE id = ?1",
                params![id, p.id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The Overleaf project a `.tex` in this project pushes to, if one is linked.
    pub fn overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<Option<OverleafLink>> {
        Ok(self
            .conn
            .query_row(
                "SELECT overleaf_project_id, host, head, baseline, root FROM overleaf_links
                 WHERE project_id = ?1 AND tex_path = ?2",
                params![project_id, tex_path],
                |row| {
                    let baseline: String = row.get(3)?;
                    Ok(OverleafLink {
                        overleaf_project_id: row.get(0)?,
                        host: row.get(1)?,
                        head: row.get(2)?,
                        root: row.get(4)?,
                        // A baseline that will not parse is one we cannot trust
                        // to say who changed what; empty makes the next sync
                        // treat every difference as a conflict rather than
                        // guess a direction.
                        baseline: serde_json::from_str(&baseline).unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    pub fn set_overleaf_link(
        &self,
        project_id: &str,
        tex_path: &str,
        link: &OverleafLink,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO overleaf_links
               (project_id, tex_path, overleaf_project_id, host, head, baseline, root)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(project_id, tex_path) DO UPDATE SET
               overleaf_project_id = excluded.overleaf_project_id,
               host = excluded.host,
               head = excluded.head,
               baseline = excluded.baseline,
               root = excluded.root",
            params![
                project_id,
                tex_path,
                link.overleaf_project_id,
                link.host,
                link.head,
                serde_json::to_string(&link.baseline)?,
                link.root
            ],
        )?;
        Ok(())
    }

    pub fn clear_overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM overleaf_links WHERE project_id = ?1 AND tex_path = ?2",
            params![project_id, tex_path],
        )?;
        Ok(())
    }
}
