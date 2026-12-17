use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};
use runs::ORPHAN_PASS_BUDGET;
use std::time::Duration;
use store::top_level_chat;
use store::ChatProjectMove;
use store::StoredChatSession;
use store::{schema, StoredAgentSelection, LEGACY_STORE_FILE};
use system::error::{anyhow, Context, Result};
use system::lease::Leases;
use system::now_ms;
use turns::db::StoredChatMessage;

pub const CHAT_ATTACHMENTS_DIR: &str = "chat-attachments";

const CHAT_ATTACHMENT_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

const NATIVE_SESSION_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy)]
pub enum AttachmentScope<'a> {
    Chat(&'a str),
    Project(&'a str),
    All,
}

fn json_each(value: &serde_json::Value) -> Vec<&serde_json::Value> {
    match value {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(fields) => fields.values().collect(),
        _ => Vec::new(),
    }
}

fn json_text(value: &serde_json::Value, key: &str) -> Option<String> {
    match value.get(key)? {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Bool(flag) => Some(u8::from(*flag).to_string()),
        other => Some(other.to_string()),
    }
}

fn has_open_card(parts: &serde_json::Value, busy: bool) -> bool {
    json_each(parts).into_iter().any(|part| {
        let Some(prompt) = part
            .get("type")
            .filter(|kind| *kind == "prompt")
            .and(part.get("prompt"))
        else {
            return false;
        };
        let resolved = match prompt.get("resolved") {
            None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)) => false,
            Some(serde_json::Value::Number(n)) => n.as_f64() != Some(0.0),
            Some(_) => true,
        };
        if resolved {
            return false;
        }
        match prompt.get("nativeId") {
            Some(id) if !id.is_null() => busy,
            _ => prompt.get("kind").is_some_and(|kind| kind == "question"),
        }
    })
}

impl ChatsDb<'_> {
    pub fn chat_lit_sources(self, id: &str) -> Result<Option<Vec<String>>> {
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

    pub fn set_chat_lit_sources(self, id: &str, disabled: Option<&[String]>) -> Result<bool> {
        use schema::chat_sessions;
        let json = disabled.map(serde_json::to_value).transpose()?;
        Ok(diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::lit_sources_json.eq(json))
            .execute(&mut *self.conn())?
            > 0)
    }

    pub fn create_chat_session(self, s: &StoredChatSession) -> Result<()> {
        use schema::chat_sessions as c;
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
        turns::Turns::start_acp(self.0, s)?;
        tx.commit()
    }

    pub fn get_sidebar_chat_session(self, id: &str) -> Result<Option<StoredChatSession>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .find(id)
            .filter(top_level_chat())
            .select(StoredChatSession::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn chat_session_awaiting_input(self, session_id: &str, busy: bool) -> Result<bool> {
        use schema::{chat_messages as m, chat_sessions as s};
        let candidates: Vec<(String, serde_json::Value)> = m::table
            .filter(m::session_id.eq(session_id))
            .filter(
                store_sql::instr(m::parts_json, store_sql::text_literal("prompt"))
                    .gt(store_sql::integer_literal(0)),
            )
            .select((m::id, m::parts_json))
            .load(&mut *self.conn())?;
        let open: std::collections::HashSet<String> = candidates
            .into_iter()
            .filter(|(_, parts)| has_open_card(parts, busy))
            .map(|(id, _)| id)
            .collect();
        if open.is_empty() {
            return Ok(false);
        }
        let Some(leaf) = s::table
            .find(session_id)
            .select(s::active_leaf_id)
            .first::<Option<String>>(&mut *self.conn())
            .optional()?
            .flatten()
        else {
            return Ok(false);
        };
        Ok(
            store_sql::ancestors_within(m::id, m::parent_id, m::session_id, &leaf, session_id)
                .load::<(String, i64)>(&mut *self.conn())?
                .into_iter()
                .any(|(id, _)| open.contains(&id)),
        )
    }

    pub fn chat_session_ids_for_agent(
        self,
        harness: &agents::Harness,
        executable: &str,
    ) -> Result<Vec<String>> {
        use schema::chat_sessions as c;
        Ok(c::table
            .filter(
                c::harness
                    .eq(harness)
                    .or(c::harness.eq(executable))
                    .or(c::harness.like("acp:%").and(
                        diesel::sqlite::expression::dsl::json_extract_string(
                            c::acp_launch,
                            "$.executable",
                        )
                        .eq(executable),
                    )),
            )
            .select(c::id)
            .load(&mut *self.conn())?)
    }

    pub fn list_all_chat_sessions(self) -> Result<Vec<StoredChatSession>> {
        use schema::chat_sessions as c;
        Ok(c::table
            .filter(top_level_chat())
            .order(c::updated_at.desc())
            .limit(500)
            .select(StoredChatSession::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_sidebar_chat_sessions(
        self,
        archived: Option<bool>,
        before: Option<(i64, &str)>,
    ) -> Result<Vec<StoredChatSession>> {
        use schema::chat_sessions as c;
        let mut query = c::table
            .filter(top_level_chat())
            .select(StoredChatSession::as_select())
            .into_boxed();
        if let Some(archived) = archived {
            query = query.filter(c::archived.eq(archived));
        }
        if let Some((updated_at, id)) = before {
            query = query.filter(
                c::updated_at
                    .lt(updated_at)
                    .or(c::updated_at.eq(updated_at).and(c::id.lt(id))),
            );
        }
        Ok(query
            .order((c::updated_at.desc(), c::id.desc()))
            .limit(51)
            .load(&mut *self.conn())?)
    }

    pub fn count_sidebar_chat_sessions(self, archived: Option<bool>) -> Result<i64> {
        use schema::chat_sessions as c;
        let mut query = c::table.filter(top_level_chat()).count().into_boxed();
        if let Some(archived) = archived {
            query = query.filter(c::archived.eq(archived));
        }
        Ok(query.get_result(&mut *self.conn())?)
    }

    pub fn sidebar_chat_sessions_at_work(
        self,
        archived: Option<bool>,
        live: &[&str],
    ) -> Result<Vec<StoredChatSession>> {
        use schema::{chat_runs, chat_sessions as c, runs, swarms};
        const ACTIVE: [&str; 3] = ["submitting", "starting", "running"];
        let mut query = c::table
            .filter(top_level_chat())
            .filter(
                c::id
                    .nullable()
                    .eq_any(
                        runs::table
                            .filter(runs::status.eq_any(ACTIVE))
                            .select(runs::chat_session_id),
                    )
                    .or(c::id.eq_any(
                        chat_runs::table
                            .inner_join(runs::table)
                            .filter(chat_runs::subscribed_at.is_not_null())
                            .filter(runs::status.eq_any(ACTIVE))
                            .select(chat_runs::chat_session_id),
                    ))
                    .or(c::id.eq_any(
                        swarms::table
                            .filter(swarms::status.eq("running"))
                            .select(swarms::session_id),
                    ))
                    .or(c::id.eq_any(live)),
            )
            .select(StoredChatSession::as_select())
            .into_boxed();
        if let Some(archived) = archived {
            query = query.filter(c::archived.eq(archived));
        }
        Ok(query
            .order((c::updated_at.desc(), c::id.desc()))
            .load(&mut *self.conn())?)
    }

    pub fn side_chats_of(self, parent_id: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::side_parent_session_id.eq(parent_id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn chat_agents_used(self) -> Result<Vec<(agents::Harness, Option<String>)>> {
        use diesel::dsl::exists;
        use schema::{chat_messages as m, chat_sessions as s, chat_turns};
        Ok(s::table
            .filter(s::native_session_id.is_not_null().or(exists(
                chat_turns::table.filter(chat_turns::session_id.eq(s::id)),
            )))
            .select((s::harness, s::profile_id))
            .union(
                m::table
                    .inner_join(s::table)
                    .filter(m::native_harness.is_not_null())
                    .filter(m::native_harness.ne(s::harness.nullable()))
                    .select((
                        m::native_harness.assume_not_null(),
                        None::<String>.into_sql::<Nullable<Text>>(),
                    )),
            )
            .load(&mut *self.conn())?)
    }

    pub fn lock_native_deletion(self) -> Result<system::lock::FileLock> {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(
                self.data_dir()
                    .join(LEGACY_STORE_FILE)
                    .with_extension("native-deletion.lock"),
            )?;
        lock.try_lock().map_err(|error| {
            anyhow!(
                "Could not lock native chat deletion; retry when other deletions finish: {error}"
            )
        })?;
        Ok(system::lock::FileLock::new(lock))
    }

    pub fn native_sessions_for_deletion(
        self,
        chat_ids: &[String],
        harnesses: &[agents::Harness],
    ) -> Result<(
        std::collections::BTreeSet<String>,
        std::collections::BTreeSet<String>,
    )> {
        use schema::{chat_messages as m, chat_sessions as s};
        let mut refs: Vec<(String, Option<String>)> = s::table
            .filter(s::harness.eq_any(harnesses))
            .select((s::id, s::native_session_id))
            .load(&mut *self.conn())?;
        let in_harness = store_sql::coalesce(m::native_harness, s::harness).eq_any(harnesses);
        let messages: Vec<(String, Option<String>, Option<String>)> = m::table
            .inner_join(s::table)
            .filter(in_harness)
            .select((
                s::id,
                m::base_native_session_id,
                m::result_native_session_id,
            ))
            .load(&mut *self.conn())?;
        for (chat, base, result) in messages {
            refs.push((chat.clone(), base));
            refs.push((chat, result));
        }
        let mut belongs = std::collections::BTreeMap::<String, (bool, bool)>::new();
        for (chat, native) in refs {
            let Some(native) = native else { continue };
            let entry = belongs.entry(native).or_default();
            if chat_ids.contains(&chat) {
                entry.0 = true;
            } else {
                entry.1 = true;
            }
        }
        let mut deleting = std::collections::BTreeSet::new();
        let mut retained = std::collections::BTreeSet::new();
        for (native_id, (belongs_to_chat, shared)) in belongs {
            if shared {
                retained.insert(native_id);
            } else if belongs_to_chat {
                deleting.insert(native_id);
            }
        }
        Ok((deleting, retained))
    }

    pub fn delete_chat_session(self, leases: &Leases, id: &str) -> Result<()> {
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
            .chat_attachment_names_where(AttachmentScope::Chat(id))
            .unwrap_or_default();
        diesel::delete(chat_sessions::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        leases
            .at(self.data_dir())
            .drop_chat_turn_leases(&[id.to_owned()])?;
        self.remove_unreferenced_chat_attachments(leases, attachments);
        Ok(())
    }

    pub fn chat_attachment_names_where(
        self,
        scope: AttachmentScope<'_>,
    ) -> Result<std::collections::HashSet<String>> {
        use schema::{chat_messages as m, chat_queued_messages as q, chat_sessions as s};
        let mut messages = m::table.select((m::role, m::parts_json)).into_boxed();
        let mut queued = q::table.select(q::payload_json).into_boxed();
        match scope {
            AttachmentScope::Chat(id) => {
                messages = messages.filter(m::session_id.eq(id));
                queued = queued.filter(q::session_id.eq(id));
            }
            AttachmentScope::Project(id) => {
                let chats = s::table.filter(s::project_id.eq(id)).select(s::id);
                messages = messages.filter(m::session_id.eq_any(chats));
                queued = queued.filter(
                    q::session_id.eq_any(s::table.filter(s::project_id.eq(id)).select(s::id)),
                );
            }
            AttachmentScope::All => {}
        }
        let mut names = std::collections::HashSet::new();
        for (role, parts) in messages.load::<(String, serde_json::Value)>(&mut *self.conn())? {
            for part in json_each(&parts) {
                if role == "user" && part.get("type").is_some_and(|kind| kind == "image") {
                    names.extend(json_text(part, "text"));
                }
                if part.get("type").is_some_and(|kind| kind == "steer") {
                    for child in part.get("children").map(json_each).into_iter().flatten() {
                        if child.get("type").is_some_and(|kind| kind == "image") {
                            names.extend(json_text(child, "text"));
                        }
                    }
                }
            }
        }
        for payload in queued.load::<serde_json::Value>(&mut *self.conn())? {
            for attachment in payload
                .get("attachments")
                .map(json_each)
                .into_iter()
                .flatten()
            {
                names.extend(json_text(attachment, "fileName"));
            }
        }
        Ok(names)
    }

    pub fn remove_unreferenced_chat_attachments(
        self,
        leases: &Leases,
        names: std::collections::HashSet<String>,
    ) {
        if names.is_empty() {
            return;
        }
        let Ok(Some(_move_hold)) = leases.at(self.data_dir()).hold_off_data_dir_move() else {
            return;
        };
        let Ok(referenced) = self.chat_attachment_names_where(AttachmentScope::All) else {
            return;
        };
        let dir = self.data_dir().join(CHAT_ATTACHMENTS_DIR);
        for name in names.difference(&referenced) {
            if let Some(path) = crate::attachments::is_attachment_name(name)
                .then(|| crate::attachments::attachment_path(&dir, name))
            {
                remove_attachment(&dir, name, &path);
            }
        }
    }

    pub fn cleanup_orphaned_chat_attachments(self, leases: &Leases) -> Result<bool> {
        let Some(_move_hold) = leases.at(self.data_dir()).hold_off_data_dir_move()? else {
            return Ok(false);
        };
        let dir = self.data_dir().join(CHAT_ATTACHMENTS_DIR);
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
            let Some(attachment) = crate::attachments::is_attachment_name(&name)
                .then(|| crate::attachments::attachment_path(&dir, &name))
                .filter(|_| settled.is_some())
            else {
                continue;
            };
            let referenced = match &mut referenced {
                Some(referenced) => referenced,
                None => referenced.insert(self.chat_attachment_names_where(AttachmentScope::All)?),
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

    pub fn cleanup_orphaned_native_sessions(self, leases: &Leases) -> Result<bool> {
        let Some(_move_hold) = leases.at(self.data_dir()).hold_off_data_dir_move()? else {
            return Ok(false);
        };
        agents::sweep_isolated_sessions(
            &self.data_dir().join("agents"),
            self.native_ids_outside(&[])?,
            NATIVE_SESSION_SETTLE,
            ORPHAN_PASS_BUDGET,
        )
    }

    pub fn native_ids_outside(
        self,
        chat_ids: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        use schema::{chat_messages as m, chat_sessions as s};
        let ids: Vec<Option<String>> = s::table
            .filter(s::native_session_id.is_not_null())
            .filter(s::id.ne_all(chat_ids))
            .select(s::native_session_id)
            .union(
                m::table
                    .filter(m::base_native_session_id.is_not_null())
                    .filter(m::session_id.ne_all(chat_ids))
                    .select(m::base_native_session_id),
            )
            .union(
                m::table
                    .filter(m::result_native_session_id.is_not_null())
                    .filter(m::session_id.ne_all(chat_ids))
                    .select(m::result_native_session_id),
            )
            .load(&mut *self.conn())?;
        Ok(ids.into_iter().flatten().collect())
    }

    pub fn switch_chat_agent(
        self,
        id: &str,
        agent: &StoredAgentSelection,
        native_id: Option<&str>,
        fork_at: Option<&str>,
        marker: &StoredChatMessage,
        plan_mode: bool,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        let tx = self.begin_immediate()?;
        turns::Turns::switch_agent(self.0, id, marker, native_id, fork_at)?;
        self.update_chat_session(
            id,
            (
                c::harness.eq(&agent.harness),
                c::model.eq(agent.model.as_deref()),
                c::service_tier.eq(agent.service_tier.as_deref()),
                c::permission_mode.eq(agent.permission_mode.as_deref()),
                c::reasoning_level.eq(agent.reasoning_level.as_deref()),
                c::plan_mode.eq(plan_mode),
                c::plan_reset_pending.eq(agents::agent(&agent.harness)
                    .is_some_and(|harness| harness.spec().caps.plan_reset)
                    && native_id.is_some()
                    && !plan_mode),
                c::updated_at.eq(now_ms()),
                c::profile_id.eq(agent.profile.as_deref()),
            ),
        )?;
        tx.commit()
    }

    pub fn set_chat_session_archived(self, id: &str, archived: bool) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::archived.eq(archived))
    }

    pub fn touch_chat_session(self, id: &str) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::updated_at.eq(now_ms()))
    }

    pub fn set_chat_session_model(self, id: &str, model: Option<&str>) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(id, (c::model.eq(model), c::updated_at.eq(now_ms())))
    }

    pub fn set_chat_session_service_tier(self, id: &str, tier: Option<&str>) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(id, (c::service_tier.eq(tier), c::updated_at.eq(now_ms())))
    }

    pub fn chat_session_for_native_id(self, native_id: &str) -> Result<Option<StoredChatSession>> {
        use schema::{chat_messages as m, chat_sessions as s};
        Ok(s::table
            .filter(
                s::native_session_id.eq(native_id).or(s::id.eq_any(
                    m::table
                        .filter(
                            m::base_native_session_id
                                .eq(native_id)
                                .or(m::result_native_session_id.eq(native_id)),
                        )
                        .select(m::session_id),
                )),
            )
            .order(s::created_at)
            .select(StoredChatSession::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn set_chat_session_goal(self, id: &str, goal: Option<&str>) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(id, (c::goal.eq(goal), c::updated_at.eq(now_ms())))
    }

    pub fn set_chat_session_permission_mode(self, id: &str, mode: &str) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (c::permission_mode.eq(mode), c::updated_at.eq(now_ms())),
        )
    }

    pub fn set_chat_session_plan_state(
        self,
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

    pub fn set_chat_session_reasoning_level(self, id: &str, level: &str) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (c::reasoning_level.eq(level), c::updated_at.eq(now_ms())),
        )
    }

    pub fn set_chat_session_title(self, id: &str, title: &str, source: &str) -> Result<()> {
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

    pub fn set_chat_session_title_if_placeholder(self, id: &str, title: &str) -> Result<bool> {
        use schema::chat_sessions as c;
        let n = diesel::update(
            c::table.find(id).filter(
                c::title
                    .is_null()
                    .or(store_sql::trim(c::title).eq(""))
                    .or(c::title_source.eq("fallback")),
            ),
        )
        .set((
            c::title.eq(title),
            c::title_source.eq("generated"),
            c::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(n > 0)
    }

    pub fn suggested_project_name(self, id: &str) -> Result<Option<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .find(id)
            .select(chat_sessions::suggested_project_name)
            .first::<Option<String>>(&mut *self.conn())
            .optional()?
            .flatten())
    }

    pub fn set_suggested_project_name(self, id: &str, name: &str) -> Result<()> {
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

    pub fn set_chat_session_recovery_settings(
        self,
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

    pub fn chat_project_move_sessions(self) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::project_move.is_not_null())
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn take_chat_project_move(
        self,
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

    pub fn set_chat_project_move(
        self,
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

    pub fn move_chats_to_project(self, session_ids: &[String], project_id: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.filter(chat_sessions::id.eq_any(session_ids)))
            .set(chat_sessions::project_id.eq(project_id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_watch_route(self, chat: &str, route: Option<&str>) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(chat))
            .set(chat_sessions::watch_model.eq(serde_json::json!({ "route": route })))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_chat_delegate(self, child: &str, parent: &str, may_delegate: bool) -> Result<()> {
        use schema::chat_sessions as c;
        let parents = diesel::alias!(schema::chat_sessions as parents);
        diesel::update(
            c::table
                .find(child)
                .filter(c::delegate_parent_id.is_null())
                .filter(diesel::dsl::exists(
                    parents.filter(parents.field(c::id).eq(parent)),
                )),
        )
        .set((
            c::delegate_parent_id.eq(parent),
            c::may_delegate.eq(may_delegate),
            c::delegated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn remove_chat_delegate(self, id: &str) -> Result<bool> {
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

    pub fn chat_delegates_of(self, parent: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::delegate_parent_id.eq(parent))
            .order((chat_sessions::delegated_at, chat_sessions::id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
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
