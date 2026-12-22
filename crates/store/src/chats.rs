use std::time::Duration;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use serde::{Deserialize, Serialize};

use super::artifacts::ORPHAN_PASS_BUDGET;
use super::rows::{Exists, IdRow};
use super::{schema, Store, StoredAgentSelection, StoredChatMessage, LEGACY_STORE_FILE};
use system::error::{anyhow, Context, Result};
use system::now_ms;

#[derive(
    Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, Queryable, Selectable, Insertable,
)]
#[diesel(table_name = schema::research_branches)]
#[serde(rename_all = "camelCase")]
pub struct ResearchBranch {
    pub session_id: String,
    pub parent_id: String,
    pub message_id: String,
    pub experiment_id: String,
    pub base_commit: String,
    pub full_history: bool,
}

impl Store {
    pub fn research_branch(&self, id: &str) -> Result<Option<ResearchBranch>> {
        Ok(schema::research_branches::table
            .find(id)
            .select(ResearchBranch::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn save_research_branch(&self, branch: &ResearchBranch) -> Result<()> {
        diesel::insert_into(schema::research_branches::table)
            .values(branch)
            .execute(&mut *self.conn())?;
        Ok(())
    }
}

pub const CHAT_ATTACHMENTS_DIR: &str = "chat-attachments";

const CHAT_ATTACHMENT_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

const NATIVE_SESSION_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Queryable, QueryableByName, Selectable)]
#[diesel(table_name = schema::chat_sessions, check_for_backend(diesel::sqlite::Sqlite))]
pub struct StoredChatSession {
    pub profile_id: Option<String>,
    pub id: String,
    pub project_id: String,
    pub harness: String,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub title: Option<String>,
    pub title_source: Option<String>,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    /// Codex must send one `collaborationMode: default` after leaving Plan;
    /// persisted so a restart cannot strand the native thread in Plan.
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub archived: bool,
    pub context_usage_json: Option<serde_json::Value>,
    pub bootstrap_context: Option<String>,
    pub goal: Option<String>,
    pub active_leaf_id: Option<String>,
    pub side_parent_session_id: Option<String>,
    pub side_parent_leaf_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub(super) const TOP_LEVEL_CHATS: &str = "side_parent_session_id IS NULL
     AND delegate_parent_id IS NULL
     AND id NOT IN (SELECT session_id FROM swarm_members)
     AND id NOT IN (SELECT companion_session_id FROM swarms WHERE companion_session_id IS NOT NULL)";

/// Finds open cards through `idx_chat_messages_prompts` first, so the branch walk runs only for a
/// chat that has one; the `instr` must match the index's condition for the index to apply.
const AWAITING_INPUT_SQL: &str = "WITH RECURSIVE open_cards(id) AS (
        SELECT m.id FROM chat_messages m, json_each(m.parts_json) p
        WHERE m.session_id = ?1 AND instr(m.parts_json, 'prompt') > 0
          AND json_extract(p.value, '$.type') = 'prompt'
          AND COALESCE(json_extract(p.value, '$.prompt.resolved'), 0) = 0
          AND CASE WHEN json_extract(p.value, '$.prompt.nativeId') IS NOT NULL
            THEN ?2
            ELSE json_extract(p.value, '$.prompt.kind') = 'question'
          END
     ),
     active(id, parent_id) AS (
        SELECT m.id, m.parent_id FROM chat_messages m
        JOIN chat_sessions s ON s.active_leaf_id = m.id AND s.id = m.session_id
        WHERE s.id = ?1 AND EXISTS (SELECT 1 FROM open_cards)
        UNION ALL
        SELECT m.id, m.parent_id FROM chat_messages m
        JOIN active a ON a.parent_id = m.id WHERE m.session_id = ?1
     )
     SELECT EXISTS (SELECT 1 FROM active WHERE id IN open_cards) AS found";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProjectMove {
    pub name: String,
    pub path: String,
    pub proposal: Option<String>,
    pub requested_at: i64,
    pub scratch: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    pub depth: u32,
    pub parent: Option<String>,
    pub may_delegate: bool,
}

impl Store {
    pub fn chat_lit_sources(&self, id: &str) -> Result<Option<Vec<String>>> {
        use schema::chat_sessions;
        let json: Option<serde_json::Value> = chat_sessions::table
            .find(id)
            .select(chat_sessions::lit_sources_json)
            .first(&mut *self.conn())
            .optional()?
            .flatten();
        json.map(|json| {
            serde_json::from_value(json).with_context(|| {
                format!("The literature sources saved for chat {id} are unreadable.")
            })
        })
        .transpose()
    }

    pub fn set_chat_lit_sources(&self, id: &str, disabled: Option<&[String]>) -> Result<bool> {
        use schema::chat_sessions;
        let json = disabled.map(serde_json::to_value).transpose()?;
        Ok(diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::lit_sources_json.eq(json))
            .execute(&mut *self.conn())?
            > 0)
    }

    pub fn create_chat_session(&self, s: &StoredChatSession) -> Result<()> {
        use schema::chat_sessions as c;
        let acp_state = self.acp_launch_for_session(s)?;
        let tx = self.begin_immediate()?;
        diesel::insert_into(c::table)
            .values((
                c::id.eq(&s.id),
                c::project_id.eq(&s.project_id),
                c::harness.eq(&s.harness),
                c::native_session_id.eq(&s.native_session_id),
                c::title.eq(&s.title),
                c::title_source.eq(&s.title_source),
                c::model.eq(&s.model),
                c::service_tier.eq(&s.service_tier),
                c::permission_mode.eq(&s.permission_mode),
                c::plan_mode.eq(s.plan_mode),
                c::plan_reset_pending.eq(s.plan_reset_pending),
                c::reasoning_level.eq(&s.reasoning_level),
                c::archived.eq(s.archived),
                c::bootstrap_context.eq(&s.bootstrap_context),
                c::active_leaf_id.eq(&s.active_leaf_id),
                c::created_at.eq(s.created_at),
                c::updated_at.eq(s.updated_at),
                c::side_parent_session_id.eq(&s.side_parent_session_id),
                c::side_parent_leaf_id.eq(&s.side_parent_leaf_id),
                c::profile_id.eq(&s.profile_id),
            ))
            .execute(&mut *self.conn())?;
        if let Some(state) = acp_state {
            self.save_acp_session_state(&s.id, &state)?;
        }
        tx.commit()
    }

    fn update_chat_session<'a, V>(&self, id: &'a str, changes: V) -> Result<()>
    where
        V: AsChangeset<Target = schema::chat_sessions::table>,
        diesel::dsl::Update<diesel::dsl::Find<schema::chat_sessions::table, &'a str>, V>:
            diesel::query_builder::AsQuery
                + diesel::query_dsl::methods::ExecuteDsl<SqliteConnection>,
    {
        diesel::update(schema::chat_sessions::table.find(id))
            .set(changes)
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .find(id)
            .select(StoredChatSession::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn get_sidebar_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions WHERE id = ?1 AND {TOP_LEVEL_CHATS}"
        ))
        .bind::<Text, _>(id)
        .get_result::<StoredChatSession>(&mut *self.conn())
        .optional()?)
    }

    pub fn chat_session_awaiting_input(&self, session_id: &str, busy: bool) -> Result<bool> {
        Ok(diesel::sql_query(AWAITING_INPUT_SQL)
            .bind::<Text, _>(session_id)
            .bind::<Bool, _>(busy)
            .get_result::<Exists>(&mut *self.conn())?
            .found)
    }

    pub fn list_chat_sessions_by_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::project_id.eq(project_id))
            .order(chat_sessions::updated_at.desc())
            .select(StoredChatSession::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn chat_session_ids_for_agent(
        &self,
        harness: &str,
        executable: &str,
    ) -> Result<Vec<String>> {
        Ok(diesel::sql_query(
            "SELECT id FROM chat_sessions
             WHERE harness IN (?1, ?2)
                OR (harness LIKE 'acp:%' AND json_extract(acp_launch, '$.executable') = ?2)",
        )
        .bind::<Text, _>(harness)
        .bind::<Text, _>(executable)
        .load::<IdRow>(&mut *self.conn())?
        .into_iter()
        .map(|row| row.id)
        .collect())
    }

    pub fn list_all_chat_sessions(&self) -> Result<Vec<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions WHERE {TOP_LEVEL_CHATS}
             ORDER BY updated_at DESC LIMIT 500"
        ))
        .load::<StoredChatSession>(&mut *self.conn())?)
    }

    pub fn list_sidebar_chat_sessions(
        &self,
        archived: Option<bool>,
        before: Option<(i64, &str)>,
    ) -> Result<Vec<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (?2 IS NULL OR updated_at < ?2 OR (updated_at = ?2 AND id < ?3))
             ORDER BY updated_at DESC, id DESC LIMIT 51"
        ))
        .bind::<Nullable<Bool>, _>(archived)
        .bind::<Nullable<BigInt>, _>(before.map(|cursor| cursor.0))
        .bind::<Nullable<Text>, _>(before.map(|cursor| cursor.1))
        .load::<StoredChatSession>(&mut *self.conn())?)
    }

    pub fn count_sidebar_chat_sessions(&self, archived: Option<bool>) -> Result<i64> {
        use schema::chat_sessions as c;
        let mut query = c::table
            .filter(diesel::dsl::sql::<Bool>(TOP_LEVEL_CHATS))
            .count()
            .into_boxed();
        if let Some(archived) = archived {
            query = query.filter(c::archived.eq(archived));
        }
        Ok(query.get_result(&mut *self.conn())?)
    }

    pub fn sidebar_chat_sessions_at_work(
        &self,
        archived: Option<bool>,
        live: &[&str],
    ) -> Result<Vec<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (id IN (
                 SELECT chat_session_id FROM runs
                 WHERE status IN ('submitting', 'starting', 'running')
                 UNION SELECT s.chat_session_id FROM chat_runs s
                 JOIN runs r ON r.id = s.run_id
                 WHERE s.subscribed_at IS NOT NULL
                   AND r.status IN ('submitting', 'starting', 'running')
                 UNION SELECT session_id FROM swarms
                 WHERE status = 'running'
               ) OR id IN (SELECT value FROM json_each(?2)))
             ORDER BY updated_at DESC, id DESC"
        ))
        .bind::<Nullable<Bool>, _>(archived)
        .bind::<Text, _>(serde_json::to_string(live)?)
        .load::<StoredChatSession>(&mut *self.conn())?)
    }

    pub fn side_chats_of(&self, parent_id: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::side_parent_session_id.eq(parent_id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        Ok(diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT parent.id, chain.depth + 1 FROM chain
                 JOIN chat_sessions side ON side.id = chain.id
                 JOIN chat_sessions parent ON parent.id = side.side_parent_session_id
             )
             SELECT id FROM chain ORDER BY depth DESC LIMIT 1",
        )
        .bind::<Text, _>(id)
        .get_result::<IdRow>(&mut *self.conn())?
        .id)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .select((chat_sessions::id, chat_sessions::project_id))
            .load(&mut *self.conn())?)
    }

    pub fn chat_agents_used(&self) -> Result<Vec<(String, Option<String>)>> {
        #[derive(QueryableByName)]
        struct AgentUsed {
            #[diesel(sql_type = Text)]
            harness: String,
            #[diesel(sql_type = Nullable<Text>)]
            profile_id: Option<String>,
        }
        Ok(diesel::sql_query(
            "SELECT harness, profile_id FROM chat_sessions AS s
             WHERE native_session_id IS NOT NULL
                OR EXISTS (SELECT 1 FROM chat_turns WHERE session_id = s.id)
             UNION
             SELECT m.native_harness, NULL FROM chat_messages AS m
             JOIN chat_sessions AS s ON s.id = m.session_id
             WHERE m.native_harness IS NOT NULL AND m.native_harness != s.harness",
        )
        .load::<AgentUsed>(&mut *self.conn())?
        .into_iter()
        .map(|agent| (agent.harness, agent.profile_id))
        .collect())
    }

    pub fn lock_native_deletion(&self) -> Result<system::file_lock::FileLock> {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(
                self.data_dir
                    .join(LEGACY_STORE_FILE)
                    .with_extension("native-deletion.lock"),
            )?;
        lock.try_lock().map_err(|error| {
            anyhow!(
                "Could not lock native chat deletion; retry when other deletions finish: {error}"
            )
        })?;
        Ok(system::file_lock::FileLock::new(lock))
    }

    pub fn native_sessions_for_deletion(
        &self,
        chat_ids: &[String],
        harnesses: &[&str],
    ) -> Result<(
        std::collections::BTreeSet<String>,
        std::collections::BTreeSet<String>,
    )> {
        #[derive(QueryableByName)]
        struct NativeRef {
            #[diesel(sql_type = Text)]
            native_id: String,
            #[diesel(sql_type = Bool)]
            belongs_to_chat: bool,
            #[diesel(sql_type = Bool)]
            shared: bool,
        }
        let refs = diesel::sql_query(
            "WITH refs AS (
                SELECT id AS chat_id, native_session_id AS native_id FROM chat_sessions
                WHERE harness IN (SELECT value FROM json_each(?2))
                UNION
                SELECT s.id, m.base_native_session_id FROM chat_sessions s JOIN chat_messages m
                ON m.session_id = s.id WHERE COALESCE(m.native_harness, s.harness) IN (SELECT value FROM json_each(?2))
                UNION
                SELECT s.id, m.result_native_session_id FROM chat_sessions s JOIN chat_messages m
                ON m.session_id = s.id WHERE COALESCE(m.native_harness, s.harness) IN (SELECT value FROM json_each(?2))
             )
             SELECT native_id,
                 MAX(chat_id IN (SELECT value FROM json_each(?1))) AS belongs_to_chat,
                 MAX(chat_id NOT IN (SELECT value FROM json_each(?1))) AS shared FROM refs
             WHERE native_id IS NOT NULL GROUP BY native_id",
        )
        .bind::<Text, _>(serde_json::to_string(chat_ids)?)
        .bind::<Text, _>(serde_json::to_string(harnesses)?)
        .load::<NativeRef>(&mut *self.conn())?;
        let mut deleting = std::collections::BTreeSet::new();
        let mut retained = std::collections::BTreeSet::new();
        for NativeRef {
            native_id,
            belongs_to_chat,
            shared,
        } in refs
        {
            if shared {
                retained.insert(native_id);
            } else if belongs_to_chat {
                deleting.insert(native_id);
            }
        }
        Ok((deleting, retained))
    }

    pub fn delete_chat_session(&self, id: &str) -> Result<()> {
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        let has_children = diesel::select(diesel::dsl::exists(
            chat_sessions::table.filter(chat_sessions::side_parent_session_id.eq(id)),
        ))
        .get_result::<bool>(&mut *self.conn())?;
        if has_children {
            return Err(anyhow!("delete side chats before deleting their parent"));
        }
        let attachments = self
            .chat_attachment_names_where("session_id = ?1", Some(id))
            .unwrap_or_default();
        diesel::delete(chat_sessions::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        self.drop_chat_turn_leases(&[id.to_owned()])?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    pub(super) fn chat_attachment_names_where(
        &self,
        filter: &'static str,
        id: Option<&str>,
    ) -> Result<std::collections::HashSet<String>> {
        let mut query = diesel::sql_query(format!(
            "SELECT DISTINCT json_extract(p.value, '$.text') AS id
             FROM chat_messages, json_each(chat_messages.parts_json) p
             WHERE chat_messages.role = 'user' AND json_extract(p.value, '$.type') = 'image'
               AND json_extract(p.value, '$.text') IS NOT NULL AND {filter}
             UNION
             SELECT DISTINCT json_extract(a.value, '$.fileName') AS id
             FROM chat_queued_messages, json_each(chat_queued_messages.payload_json, '$.attachments') a
             WHERE json_extract(a.value, '$.fileName') IS NOT NULL AND {filter}"
        ))
        .into_boxed();
        if let Some(id) = id {
            query = query.bind::<Text, _>(id);
        }
        Ok(query
            .load::<IdRow>(&mut *self.conn())?
            .into_iter()
            .map(|attachment| attachment.id)
            .collect())
    }

    pub(super) fn remove_unreferenced_chat_attachments(
        &self,
        names: std::collections::HashSet<String>,
    ) {
        if names.is_empty() {
            return;
        }
        let Ok(Some(_move_hold)) = self.hold_off_data_dir_move() else {
            return;
        };
        let Ok(referenced) = self.chat_attachment_names_where("1", None) else {
            return;
        };
        let Ok(hooks) = super::hooks::hooks() else {
            return;
        };
        let dir = self.data_dir.join(CHAT_ATTACHMENTS_DIR);
        for name in names.difference(&referenced) {
            if let Some(path) = hooks.chat_attachment_path(&dir, name) {
                remove_attachment(&dir, name, &path);
            }
        }
    }

    pub fn cleanup_orphaned_chat_attachments(&self) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        let hooks = super::hooks::hooks()?;
        let dir = self.data_dir.join(CHAT_ATTACHMENTS_DIR);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let mut started = None;
        let mut referenced = None;
        for (name, path) in entries.flatten().flat_map(attachment_files) {
            let settled = std::fs::symlink_metadata(&path).ok().filter(|metadata| {
                metadata.is_file()
                    && metadata
                        .modified()
                        .is_ok_and(|at| at.elapsed().unwrap_or_default() >= CHAT_ATTACHMENT_SETTLE)
            });
            if settled.is_some()
                && name.starts_with(".upload-")
                && name.ends_with(".tmp")
                && !name.contains('/')
            {
                let started = *started.get_or_insert_with(std::time::Instant::now);
                let _ = std::fs::remove_file(&path);
                if started.elapsed() >= ORPHAN_PASS_BUDGET {
                    return Ok(true);
                }
                continue;
            }
            let Some(attachment) = hooks
                .chat_attachment_path(&dir, &name)
                .filter(|_| settled.is_some())
            else {
                continue;
            };
            let referenced = match &mut referenced {
                Some(referenced) => referenced,
                None => referenced.insert(self.chat_attachment_names_where("1", None)?),
            };
            if referenced.contains(&name) {
                continue;
            }
            let started = *started.get_or_insert_with(std::time::Instant::now);
            remove_attachment(&dir, &name, &attachment);
            if started.elapsed() >= ORPHAN_PASS_BUDGET {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn cleanup_orphaned_native_sessions(&self) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        super::hooks::hooks()?.sweep_native_sessions(
            &self.data_dir.join("agents"),
            self.native_ids_outside(&[])?,
            NATIVE_SESSION_SETTLE,
            ORPHAN_PASS_BUDGET,
        )
    }

    pub fn native_ids_outside(
        &self,
        chat_ids: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        let ids = diesel::sql_query(
            "SELECT native_session_id AS id FROM chat_sessions
             WHERE native_session_id IS NOT NULL AND id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT base_native_session_id FROM chat_messages
             WHERE base_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT result_native_session_id FROM chat_messages
             WHERE result_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))",
        )
        .bind::<Text, _>(serde_json::to_string(chat_ids)?)
        .load::<IdRow>(&mut *self.conn())?;
        Ok(ids.into_iter().map(|row| row.id).collect())
    }

    pub fn set_chat_session_native_id(&self, id: &str, native_id: Option<&str>) -> Result<()> {
        self.set_chat_session_native_fork(id, native_id, None)
    }

    pub fn set_chat_session_native_fork(
        &self,
        id: &str,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (
                c::native_session_id.eq(native_id),
                c::native_fork_at.eq(fork_at),
                c::updated_at.eq(now_ms()),
            ),
        )
    }

    pub fn switch_chat_agent(
        &self,
        id: &str,
        agent: &StoredAgentSelection,
        native_id: Option<&str>,
        fork_at: Option<&str>,
        marker: &StoredChatMessage,
        plan_mode: bool,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "UPDATE chat_messages SET native_harness = (SELECT harness FROM chat_sessions WHERE id = ?1)
             WHERE session_id = ?1 AND native_harness IS NULL
               AND (role = 'user' OR base_native_session_id IS NOT NULL OR result_native_session_id IS NOT NULL)",
        )
        .bind::<Text, _>(id)
        .execute(&mut *self.conn())?;
        self.upsert_chat_message(marker)?;
        self.update_chat_session(
            id,
            (
                c::harness.eq(&agent.harness),
                c::model.eq(agent.model.as_deref()),
                c::service_tier.eq(agent.service_tier.as_deref()),
                c::permission_mode.eq(agent.permission_mode.as_deref()),
                c::reasoning_level.eq(agent.reasoning_level.as_deref()),
                c::native_session_id.eq(native_id),
                c::context_usage_json.eq(None::<serde_json::Value>),
                c::active_leaf_id.eq(&marker.id),
                c::plan_mode.eq(plan_mode),
                c::plan_reset_pending
                    .eq(agent.harness == "codex" && native_id.is_some() && !plan_mode),
                c::updated_at.eq(now_ms()),
                c::native_fork_at.eq(fork_at),
                c::profile_id.eq(agent.profile.as_deref()),
            ),
        )?;
        tx.commit()
    }

    pub fn set_chat_session_active_leaf(&self, id: &str, leaf_id: Option<&str>) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::active_leaf_id.eq(leaf_id))
    }

    pub fn set_chat_session_model(&self, id: &str, model: Option<&str>) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(id, (c::model.eq(model), c::updated_at.eq(now_ms())))
    }

    pub fn set_chat_session_service_tier(&self, id: &str, tier: Option<&str>) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(id, (c::service_tier.eq(tier), c::updated_at.eq(now_ms())))
    }

    pub fn set_chat_session_context_usage(
        &self,
        id: &str,
        usage: &serde_json::Value,
    ) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::context_usage_json.eq(usage))
    }

    pub fn chat_session_for_native_id(&self, native_id: &str) -> Result<Option<StoredChatSession>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_sessions WHERE native_session_id = ?1
             OR id IN (SELECT session_id FROM chat_messages
                 WHERE base_native_session_id = ?1 OR result_native_session_id = ?1)
             ORDER BY created_at LIMIT 1",
        )
        .bind::<Text, _>(native_id)
        .get_result::<StoredChatSession>(&mut *self.conn())
        .optional()?)
    }

    pub fn set_chat_session_goal(&self, id: &str, goal: Option<&str>) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(id, (c::goal.eq(goal), c::updated_at.eq(now_ms())))
    }

    pub fn clear_chat_session_context_usage(&self, id: &str) -> Result<()> {
        self.update_chat_session(
            id,
            schema::chat_sessions::context_usage_json.eq(None::<serde_json::Value>),
        )
    }

    pub fn set_chat_session_bootstrap_context(
        &self,
        id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::bootstrap_context.eq(context))
    }

    pub fn set_chat_session_permission_mode(&self, id: &str, mode: &str) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (c::permission_mode.eq(mode), c::updated_at.eq(now_ms())),
        )
    }

    pub fn set_chat_session_plan_state(
        &self,
        id: &str,
        plan_mode: bool,
        reset_pending: bool,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (
                c::plan_mode.eq(plan_mode),
                c::plan_reset_pending.eq(reset_pending),
                c::updated_at.eq(now_ms()),
            ),
        )
    }

    pub fn clear_chat_session_plan_reset(&self, id: &str) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::plan_reset_pending.eq(false))
    }

    pub fn set_chat_session_reasoning_level(&self, id: &str, level: &str) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (c::reasoning_level.eq(level), c::updated_at.eq(now_ms())),
        )
    }

    pub fn set_chat_session_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::archived.eq(archived))
    }

    pub fn set_chat_session_title(&self, id: &str, title: &str, source: &str) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (
                c::title.eq(title),
                c::title_source.eq(source),
                c::updated_at.eq(now_ms()),
            ),
        )
    }

    pub fn set_chat_session_title_if_placeholder(&self, id: &str, title: &str) -> Result<bool> {
        let n = diesel::sql_query(
            "UPDATE chat_sessions SET title = ?2, title_source = 'generated', updated_at = ?3 \
             WHERE id = ?1 AND (title IS NULL OR trim(title) = '' OR title_source = 'fallback')",
        )
        .bind::<Text, _>(id)
        .bind::<Text, _>(title)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(n > 0)
    }

    pub fn suggested_project_name(&self, id: &str) -> Result<Option<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .find(id)
            .select(chat_sessions::suggested_project_name)
            .first::<Option<String>>(&mut *self.conn())
            .optional()?
            .flatten())
    }

    pub fn set_suggested_project_name(&self, id: &str, name: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(
            chat_sessions::table
                .find(id)
                .filter(chat_sessions::suggested_project_name.is_null()),
        )
        .set(chat_sessions::suggested_project_name.eq(name))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn touch_chat_session(&self, id: &str) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::updated_at.eq(now_ms()))
    }

    pub fn set_chat_session_recovery_settings(
        &self,
        id: &str,
        model: Option<&str>,
        service_tier: Option<&str>,
        permission_mode: Option<&str>,
        plan_state: Option<(bool, bool)>,
        reasoning_level: Option<&str>,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (
                c::model.eq(model),
                c::service_tier.eq(service_tier),
                c::permission_mode.eq(permission_mode),
                plan_state
                    .map(|(mode, reset)| (c::plan_mode.eq(mode), c::plan_reset_pending.eq(reset))),
                c::reasoning_level.eq(reasoning_level),
                c::updated_at.eq(now_ms()),
            ),
        )
    }

    pub fn set_chat_project_move(
        &self,
        session_id: &str,
        name: &str,
        path: &str,
        proposal: Option<&str>,
        scratch: Option<bool>,
    ) -> Result<i64> {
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
        self.update_chat_session(
            session_id,
            schema::chat_sessions::project_move.eq(serde_json::to_value(ChatProjectMove {
                name: name.to_string(),
                path: path.to_string(),
                proposal: proposal.map(str::to_string),
                requested_at,
                scratch,
            })?),
        )?;
        Ok(requested_at)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        use schema::chat_sessions;
        chat_sessions::table
            .find(session_id)
            .select(chat_sessions::project_move)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten()
            .map(serde_json::from_value)
            .transpose()
            .context("internal: a chat's pending project move in the store is malformed")
    }

    pub fn chat_project_move_sessions(&self) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::project_move.is_not_null())
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn take_chat_project_move(
        &self,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<Option<ChatProjectMove>> {
        let tx = self.begin_immediate()?;
        let Some(taken) = self
            .chat_project_move(session_id)?
            .filter(|taken| requested_at.is_none_or(|at| at == taken.requested_at))
        else {
            return Ok(None);
        };
        self.update_chat_session(
            session_id,
            schema::chat_sessions::project_move.eq(None::<serde_json::Value>),
        )?;
        tx.commit()?;
        Ok(Some(taken))
    }

    pub fn record_chat_delegate(
        &self,
        child: &str,
        parent: &str,
        may_delegate: bool,
        executor: bool,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_sessions SET delegate_parent_id = ?2, may_delegate = ?3, delegated_at = ?4, experiment_executor = ?5
             WHERE id = ?1 AND delegate_parent_id IS NULL
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)",
        )
        .bind::<Text, _>(child)
        .bind::<Text, _>(parent)
        .bind::<Bool, _>(may_delegate)
        .bind::<BigInt, _>(now_ms())
        .bind::<Bool, _>(executor)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn remove_chat_delegate(&self, id: &str) -> Result<bool> {
        use schema::chat_sessions;
        Ok(diesel::update(
            chat_sessions::table
                .filter(chat_sessions::id.eq(id))
                .filter(chat_sessions::delegate_parent_id.is_not_null()),
        )
        .set((
            chat_sessions::delegate_parent_id.eq(None::<String>),
            chat_sessions::may_delegate.eq(None::<bool>),
            chat_sessions::delegated_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn chat_delegates_of(&self, parent: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::delegate_parent_id.eq(parent))
            .order((chat_sessions::delegated_at, chat_sessions::id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        #[derive(QueryableByName)]
        struct Chain {
            #[diesel(sql_type = BigInt)]
            depth: i64,
            #[diesel(sql_type = Nullable<Text>)]
            parent: Option<String>,
            #[diesel(sql_type = Bool)]
            may_delegate: bool,
        }
        let chain = diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT d.delegate_parent_id, chain.depth + 1 FROM chain
                 JOIN chat_sessions d ON d.id = chain.id AND d.delegate_parent_id IS NOT NULL
             )
             SELECT (SELECT MAX(depth) FROM chain) AS depth, d.delegate_parent_id AS parent,
                    CASE WHEN d.delegate_parent_id IS NULL THEN 1
                         ELSE COALESCE(d.may_delegate, 1) END AS may_delegate
             FROM (SELECT 1) LEFT JOIN chat_sessions d ON d.id = ?1",
        )
        .bind::<Text, _>(id)
        .get_result::<Chain>(&mut *self.conn())?;
        Ok(Delegation {
            depth: u32::try_from(chain.depth)?,
            parent: chain.parent,
            may_delegate: chain.may_delegate,
        })
    }
}

fn remove_attachment(dir: &std::path::Path, file_name: &str, path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    if let Some((folder, _)) = file_name.split_once('/') {
        let _ = std::fs::remove_dir(dir.join(folder));
    }
}

fn attachment_files(entry: std::fs::DirEntry) -> Vec<(String, std::path::PathBuf)> {
    let Ok(name) = entry.file_name().into_string() else {
        return Vec::new();
    };
    if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
        return vec![(name, entry.path())];
    }
    std::fs::read_dir(entry.path())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let file_name = file.file_name().into_string().ok()?;
            Some((format!("{name}/{file_name}"), file.path()))
        })
        .collect()
}
