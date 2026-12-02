use super::*;

/// One chat thread with a harness. `native_session_id` is the harness's own
/// session/rollout id (set after the first turn for CLIs that mint it lazily).
#[derive(Debug, Clone)]
pub struct StoredChatSession {
    pub profile_id: Option<String>,
    pub id: String,
    pub project_id: String,
    pub harness: String,
    pub native_session_id: Option<String>,
    /// Claude message within `native_session_id` the next start branches
    /// from, as a new native session. Set by a fork switch, cleared by any
    /// other write of the native id, the new session's first among them.
    pub native_fork_at: Option<String>,
    pub title: Option<String>,
    /// Who wrote `title`: `"fallback"` (first-line placeholder), `"generated"`
    /// (harness auto-title), `"user"` (explicitly chosen — a rename, or the
    /// title a delegating agent gave, neither of which auto-titling may
    /// overwrite). NULL on legacy rows, which the conditional setter treats as
    /// "unknown, don't overwrite".
    pub title_source: Option<String>,
    /// Native model id the chat is pinned to. `None`, on legacy rows or after an explicit clear,
    /// inherits the agent's own configuration; a read never fills it in.
    pub model: Option<String>,
    /// Codex processing tier (`"default"` or `"priority"`); None uses CLI configuration.
    pub service_tier: Option<String>,
    /// Permission-mode wire id (`"auto"` / `"plan"` / …); None = harness default.
    pub permission_mode: Option<String>,
    /// Independent Plan state for Codex/OpenCode. Claude keeps Plan in
    /// `permission_mode`, matching its native permission-mode model.
    pub plan_mode: bool,
    /// Codex must send one `collaborationMode: default` after leaving Plan;
    /// persisted so a restart cannot strand the native thread in Plan.
    pub plan_reset_pending: bool,
    /// Reasoning-level wire id (`"low"` / `"medium"` / `"high"`); None = default.
    pub reasoning_level: Option<String>,
    /// Hidden from the default Recents list, but fully intact and resumable.
    pub archived: bool,
    /// Serialized `ContextUsage` for the latest turn; None until first reported.
    pub context_usage_json: Option<String>,
    /// Hidden context prepended only when a seeded transcript starts its first
    /// real native harness session. Never serialized to the UI.
    pub bootstrap_context: Option<String>,
    /// What the user asked the agent to keep working toward (`/goal`), carried
    /// into every turn until they clear it.
    pub goal: Option<String>,
    /// Tip of the branch the UI is currently showing. Forked turns make the
    /// transcript a tree; this picks which path through it is live.
    pub active_leaf_id: Option<String>,
    /// Chat this side chat branched from. Side chats share that chat's
    /// worktree, stay out of history, and are deleted with it.
    pub side_parent_session_id: Option<String>,
    /// Parent branch tip captured when this side chat was created.
    pub side_parent_leaf_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    pub depth: u32,
    /// The chat that delegated to this one; `None` for a chat the user started.
    pub parent: Option<String>,
    pub may_delegate: bool,
}

/// One chat's standing request to hear from another. A paused one, which the
/// user stopped, tells nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSubscription {
    pub subscriber_session_id: String,
    pub target_session_id: String,
    pub paused: bool,
    pub told_prompt_id: Option<String>,
    /// The target is working, or idle after a turn the subscriber was not told.
    pub outstanding: bool,
}

/// What a subscription tells: a finished turn, or a question its target asked.
#[derive(Debug, Clone, Copy)]
pub enum ToldEvent<'a> {
    Turn(&'a str),
    Prompt(&'a str),
}

/// A chat whose latest turn has ended since its subscriber was last told.
#[derive(Debug, Clone)]
pub struct ReadyChatSubscription {
    pub subscriber_session_id: String,
    pub target_session_id: String,
    pub turn_id: String,
    pub turn_state: String,
    pub assistant_message_id: String,
    subscribed_at: i64,
    told_turn_id: Option<String>,
}

const CHAT_SUBSCRIPTION_CLAIM_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// Each subscription with its target's latest turn and whether the target is
/// idle after it: done, with nothing queued.
const LATEST_SUBSCRIBED_TURNS: &str = "subscribed AS (
    SELECT s.subscriber_session_id, s.target_session_id, s.paused, s.told_turn_id,
           s.told_prompt_id, s.claim_token, s.claimed_at, s.created_at,
           t.id AS turn_id, t.state,
           t.assistant_message_id, t.updated_at,
           t.state IN ('completed', 'failed', 'interrupted') AND NOT EXISTS (
               SELECT 1 FROM chat_queued_messages q
               WHERE q.session_id = s.target_session_id
           ) AS idle
    FROM chat_subscriptions s
    LEFT JOIN chat_turns t ON t.id = (
        SELECT id FROM chat_turns WHERE session_id = s.target_session_id
        ORDER BY created_at DESC, rowid DESC LIMIT 1
    )
),
latest AS (
    SELECT *, NOT (idle IS 1 AND told_turn_id IS turn_id) AS pending FROM subscribed
)";

/// The chats the user started or kept: neither a side chat nor a delegate.
pub(super) const TOP_LEVEL_CHATS: &str = "side_parent_session_id IS NULL
     AND id NOT IN (SELECT session_id FROM chat_delegates)";

const CHAT_SESSION_COLS: &str = "id, project_id, harness, native_session_id, title, model, service_tier, \
     permission_mode, plan_mode, plan_reset_pending, reasoning_level, archived, context_usage_json, \
     created_at, updated_at, title_source, bootstrap_context, active_leaf_id, \
     goal, side_parent_session_id, side_parent_leaf_id, native_fork_at, profile_id";

fn row_to_chat_session(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredChatSession, rusqlite::Error> {
    Ok(StoredChatSession {
        id: row.get(0)?,
        project_id: row.get(1)?,
        harness: row.get(2)?,
        native_session_id: row.get(3)?,
        title: row.get(4)?,
        model: row.get(5)?,
        service_tier: row.get(6)?,
        permission_mode: row.get(7)?,
        plan_mode: row.get(8)?,
        plan_reset_pending: row.get(9)?,
        reasoning_level: row.get(10)?,
        archived: row.get(11)?,
        context_usage_json: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        title_source: row.get(15)?,
        bootstrap_context: row.get(16)?,
        active_leaf_id: row.get(17)?,
        goal: row.get(18)?,
        side_parent_session_id: row.get(19)?,
        side_parent_leaf_id: row.get(20)?,
        native_fork_at: row.get(21)?,
        profile_id: row.get(22)?,
    })
}

/// Finds open cards through `idx_chat_messages_prompts` first, so the branch walk runs only for a
/// chat that has one; the `instr` must match the index's condition for the index to apply.
const AWAITING_INPUT_SQL: &str = "WITH RECURSIVE open_cards(id) AS (
        SELECT m.id FROM chat_messages m, json_each(m.parts_json) p
        WHERE m.session_id = ?1 AND instr(m.parts_json, '\"prompt\"') > 0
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
     SELECT EXISTS (SELECT 1 FROM active WHERE id IN open_cards)";

impl Store {
    /// Record `child` as a delegate of `parent`; recording it again, as a
    /// retried start does, changes nothing.
    pub fn record_chat_delegate(
        &self,
        child: &str,
        parent: &str,
        may_delegate: bool,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO chat_delegates (session_id, parent_session_id, may_delegate, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![child, parent, may_delegate, now_ms()],
        )?;
        Ok(())
    }

    /// Forget who delegated to `id`; it stands as a chat the user started.
    pub fn remove_chat_delegate(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM chat_delegates WHERE session_id = ?1", [id])?
            == 1)
    }

    /// The chats `parent` delegated to, oldest first.
    pub fn chat_delegates_of(&self, parent: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id FROM chat_delegates WHERE parent_session_id = ?1
             ORDER BY created_at, session_id",
        )?;
        let rows = stmt.query_map([parent], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// How many delegations deep `id` is, who delegated to it, and whether it
    /// may delegate. A chat the user started is at depth 0 and may.
    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        Ok(self.conn.query_row(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT d.parent_session_id, chain.depth + 1 FROM chain
                 JOIN chat_delegates d ON d.session_id = chain.id
             )
             SELECT (SELECT MAX(depth) FROM chain), d.parent_session_id,
                    COALESCE(d.may_delegate, 1)
             FROM (SELECT 1) LEFT JOIN chat_delegates d ON d.session_id = ?1",
            params![id],
            |row| {
                Ok(Delegation {
                    depth: row.get(0)?,
                    parent: row.get(1)?,
                    may_delegate: row.get(2)?,
                })
            },
        )?)
    }

    /// Subscribe `subscriber` to `target`; an existing subscription, paused
    /// or not, stays as it is. `told_turn_id` names a turn of `target` the
    /// subscriber already knows.
    pub fn subscribe_chat(
        &self,
        subscriber: &str,
        target: &str,
        told_turn_id: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO chat_subscriptions
             (subscriber_session_id, target_session_id, told_turn_id, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![subscriber, target, told_turn_id, now_ms()],
        )?;
        Ok(())
    }

    /// Stop `target` telling `subscriber` anything; subscribing again keeps it
    /// stopped.
    pub fn pause_chat_subscription(&self, subscriber: &str, target: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE chat_subscriptions SET paused = 1
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2",
            params![subscriber, target],
        )? == 1)
    }

    /// A subscription the user paused stays, so subscribing again cannot undo
    /// the user's choice.
    pub fn unsubscribe_chat(&self, subscriber: &str, target: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM chat_subscriptions
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2 AND paused = 0",
            params![subscriber, target],
        )? == 1)
    }

    /// Every subscription, or one subscriber's.
    pub fn list_chat_subscriptions(
        &self,
        subscriber: Option<&str>,
    ) -> Result<Vec<ChatSubscription>> {
        let mut stmt = self.conn.prepare(&format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, paused, told_prompt_id, pending
             FROM latest
             WHERE ?1 IS NULL OR subscriber_session_id = ?1
             ORDER BY created_at, target_session_id"
        ))?;
        let rows = stmt.query_map([subscriber], |row| {
            Ok(ChatSubscription {
                subscriber_session_id: row.get(0)?,
                target_session_id: row.get(1)?,
                paused: row.get(2)?,
                told_prompt_id: row.get(3)?,
                outstanding: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Subscriptions whose target is idle after a turn the subscriber has not
    /// been told about. A delegate is still working while delegates of its own
    /// have not answered it: a turn that ends waiting on them is not its answer.
    pub fn list_ready_chat_subscriptions(&self) -> Result<Vec<ReadyChatSubscription>> {
        let mut stmt = self.conn.prepare(&format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, turn_id, state,
                    assistant_message_id, created_at, told_turn_id
             FROM latest l
             WHERE l.idle AND l.paused = 0
               AND l.told_turn_id IS NOT l.turn_id
               AND (l.claim_token IS NULL OR l.claimed_at < ?1)
               AND NOT EXISTS (
                   SELECT 1 FROM latest own
                   JOIN chat_delegates d ON d.session_id = own.target_session_id
                       AND d.parent_session_id = own.subscriber_session_id
                   WHERE own.subscriber_session_id = l.target_session_id
                     AND own.pending
               )
             ORDER BY l.updated_at"
        ))?;
        let rows = stmt.query_map([expired_before(CHAT_SUBSCRIPTION_CLAIM_TTL)], |row| {
            Ok(ReadyChatSubscription {
                subscriber_session_id: row.get(0)?,
                target_session_id: row.get(1)?,
                turn_id: row.get(2)?,
                turn_state: row.get(3)?,
                assistant_message_id: row.get(4)?,
                subscribed_at: row.get(5)?,
                told_turn_id: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// The answers of turns the target finished since the subscriber was last
    /// told, before the one it is told now: a later turn started before the
    /// subscriber was free to hear them. Oldest first.
    pub fn untold_chat_answers(&self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.assistant_message_id FROM chat_turns e
             JOIN chat_turns now ON now.id = ?2
             WHERE e.session_id = ?1 AND e.id != now.id
               AND e.state IN ('completed', 'failed', 'interrupted')
               AND e.updated_at >= ?3
               AND (e.created_at, e.rowid) < (now.created_at, now.rowid)
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns told WHERE told.id = ?4
                     AND (e.created_at, e.rowid) <= (told.created_at, told.rowid)
               )
             ORDER BY e.created_at, e.rowid",
        )?;
        let rows = stmt.query_map(
            params![
                ready.target_session_id,
                ready.turn_id,
                ready.subscribed_at,
                ready.told_turn_id
            ],
            |row| row.get(0),
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Lease a subscription to tell `event`, unless it was told already or
    /// another sweep holds the lease.
    pub fn claim_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
        let token = uuid::Uuid::new_v4().to_string();
        // A turn older than the one told already would rewind the cursor and
        // tell the newer one twice.
        let (told, id, newer) = match event {
            ToldEvent::Turn(id) => (
                "told_turn_id",
                id,
                "AND NOT EXISTS (
                     SELECT 1 FROM chat_turns e JOIN chat_turns t ON t.id = told_turn_id
                     WHERE e.id = ?3 AND (e.created_at, e.rowid) <= (t.created_at, t.rowid)
                 )",
            ),
            ToldEvent::Prompt(id) => ("told_prompt_id", id, ""),
        };
        let claimed = self.conn.execute(
            &format!(
                "UPDATE chat_subscriptions SET claim_token = ?4, claimed_at = ?5
                 WHERE subscriber_session_id = ?1 AND target_session_id = ?2
                   AND {told} IS NOT ?3 {newer}
                   AND (claim_token IS NULL OR claimed_at < ?6)"
            ),
            params![
                subscriber,
                target,
                id,
                token,
                now_ms(),
                expired_before(CHAT_SUBSCRIPTION_CLAIM_TTL)
            ],
        )?;
        Ok((claimed == 1).then_some(token))
    }

    /// Release a claim. `told` records the event as told; without it the
    /// event is retried on a later sweep.
    pub fn settle_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        token: &str,
        told: Option<ToldEvent>,
    ) -> Result<bool> {
        let (turn, prompt) = match told {
            Some(ToldEvent::Turn(id)) => (Some(id), None),
            Some(ToldEvent::Prompt(id)) => (None, Some(id)),
            None => (None, None),
        };
        let settled = self.conn.execute(
            "UPDATE chat_subscriptions
             SET claim_token = NULL, claimed_at = NULL,
                 told_turn_id = COALESCE(?4, told_turn_id),
                 told_prompt_id = COALESCE(?5, told_prompt_id)
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2 AND claim_token = ?3",
            params![subscriber, target, token, turn, prompt],
        )?;
        Ok(settled == 1)
    }

    pub fn create_chat_session(&self, s: &StoredChatSession) -> Result<()> {
        let acp_state = self.acp_launch_for_session(s)?;
        let transaction = if acp_state.is_some() && self.conn.is_autocommit() {
            Some(self.begin_immediate()?)
        } else {
            None
        };
        self.conn.execute(
            "INSERT INTO chat_sessions (id, project_id, harness, native_session_id, title, title_source, model,
                                        service_tier, permission_mode, plan_mode, plan_reset_pending, reasoning_level, archived, bootstrap_context,
                                        active_leaf_id, created_at, updated_at,
                                        side_parent_session_id, side_parent_leaf_id, profile_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                s.id,
                s.project_id,
                s.harness,
                s.native_session_id,
                s.title,
                s.title_source,
                s.model,
                s.service_tier,
                s.permission_mode,
                s.plan_mode,
                s.plan_reset_pending,
                s.reasoning_level,
                s.archived,
                s.bootstrap_context,
                s.active_leaf_id,
                s.created_at,
                s.updated_at,
                s.side_parent_session_id,
                s.side_parent_leaf_id,
                s.profile_id,
            ],
        )?;
        if let Some(state) = acp_state {
            self.save_acp_session_state(&s.id, &state)?;
        }
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        Ok(())
    }

    pub fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE id = ?1"
        ))?;
        let mut rows = stmt.query_map(params![id], row_to_chat_session)?;
        Ok(rows.next().transpose()?)
    }

    /// The chat if the sidebar lists it: neither a side chat nor a delegate.
    pub fn get_sidebar_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE id = ?1 AND {TOP_LEVEL_CHATS}"
        ))?;
        let mut rows = stmt.query_map(params![id], row_to_chat_session)?;
        Ok(rows.next().transpose()?)
    }

    pub fn chat_session_awaiting_input(&self, session_id: &str, busy: bool) -> Result<bool> {
        Ok(self
            .conn
            .query_row(AWAITING_INPUT_SQL, params![session_id, busy], |row| {
                row.get(0)
            })?)
    }

    pub fn list_chat_sessions_by_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE project_id = ?1
             ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map(params![project_id], row_to_chat_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn chat_session_ids_for_agent(
        &self,
        harness: &str,
        executable: &str,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id FROM chat_sessions c LEFT JOIN acp_sessions a ON a.session_id = c.id
             WHERE c.harness IN (?1, ?2)
                OR (c.harness LIKE 'acp:%' AND json_extract(a.launch_json, '$.executable') = ?2)",
        )?;
        let rows = stmt.query_map(params![harness, executable], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Every project's sessions for the composer's `/resume` picker, capped so a
    /// long-lived install cannot turn one dialog open into a multi-megabyte read.
    pub fn list_all_chat_sessions(&self) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE {TOP_LEVEL_CHATS}
             ORDER BY updated_at DESC LIMIT 500"
        ))?;
        let rows = stmt.query_map([], row_to_chat_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_sidebar_chat_sessions(
        &self,
        archived: Option<bool>,
        before: Option<(i64, &str)>,
    ) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (?2 IS NULL OR updated_at < ?2 OR (updated_at = ?2 AND id < ?3))
             ORDER BY updated_at DESC, id DESC LIMIT 51"
        ))?;
        let rows = stmt.query_map(
            params![
                archived,
                before.map(|cursor| cursor.0),
                before.map(|cursor| cursor.1)
            ],
            row_to_chat_session,
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// How many chats the sidebar's archive filter holds, however far down its paging they run.
    pub fn count_sidebar_chat_sessions(&self, archived: Option<bool>) -> Result<i64> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM chat_sessions
                 WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)"
            ),
            params![archived],
            |row| row.get(0),
        )?)
    }

    /// Top-level chats with an experiment run in flight, wherever they fall in the sidebar's paging.
    /// Top-level chats still at work: with an experiment running, or among `live`,
    /// the chats whose agent or delegates the server sees working.
    pub fn sidebar_chat_sessions_at_work(
        &self,
        archived: Option<bool>,
        live: &[&str],
    ) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (id IN (
                 SELECT chat_session_id FROM runs
                 WHERE status IN ('submitting', 'starting', 'running')
                 UNION SELECT s.chat_session_id FROM run_subscriptions s
                 JOIN runs r ON r.id = s.run_id
                 WHERE r.status IN ('submitting', 'starting', 'running')
               ) OR id IN (SELECT value FROM json_each(?2)))
             ORDER BY updated_at DESC, id DESC"
        ))?;
        let live = serde_json::to_string(live)?;
        let rows = stmt.query_map(params![archived, live], row_to_chat_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn side_chats_of(&self, parent_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM chat_sessions WHERE side_parent_session_id = ?1")?;
        let rows = stmt.query_map(params![parent_id], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// The session whose worktree `id` runs in: the top of its chain of
    /// existing side-chat parents (a delegate can delegate again), else itself.
    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        Ok(self.conn.query_row(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT parent.id, chain.depth + 1 FROM chain
                 JOIN chat_sessions side ON side.id = chain.id
                 JOIN chat_sessions parent ON parent.id = side.side_parent_session_id
             )
             SELECT id FROM chain ORDER BY depth DESC LIMIT 1",
            params![id],
            |row| row.get(0),
        )?)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, project_id FROM chat_sessions")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Each agent and account (`profile_id`) a chat on this machine ran a turn on. Seeded
    /// chats, such as the demo's, never ran one. An agent a chat switched away from counts as
    /// its own install, since a switch records the agent of its earlier messages but no account.
    pub fn chat_agents_used(&self) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT harness, profile_id FROM chat_sessions AS s
             WHERE native_session_id IS NOT NULL
                OR EXISTS (SELECT 1 FROM chat_turns WHERE session_id = s.id)
             UNION
             SELECT m.native_harness, NULL FROM chat_messages AS m
             JOIN chat_sessions AS s ON s.id = m.session_id
             WHERE m.native_harness IS NOT NULL AND m.native_harness != s.harness",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn delete_chat_session(&self, id: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        let has_children: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_sessions WHERE side_parent_session_id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if has_children {
            return Err(anyhow!("delete side chats before deleting their parent"));
        }
        let attachments = self
            .chat_attachment_names_where("m.session_id = ?1", [id])
            .unwrap_or_default();
        tx.execute(
            "DELETE FROM chat_queued_messages WHERE session_id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_limit_timer_stops WHERE session_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM chat_turns WHERE session_id = ?1", params![id])?;
        tx.execute(
            "DELETE FROM chat_messages WHERE session_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM chat_sessions WHERE id = ?1", params![id])?;
        tx.commit()?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    /// `None` clears it, which a fork of the session's very first turn needs:
    /// that turn ran with no harness session to resume from. Either way the
    /// next start resumes it whole, not at a fork point.
    pub fn set_chat_session_native_id(&self, id: &str, native_id: Option<&str>) -> Result<()> {
        self.set_chat_session_native_fork(id, native_id, None)
    }

    /// Points the session at the native session its next start resumes and,
    /// for Claude, the message within it that start branches from.
    pub fn set_chat_session_native_fork(
        &self,
        id: &str,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET native_session_id = ?2, native_fork_at = ?3, updated_at = ?4
             WHERE id = ?1",
            params![id, native_id, fork_at, now_ms()],
        )?;
        Ok(())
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
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        tx.execute(
            "UPDATE chat_messages SET native_harness = (SELECT harness FROM chat_sessions WHERE id = ?1)
             WHERE session_id = ?1 AND native_harness IS NULL
               AND (role = 'user' OR base_native_session_id IS NOT NULL OR result_native_session_id IS NOT NULL)",
            [id],
        )?;
        upsert_chat_message_with(&tx, marker)?;
        tx.execute(
            "UPDATE chat_sessions SET harness = ?2, model = ?3, service_tier = ?4,
             permission_mode = ?5, reasoning_level = ?6, native_session_id = ?7,
             context_usage_json = NULL, active_leaf_id = ?8,
             plan_mode = ?9,
             plan_reset_pending = (?2 = 'codex' AND ?7 IS NOT NULL AND NOT ?9),
             updated_at = ?10, native_fork_at = ?11, profile_id = ?12 WHERE id = ?1",
            params![
                id,
                agent.harness,
                agent.model,
                agent.service_tier,
                agent.permission_mode,
                agent.reasoning_level,
                native_id,
                marker.id,
                plan_mode,
                now_ms(),
                fork_at,
                agent.profile,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deliberately leaves `updated_at` alone: paging between forks is not
    /// activity, and would otherwise reorder the Recents list.
    pub fn set_chat_session_active_leaf(&self, id: &str, leaf_id: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
            params![id, leaf_id],
        )?;
        Ok(())
    }

    pub fn set_chat_session_model(&self, id: &str, model: &str) -> Result<()> {
        self.set_chat_session_model_value(id, Some(model))
    }

    pub fn set_chat_session_model_value(&self, id: &str, model: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET model = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, model, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_service_tier(&self, id: &str, tier: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET service_tier = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, tier, now_ms()],
        )?;
        Ok(())
    }

    /// Persist the latest context-window usage (serialized `ContextUsage`).
    /// Does not bump `updated_at` — usage is a passive by-product of a turn that
    /// already bumped it, and re-ordering the session on every token report would
    /// be noise.
    pub fn set_chat_session_context_usage(&self, id: &str, json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET context_usage_json = ?2 WHERE id = ?1",
            params![id, json],
        )?;
        Ok(())
    }

    /// The session bound to an agent's own chat, if one was already adopted.
    pub fn chat_session_for_native_id(&self, native_id: &str) -> Result<Option<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE native_session_id = ?1
             OR id IN (SELECT session_id FROM chat_messages
                 WHERE base_native_session_id = ?1 OR result_native_session_id = ?1)
             ORDER BY created_at LIMIT 1"
        ))?;
        let mut rows = stmt.query_map(params![native_id], row_to_chat_session)?;
        Ok(rows.next().transpose()?)
    }

    pub fn set_chat_session_goal(&self, id: &str, goal: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET goal = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, goal, now_ms()],
        )?;
        Ok(())
    }

    /// Cleared after a compaction: the pre-compaction total would otherwise be
    /// inherited by the next turn and keep the meter pinned high.
    pub fn clear_chat_session_context_usage(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET context_usage_json = NULL WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_chat_session_bootstrap_context(
        &self,
        id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET bootstrap_context = ?2 WHERE id = ?1",
            params![id, context],
        )?;
        Ok(())
    }

    pub fn set_chat_session_permission_mode(&self, id: &str, mode: &str) -> Result<()> {
        self.set_chat_session_permission_mode_value(id, Some(mode))
    }

    pub fn set_chat_session_permission_mode_value(
        &self,
        id: &str,
        mode: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET permission_mode = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, mode, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_plan_state(
        &self,
        id: &str,
        plan_mode: bool,
        reset_pending: bool,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions
             SET plan_mode = ?2, plan_reset_pending = ?3, updated_at = ?4
             WHERE id = ?1",
            params![id, plan_mode, reset_pending, now_ms()],
        )?;
        Ok(())
    }

    pub fn clear_chat_session_plan_reset(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET plan_reset_pending = 0 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_chat_session_reasoning_level(&self, id: &str, level: &str) -> Result<()> {
        self.set_chat_session_reasoning_level_value(id, Some(level))
    }

    pub fn set_chat_session_reasoning_level_value(
        &self,
        id: &str,
        level: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET reasoning_level = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, level, now_ms()],
        )?;
        Ok(())
    }

    /// Archive/unarchive. Doesn't bump `updated_at`, so the session keeps its
    /// place in the recency ordering when it comes back.
    pub fn set_chat_session_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET archived = ?2 WHERE id = ?1",
            params![id, archived],
        )?;
        Ok(())
    }

    /// Unconditional title write. `source` records who wrote it — see
    /// [`StoredChatSession::title_source`] for the vocabulary — which is what
    /// later lets auto-titling tell a placeholder from a title worth keeping.
    pub fn set_chat_session_title(&self, id: &str, title: &str, source: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET title = ?2, title_source = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, title, source, now_ms()],
        )?;
        Ok(())
    }

    /// Adopt a generated title only while the title is still unset or the
    /// first-line placeholder. Atomic check-and-set: a user Rename (`'user'`)
    /// and a legacy row (NULL source with a non-blank title) are never
    /// overwritten, and a session that already has a `'generated'` title is
    /// never re-titled. Returns true if a row was written.
    pub fn set_chat_session_title_if_placeholder(&self, id: &str, title: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE chat_sessions SET title = ?2, title_source = 'generated', updated_at = ?3 \
             WHERE id = ?1 AND (title IS NULL OR trim(title) = '' OR title_source = 'fallback')",
            params![id, title, now_ms()],
        )?;
        Ok(n > 0)
    }

    pub fn touch_chat_session(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET updated_at = ?2 WHERE id = ?1",
            params![id, now_ms()],
        )?;
        Ok(())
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
        let transaction = self.begin_immediate()?;
        let (plan_mode, plan_reset_pending) = plan_state
            .map(|(mode, reset)| (Some(mode), Some(reset)))
            .unwrap_or((None, None));
        transaction.execute(
            "UPDATE chat_sessions
             SET model = ?2, service_tier = ?3, permission_mode = ?4,
                 plan_mode = COALESCE(?5, plan_mode),
                 plan_reset_pending = COALESCE(?6, plan_reset_pending),
                 reasoning_level = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                id,
                model,
                service_tier,
                permission_mode,
                plan_mode,
                plan_reset_pending,
                reasoning_level,
                now_ms()
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    #[test]
    fn chat_profile_and_preferred_profile_roundtrip_and_switch() {
        let temp = crate::local::git::TemporaryDirectory::new("orx-profiles-test").unwrap();
        let store = Store::open_at(temp.path().to_path_buf()).unwrap();
        let mut session = chat_session_fixture("profile-chat");
        session.profile_id = Some("claude-012345abcd".into());
        session.native_session_id = Some("native-context".into());
        store.create_chat_session(&session).unwrap();
        let saved = store.get_chat_session(&session.id).unwrap().unwrap();
        assert_eq!(saved.profile_id, session.profile_id);
        assert_eq!(
            crate::local::chat::session_json_with(Some(&store), &saved, false)["profile"],
            "claude-012345abcd"
        );
        let mut selection = StoredAgentSelection {
            profile: Some("claude-abcdefghij".into()),
            harness: "claude-code".into(),
            model: None,
            service_tier: None,
            permission_mode: None,
            reasoning_level: None,
        };
        store.set_preferred_agent(&selection).unwrap();
        assert_eq!(
            store.ui_state().unwrap().preferred_agent,
            Some(selection.clone())
        );
        let mut marker = StoredChatMessage {
            id: "profile-switch".into(),
            session_id: session.id.clone(),
            role: "assistant".into(),
            parts_json: "[]".into(),
            created_at: now_ms(),
            completed_at: Some(now_ms()),
            parent_id: None,
            base_native_session_id: session.native_session_id.clone(),
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: Some(session.harness.clone()),
        };
        marker.parent_id = session.active_leaf_id.clone();
        store
            .switch_chat_agent(
                &session.id,
                &selection,
                session.native_session_id.as_deref(),
                Some("native-point"),
                &marker,
                false,
            )
            .unwrap();
        let switched = store.get_chat_session(&session.id).unwrap().unwrap();
        assert_eq!(switched.profile_id, selection.profile);
        assert_eq!(switched.native_session_id, session.native_session_id);
        assert_eq!(switched.native_fork_at.as_deref(), Some("native-point"));
        selection.harness = "codex".into();
        selection.profile = Some("codex-012345abcd".into());
        marker.id = "cross-agent-switch".into();
        marker.parent_id = Some("profile-switch".into());
        store
            .switch_chat_agent(&session.id, &selection, None, None, &marker, false)
            .unwrap();
        let switched = store.get_chat_session(&session.id).unwrap().unwrap();
        assert_eq!(switched.profile_id, selection.profile);
        assert!(switched.native_session_id.is_none());
        assert_eq!(
            switched.active_leaf_id.as_deref(),
            Some("cross-agent-switch")
        );
        drop(store);
        assert_eq!(
            Store::open_at(temp.path().to_path_buf())
                .unwrap()
                .get_chat_session(&session.id)
                .unwrap()
                .unwrap()
                .profile_id,
            selection.profile
        );
    }

    #[test]
    fn recovery_settings_replace_nullable_axes_atomically() {
        let dir = std::env::temp_dir().join(format!("orx-store-settings-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let mut session = chat_session_fixture("chat_1");
        session.model = Some("old-model".into());
        session.service_tier = Some("priority".into());
        session.permission_mode = Some("ask".into());
        session.reasoning_level = Some("high".into());
        store.create_chat_session(&session).unwrap();

        store
            .set_chat_session_recovery_settings(
                "chat_1",
                None,
                Some("default"),
                None,
                Some((true, false)),
                Some("low"),
            )
            .unwrap();
        let recovered = store.get_chat_session("chat_1").unwrap().unwrap();
        assert!(recovered.model.is_none());
        assert_eq!(recovered.service_tier.as_deref(), Some("default"));
        assert!(recovered.permission_mode.is_none());
        assert!(recovered.plan_mode);
        assert_eq!(recovered.reasoning_level.as_deref(), Some("low"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_agent_counts_as_used_only_once_a_chat_ran_a_turn_on_it() {
        let dir = std::env::temp_dir().join(format!("orx-agents-used-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        // Seeded like the demo's: messages, but no turn and no native session.
        store
            .create_chat_session(&chat_session_fixture("seeded"))
            .unwrap();
        let mut resumed = chat_session_fixture("resumed");
        resumed.harness = "codex".into();
        resumed.native_session_id = Some("thread-1".into());
        store.create_chat_session(&resumed).unwrap();
        let mut account = chat_session_fixture("account");
        account.profile_id = Some("claude-work".into());
        store.create_chat_session(&account).unwrap();
        store.conn.execute("INSERT INTO chat_turns (id, session_id, assistant_message_id, client_turn_id, request_hash, prepared_input, settings_json, state, delivery_state, created_at, updated_at) VALUES ('turn', 'account', 'assistant', 'ct', 'hash', 'task', '{}', 'failed', 'not_sent', 1, 1)", []).unwrap();
        // Ran on Cursor, then switched to Codex: the switch stamps Cursor on its messages.
        let mut switched = chat_session_fixture("switched");
        switched.harness = "codex".into();
        store.create_chat_session(&switched).unwrap();
        store.conn.execute("INSERT INTO chat_messages (id, session_id, role, parts_json, created_at, native_harness) VALUES ('earlier', 'switched', 'user', '[]', 1, 'cursor')", []).unwrap();

        let mut used = store.chat_agents_used().unwrap();
        used.sort();
        assert_eq!(
            used,
            [
                ("claude-code".to_string(), Some("claude-work".to_string())),
                ("codex".to_string(), None),
                ("cursor".to_string(), None),
            ]
        );
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pending_input_summary_survives_reopen_and_follows_the_active_branch() {
        let dir = std::env::temp_dir().join(format!("orx-store-pending-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_pending"))
            .unwrap();
        for (id, parent_id, parts) in [
            ("user", None, serde_json::json!([])),
            (
                "question",
                Some("user"),
                serde_json::json!([{"type":"prompt","prompt":{"kind":"question","resolved":false}}]),
            ),
            (
                "retry",
                Some("user"),
                serde_json::json!([{"type":"text","text":"Done"}]),
            ),
        ] {
            store
                .upsert_chat_message(&StoredChatMessage {
                    id: id.into(),
                    session_id: "chat_pending".into(),
                    role: "assistant".into(),
                    parts_json: parts.to_string(),
                    parent_id: parent_id.map(str::to_string),
                    created_at: 1,
                    completed_at: None,
                    base_native_session_id: None,
                    result_native_session_id: None,
                    result_native_message_id: None,
                    native_harness: None,
                })
                .unwrap();
        }
        store
            .set_chat_session_active_leaf("chat_pending", Some("question"))
            .unwrap();
        assert!(store
            .chat_session_awaiting_input("chat_pending", false)
            .unwrap());
        drop(store);
        let store = Store::open_at(dir.clone()).unwrap();
        assert!(store
            .chat_session_awaiting_input("chat_pending", false)
            .unwrap());
        store
            .set_chat_session_active_leaf("chat_pending", Some("retry"))
            .unwrap();
        assert!(!store
            .chat_session_awaiting_input("chat_pending", false)
            .unwrap());
        store
            .set_chat_session_active_leaf("chat_pending", Some("question"))
            .unwrap();
        store.conn.execute("UPDATE chat_messages SET parts_json = ?1 WHERE id = 'question'", params![r#"[{"type":"prompt","prompt":{"kind":"question","resolved":false,"nativeId":"rpc-1"}}]"#]).unwrap();
        assert!(!store
            .chat_session_awaiting_input("chat_pending", false)
            .unwrap());
        assert!(store
            .chat_session_awaiting_input("chat_pending", true)
            .unwrap());
        store
            .conn
            .execute(
                "UPDATE chat_messages SET parts_json = ?1 WHERE id = 'question'",
                params![r#"[{"type":"prompt","prompt":{"kind":"question","resolved":true}}]"#],
            )
            .unwrap();
        assert!(!store
            .chat_session_awaiting_input("chat_pending", true)
            .unwrap());
        let plan: Vec<String> = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {AWAITING_INPUT_SQL}"))
            .unwrap()
            .query_map(params!["chat_pending", false], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("idx_chat_messages_prompts")),
            "reads every transcript: {plan:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_delegate_stays_out_of_the_sidebar_until_kept_or_orphaned() {
        let dir = std::env::temp_dir().join(format!("orx-store-delegate-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for id in ["chat_parent", "chat_kept", "chat_orphan"] {
            store
                .create_chat_session(&chat_session_fixture(id))
                .unwrap();
        }
        store
            .record_chat_delegate("chat_kept", "chat_parent", false)
            .unwrap();
        store
            .record_chat_delegate("chat_orphan", "chat_parent", false)
            .unwrap();
        let sidebar = |store: &Store| -> Vec<String> {
            let mut ids: Vec<_> = store
                .list_sidebar_chat_sessions(None, None)
                .unwrap()
                .into_iter()
                .map(|s| s.id)
                .collect();
            ids.sort();
            ids
        };

        assert_eq!(sidebar(&store), ["chat_parent"]);
        assert_eq!(store.list_all_chat_sessions().unwrap().len(), 1);

        store.remove_chat_delegate("chat_kept").unwrap();
        assert_eq!(sidebar(&store), ["chat_kept", "chat_parent"]);

        store.delete_chat_session("chat_parent").unwrap();
        assert_eq!(sidebar(&store), ["chat_kept", "chat_orphan"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn side_chats_stay_out_of_history_and_share_their_parents_worktree() {
        let dir = std::env::temp_dir().join(format!("orx-store-sidechat-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_parent"))
            .unwrap();
        let mut side = chat_session_fixture("chat_side");
        side.side_parent_session_id = Some("chat_parent".into());
        store.create_chat_session(&side).unwrap();

        let all: Vec<String> = store
            .list_all_chat_sessions()
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(all, ["chat_parent"]);
        assert_eq!(store.side_chats_of("chat_parent").unwrap(), ["chat_side"]);
        assert_eq!(
            store.chat_worktree_owner("chat_side").unwrap(),
            "chat_parent"
        );
        let mut nested = chat_session_fixture("chat_nested");
        nested.side_parent_session_id = Some("chat_side".into());
        store.create_chat_session(&nested).unwrap();
        assert_eq!(
            store.chat_worktree_owner("chat_nested").unwrap(),
            "chat_parent"
        );
        store.delete_chat_session("chat_nested").unwrap();
        assert_eq!(store.chat_worktree_owner("chat_gone").unwrap(), "chat_gone");
        assert!(store.delete_chat_session("chat_parent").is_err());
        assert!(store.get_chat_session("chat_parent").unwrap().is_some());
        store.delete_chat_session("chat_side").unwrap();
        store.delete_chat_session("chat_parent").unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidebar_pages_across_projects_with_ties_and_archive_filter() {
        let dir = std::env::temp_dir().join(format!("orx-store-sidebar-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for n in 0..65 {
            let mut session = chat_session_fixture(&format!("chat_{n:03}"));
            session.project_id = format!("proj_{}", n % 3);
            session.updated_at = 10;
            session.archived = n >= 60;
            store.create_chat_session(&session).unwrap();
        }
        let mut side = chat_session_fixture("side");
        side.side_parent_session_id = Some("chat_000".into());
        side.updated_at = 20;
        store.create_chat_session(&side).unwrap();
        let first = store.list_sidebar_chat_sessions(Some(false), None).unwrap();
        assert_eq!(first.len(), 51);
        assert_eq!(first[0].id, "chat_059");
        let cursor = &first[49];
        let second = store
            .list_sidebar_chat_sessions(Some(false), Some((cursor.updated_at, &cursor.id)))
            .unwrap();
        assert_eq!(second.len(), 10);
        assert_eq!(second[0].id, "chat_009");
        assert_eq!(second.last().unwrap().id, "chat_000");
        assert_eq!(
            store
                .list_sidebar_chat_sessions(Some(true), None)
                .unwrap()
                .len(),
            5
        );
        assert_eq!(
            store.list_sidebar_chat_sessions(None, None).unwrap()[0].id,
            "chat_064"
        );
        assert_eq!(store.count_sidebar_chat_sessions(Some(false)).unwrap(), 60);
        assert_eq!(store.count_sidebar_chat_sessions(Some(true)).unwrap(), 5);
        assert_eq!(store.count_sidebar_chat_sessions(None).unwrap(), 65);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidebar_finds_chats_with_runs_in_flight_by_owner_or_subscription() {
        let dir =
            std::env::temp_dir().join(format!("orx-store-sidebar-runs-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for id in ["owner", "subscriber", "finished", "archived", "idle"] {
            let mut session = chat_session_fixture(id);
            session.archived = id == "archived";
            store.create_chat_session(&session).unwrap();
        }
        store
            .upsert_run(&run_fixture("run_owned", "running", Some("owner")))
            .unwrap();
        store
            .upsert_run(&run_fixture("run_shared", "starting", None))
            .unwrap();
        store.subscribe_run("run_shared", "subscriber", 1).unwrap();
        store
            .upsert_run(&run_fixture("run_done", "done", Some("finished")))
            .unwrap();
        store
            .upsert_run(&run_fixture("run_archived", "starting", Some("archived")))
            .unwrap();

        let ids = |archived| {
            let mut ids: Vec<String> = store
                .sidebar_chat_sessions_at_work(archived, &[])
                .unwrap()
                .into_iter()
                .map(|session| session.id)
                .collect();
            ids.sort();
            ids
        };
        assert_eq!(ids(Some(false)), ["owner", "subscriber"]);
        assert_eq!(ids(Some(true)), ["archived"]);
        assert_eq!(ids(None), ["archived", "owner", "subscriber"]);

        // A chat the server sees working counts too, once and only if it is top-level.
        store
            .create_chat_session(&chat_session_fixture("delegate"))
            .unwrap();
        store
            .record_chat_delegate("delegate", "idle", false)
            .unwrap();
        let live: Vec<String> = store
            .sidebar_chat_sessions_at_work(Some(false), &["idle", "owner", "delegate"])
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert_eq!(live.len(), 3, "{live:?}");
        assert!(live.contains(&"idle".to_string()) && !live.contains(&"delegate".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn title_if_placeholder_respects_provenance() {
        let dir = std::env::temp_dir().join(format!("orx-store-titleph-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for id in ["untitled", "fallback", "renamed", "legacy"] {
            store
                .create_chat_session(&chat_session_fixture(id))
                .unwrap();
        }

        // No title at all (a harness-native title arriving before any user
        // message) → filled.
        assert!(store
            .set_chat_session_title_if_placeholder("untitled", "Generated one")
            .unwrap());
        assert_eq!(
            store
                .get_chat_session("untitled")
                .unwrap()
                .unwrap()
                .title_source
                .as_deref(),
            Some("generated")
        );
        // Already generated → never re-titled.
        assert!(!store
            .set_chat_session_title_if_placeholder("untitled", "Generated two")
            .unwrap());
        assert_eq!(
            store
                .get_chat_session("untitled")
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("Generated one")
        );
        // ...but an explicit Rename still overrides it.
        store
            .set_chat_session_title("untitled", "My name", "user")
            .unwrap();
        let renamed = store.get_chat_session("untitled").unwrap().unwrap();
        assert_eq!(renamed.title.as_deref(), Some("My name"));
        assert_eq!(renamed.title_source.as_deref(), Some("user"));

        // The first-line placeholder → replaced.
        store
            .set_chat_session_title("fallback", "Hey can you look at…", "fallback")
            .unwrap();
        assert!(store
            .set_chat_session_title_if_placeholder("fallback", "Review the parser")
            .unwrap());
        assert_eq!(
            store
                .get_chat_session("fallback")
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("Review the parser")
        );

        // A user Rename → never clobbered, whichever order the race resolves in.
        store
            .set_chat_session_title("renamed", "Mine", "user")
            .unwrap();
        assert!(!store
            .set_chat_session_title_if_placeholder("renamed", "Generated")
            .unwrap());
        assert_eq!(
            store
                .get_chat_session("renamed")
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("Mine")
        );

        // Legacy row: a title with no recorded source is "unknown, don't touch".
        store
            .conn
            .execute(
                "UPDATE chat_sessions SET title = 'Old title' WHERE id = 'legacy'",
                [],
            )
            .unwrap();
        assert!(!store
            .set_chat_session_title_if_placeholder("legacy", "Generated")
            .unwrap());
        assert_eq!(
            store
                .get_chat_session("legacy")
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("Old title")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn news_of_a_turn_names_the_answers_it_overtook() {
        let dir = std::env::temp_dir().join(format!("orx-store-untold-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for id in ["chat_parent", "chat_child"] {
            store
                .create_chat_session(&chat_session_fixture(id))
                .unwrap();
        }
        let finish = |id: &str, created_at: i64| {
            let mut turn = chat_turn_fixture(id, &format!("client-{id}"));
            turn.session_id = "chat_child".into();
            turn.created_at = created_at;
            store.admit_chat_turn(None, &turn).unwrap();
            store.complete_chat_turn(id).unwrap();
        };
        finish("history", 1);
        store
            .subscribe_chat("chat_parent", "chat_child", Some("history"))
            .unwrap();
        finish("one", 2);
        finish("two", 3);

        let ready = store.list_ready_chat_subscriptions().unwrap();
        assert_eq!(ready[0].turn_id, "two");
        assert_eq!(
            store.untold_chat_answers(&ready[0]).unwrap(),
            ["assistant_one"],
            "the subscriber was never told of `one`, and `history` came before it subscribed"
        );
        let told = store
            .claim_chat_subscription("chat_parent", "chat_child", ToldEvent::Turn("two"))
            .unwrap()
            .unwrap();
        store
            .settle_chat_subscription(
                "chat_parent",
                "chat_child",
                &told,
                Some(ToldEvent::Turn("two")),
            )
            .unwrap();
        assert!(
            store
                .claim_chat_subscription("chat_parent", "chat_child", ToldEvent::Turn("one"))
                .unwrap()
                .is_none(),
            "a turn older than the one told cannot rewind the subscription"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chat_subscriptions_tell_each_finished_turn_once_after_the_queue_drains() {
        let dir = std::env::temp_dir().join(format!("orx-store-sub-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for id in ["chat_parent", "chat_child"] {
            store
                .create_chat_session(&chat_session_fixture(id))
                .unwrap();
        }
        store
            .record_chat_delegate("chat_child", "chat_parent", false)
            .unwrap();
        store
            .subscribe_chat("chat_parent", "chat_child", None)
            .unwrap();
        store
            .subscribe_chat("chat_parent", "chat_child", None)
            .unwrap();
        assert_eq!(store.list_chat_subscriptions(None).unwrap().len(), 1);
        let ready = || store.list_ready_chat_subscriptions().unwrap();
        let outstanding = || {
            store
                .list_chat_subscriptions(Some("chat_parent"))
                .unwrap()
                .into_iter()
                .filter(|sub| sub.outstanding)
                .map(|sub| sub.target_session_id)
                .collect::<Vec<_>>()
        };
        let turn = |session: &str, id: &str, created_at: i64| {
            let mut turn = chat_turn_fixture(id, &format!("client-{id}"));
            turn.session_id = session.into();
            turn.created_at = created_at;
            store.admit_chat_turn(None, &turn).unwrap();
        };
        let claim = |ready: &ReadyChatSubscription| {
            store.claim_chat_subscription(
                &ready.subscriber_session_id,
                &ready.target_session_id,
                ToldEvent::Turn(&ready.turn_id),
            )
        };
        let tell = |ready: &ReadyChatSubscription| {
            let token = claim(ready).unwrap().unwrap();
            assert!(store
                .settle_chat_subscription(
                    &ready.subscriber_session_id,
                    &ready.target_session_id,
                    &token,
                    Some(ToldEvent::Turn(&ready.turn_id)),
                )
                .unwrap());
        };

        assert_eq!(
            outstanding(),
            ["chat_child"],
            "a new delegate owes an answer"
        );
        turn("chat_child", "one", 2);
        assert!(ready().is_empty(), "a running turn has nothing to tell");
        store.complete_chat_turn("one").unwrap();
        let first = ready();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].turn_id, "one");
        let token = claim(&first[0]).unwrap().unwrap();
        assert!(claim(&first[0]).unwrap().is_none());
        assert!(ready().is_empty(), "a claimed answer is in flight");
        store
            .settle_chat_subscription("chat_parent", "chat_child", &token, None)
            .unwrap();
        assert_eq!(ready().len(), 1, "an untold answer is retried");
        tell(&first[0]);
        assert!(ready().is_empty(), "each turn is told once");
        assert!(outstanding().is_empty());

        turn("chat_child", "two", 3);
        store.complete_chat_turn("two").unwrap();
        store
            .insert_queued_chat_message(&StoredQueuedChatMessage {
                id: "queued".into(),
                session_id: "chat_child".into(),
                client_turn_id: "client-queued".into(),
                request_hash: "hash".into(),
                payload_json: "{}".into(),
                created_at: 4,
            })
            .unwrap();
        assert!(ready().is_empty(), "a queued message means more work first");
        store.delete_queued_chat_message("queued").unwrap();
        assert_eq!(ready()[0].turn_id, "two");
        tell(&ready()[0]);

        // The child delegates in turn: its turn ending while its own delegate
        // works is not an answer for the parent. An unrelated subscription of
        // the child does not hold its answer back.
        for id in ["chat_grandchild", "chat_elsewhere"] {
            store
                .create_chat_session(&chat_session_fixture(id))
                .unwrap();
            store.subscribe_chat("chat_child", id, None).unwrap();
        }
        store
            .record_chat_delegate("chat_grandchild", "chat_child", false)
            .unwrap();
        turn("chat_child", "three", 5);
        store.complete_chat_turn("three").unwrap();
        assert!(ready().is_empty(), "its delegate has not run yet");
        turn("chat_grandchild", "four", 6);
        assert!(ready().is_empty(), "its delegate is still working");
        store.complete_chat_turn("four").unwrap();
        let waiting = ready();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].subscriber_session_id, "chat_child");
        tell(&waiting[0]);
        assert_eq!(
            ready()[0].turn_id,
            "three",
            "answered, the child's turn is its answer"
        );

        // The user stopped the child telling its parent: neither subscribing
        // again nor unsubscribing first undoes that.
        assert!(store
            .pause_chat_subscription("chat_parent", "chat_child")
            .unwrap());
        assert!(ready()
            .iter()
            .all(|ready| ready.subscriber_session_id != "chat_parent"));
        store.unsubscribe_chat("chat_parent", "chat_child").unwrap();
        store
            .subscribe_chat("chat_parent", "chat_child", None)
            .unwrap();
        assert!(ready()
            .iter()
            .all(|ready| ready.subscriber_session_id != "chat_parent"));

        store.delete_chat_session("chat_child").unwrap();
        assert!(store
            .list_chat_subscriptions(None)
            .unwrap()
            .iter()
            .all(|sub| sub.subscriber_session_id != "chat_child"
                && sub.target_session_id != "chat_child"));
        assert!(store.chat_delegates_of("chat_parent").unwrap().is_empty());
        assert_eq!(
            store.delegation("chat_grandchild").unwrap().parent,
            None,
            "a delegate outliving its delegator is the user's"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delegation_depth_follows_delegate_links_not_side_chats() {
        let dir = std::env::temp_dir().join(format!("orx-store-depth-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let chat = |id: &str, side_parent: Option<&str>| {
            let mut session = chat_session_fixture(id);
            session.side_parent_session_id = side_parent.map(str::to_string);
            store.create_chat_session(&session).unwrap();
        };
        chat("chat_root", None);
        chat("chat_side", Some("chat_root"));
        chat("chat_one", Some("chat_side"));
        chat("chat_two", None);
        store
            .record_chat_delegate("chat_one", "chat_side", true)
            .unwrap();
        store
            .record_chat_delegate("chat_two", "chat_one", false)
            .unwrap();
        store
            .subscribe_chat("chat_root", "chat_side", None)
            .unwrap();
        let at = |id: &str| store.delegation(id).unwrap();
        let user = Delegation {
            depth: 0,
            parent: None,
            may_delegate: true,
        };
        assert_eq!(at("chat_root"), user);
        assert_eq!(
            at("chat_side"),
            user,
            "a side chat the user opened is not a delegate, subscribed or not"
        );
        assert_eq!(
            at("chat_one"),
            Delegation {
                depth: 1,
                parent: Some("chat_side".into()),
                may_delegate: true
            }
        );
        assert_eq!(
            at("chat_two"),
            Delegation {
                depth: 2,
                parent: Some("chat_one".into()),
                may_delegate: false
            },
            "a delegate in its own worktree is still one level deeper"
        );
        assert_eq!(store.chat_worktree_owner("chat_one").unwrap(), "chat_root");
        assert_eq!(store.chat_worktree_owner("chat_two").unwrap(), "chat_two");
        let _ = std::fs::remove_dir_all(dir);
    }
}
