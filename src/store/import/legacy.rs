use rusqlite::{params, Connection};

use crate::error::{Context, Result};
use crate::store::now_ms;

fn migrate_chat_spawns(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'chat_spawns')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(());
    }
    let pending = {
        let mut statement = tx.prepare(
            "SELECT sp.session_id, sp.prompt, sp.requested_at FROM chat_spawns sp
             JOIN chat_sessions s ON s.id = sp.session_id
             WHERE sp.state IN ('pending', 'starting')
               AND NOT EXISTS (SELECT 1 FROM chat_turns t WHERE t.session_id = sp.session_id)
             ORDER BY sp.requested_at, sp.session_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    for (session_id, prompt, requested_at) in pending {
        let parts = {
            let mut statement = tx.prepare("SELECT role, parts_json FROM chat_messages WHERE session_id = ?1 ORDER BY created_at, rowid")?;
            let rows = statement.query_map(params![session_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let brief_recorded = match parts.as_slice() {
            [] => false,
            [(role, parts)] if role == "user" => {
                let parts: Vec<crate::local::chat::WirePart> = serde_json::from_str(parts)?;
                let text = parts
                    .iter()
                    .filter(|part| part.kind == "text")
                    .filter_map(|part| part.text.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if text.trim() != prompt.trim() {
                    continue;
                }
                true
            }
            _ => continue,
        };
        let message = crate::local::chat::legacy_opening_message(
            &session_id,
            prompt,
            requested_at,
            brief_recorded,
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO chat_queued_messages (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![message.id, message.session_id, message.client_turn_id, message.request_hash, message.payload_json, message.created_at],
        )?;
    }
    Ok(())
}

pub(super) fn upgrade(conn: &Connection) -> Result<()> {
    let schema =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    schema.execute_batch(
        "CREATE TABLE IF NOT EXISTS runs (
            id           TEXT PRIMARY KEY,
            experiment_id TEXT NOT NULL,
            project_id   TEXT NOT NULL,
            status       TEXT NOT NULL,
            backend_json TEXT NOT NULL,
            command      TEXT NOT NULL DEFAULT '',
            created_at   INTEGER NOT NULL,
            updated_at   INTEGER NOT NULL,
            ended_at     INTEGER,
            exit_code    INTEGER
        );
        CREATE TABLE IF NOT EXISTS engine_host_auth (
            alias TEXT PRIMARY KEY,
            state_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS engine_hosts (
            alias TEXT NOT NULL,
            root TEXT NOT NULL,
            state_json TEXT NOT NULL,
            PRIMARY KEY(alias, root)
        );
        CREATE TABLE IF NOT EXISTS run_subscriptions (
            run_id TEXT NOT NULL,
            chat_session_id TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY(run_id, chat_session_id)
        );
        CREATE TABLE IF NOT EXISTS run_dismissals (
            chat_session_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            PRIMARY KEY(chat_session_id, run_id)
        );
        CREATE TABLE IF NOT EXISTS run_notices (
            id INTEGER PRIMARY KEY,
            run_id TEXT NOT NULL,
            chat_session_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            dedupe TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            client_turn_id TEXT,
            delivered_at INTEGER,
            delivery_failures INTEGER NOT NULL DEFAULT 0,
            first_failure_at INTEGER,
            next_delivery_at INTEGER,
            delivery_error TEXT,
            retired_at INTEGER,
            UNIQUE(run_id, chat_session_id, dedupe)
        );
        CREATE TABLE IF NOT EXISTS flag_wakes (
            id INTEGER PRIMARY KEY,
            run_id TEXT NOT NULL,
            chat_session_id TEXT NOT NULL,
            flag_id TEXT NOT NULL,
            dedupe TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            client_turn_id TEXT,
            delivered_at INTEGER,
            delivery_failures INTEGER NOT NULL DEFAULT 0,
            first_failure_at INTEGER,
            next_delivery_at INTEGER,
            delivery_error TEXT,
            retired_at INTEGER,
            UNIQUE(run_id, chat_session_id, flag_id, dedupe)
        );
        CREATE TABLE IF NOT EXISTS native_invocation_identities (
            harness TEXT NOT NULL,
            call_id TEXT NOT NULL,
            identity_json TEXT NOT NULL,
            PRIMARY KEY (harness, call_id)
        );
        CREATE TABLE IF NOT EXISTS run_telemetry (
            run_id TEXT PRIMARY KEY,
            identity_json TEXT,
            report_json TEXT
        );
        CREATE TABLE IF NOT EXISTS telemetry_pending_events (
            event_id TEXT PRIMARY KEY,
            payload_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS native_usage_totals (
            harness TEXT NOT NULL,
            native_scope TEXT NOT NULL,
            totals_json TEXT NOT NULL,
            PRIMARY KEY (harness, native_scope)
        );
        CREATE TABLE IF NOT EXISTS native_usage_baselines (
            execution_id TEXT NOT NULL,
            prefix TEXT NOT NULL,
            totals_json TEXT,
            PRIMARY KEY (execution_id, prefix)
        );
        CREATE TABLE IF NOT EXISTS chat_usage_executions (
            execution_id TEXT PRIMARY KEY,
            turn_id TEXT NOT NULL,
            harness TEXT NOT NULL,
            report_id TEXT NOT NULL,
            suppressed INTEGER NOT NULL,
            outcome TEXT
        );
        CREATE TABLE IF NOT EXISTS chat_usage_samples (
            execution_id TEXT NOT NULL,
            sample_id TEXT NOT NULL,
            harness TEXT NOT NULL,
            model TEXT,
            provider TEXT,
            usage_json TEXT NOT NULL,
            complete INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (execution_id, sample_id)
        );
        CREATE TABLE IF NOT EXISTS local_projects (
            id              TEXT PRIMARY KEY,
            name            TEXT NOT NULL,
            slug            TEXT NOT NULL UNIQUE,
            github_owner    TEXT NOT NULL,
            github_repo     TEXT NOT NULL,
            github_sync_enabled INTEGER NOT NULL DEFAULT 1,
            baseline_branch TEXT NOT NULL DEFAULT 'main',
            repo_path       TEXT NOT NULL,
            run_command     TEXT,
            paper_id        TEXT,
            created_at      INTEGER NOT NULL,
            updated_at      INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS local_experiments (
            id                   TEXT PRIMARY KEY,
            project_id           TEXT NOT NULL,
            parent_experiment_id TEXT,
            slug                 TEXT NOT NULL,
            branch_name          TEXT NOT NULL,
            title                TEXT,
            description          TEXT,
            run_command          TEXT NOT NULL,
            agent_status         TEXT NOT NULL DEFAULT 'idle',
            created_at           INTEGER NOT NULL,
            updated_at           INTEGER NOT NULL,
            chat_session_id      TEXT,
            archived             INTEGER NOT NULL DEFAULT 0,
            UNIQUE(project_id, slug)
        );
        CREATE TABLE IF NOT EXISTS chat_sessions (
            id                TEXT PRIMARY KEY,
            project_id        TEXT NOT NULL,
            harness           TEXT NOT NULL,
            native_session_id TEXT,
            title             TEXT,
            title_source      TEXT,
            model             TEXT,
            service_tier      TEXT,
            permission_mode   TEXT,
            plan_mode         INTEGER NOT NULL DEFAULT 0,
            plan_reset_pending INTEGER NOT NULL DEFAULT 0,
            reasoning_level   TEXT,
            archived          INTEGER NOT NULL DEFAULT 0,
            context_usage_json TEXT,
            bootstrap_context TEXT,
            created_at        INTEGER NOT NULL,
            updated_at        INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_messages (
            id         TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            role       TEXT NOT NULL,
            parts_json TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            parent_id                TEXT,
            base_native_session_id   TEXT,
            result_native_session_id TEXT
        );
        CREATE TABLE IF NOT EXISTS chat_turns (
            id                   TEXT PRIMARY KEY,
            session_id           TEXT NOT NULL,
            user_message_id      TEXT,
            assistant_message_id TEXT NOT NULL,
            client_turn_id       TEXT NOT NULL,
            request_hash         TEXT NOT NULL,
            prepared_input       TEXT NOT NULL,
            settings_json        TEXT NOT NULL,
            state                TEXT NOT NULL,
            delivery_state       TEXT NOT NULL,
            attempt_count        INTEGER NOT NULL DEFAULT 0,
            next_retry_at        INTEGER,
            error_kind           TEXT,
            error_message        TEXT,
            recovery_action      TEXT,
            recovered_by_turn_id TEXT,
            created_at           INTEGER NOT NULL,
            updated_at           INTEGER NOT NULL,
            UNIQUE(session_id, client_turn_id)
        );
        CREATE TABLE IF NOT EXISTS chat_steer_receipts (
            session_id TEXT NOT NULL,
            client_turn_id TEXT NOT NULL,
            request_hash TEXT NOT NULL,
            delivered INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (session_id, client_turn_id)
        );
        CREATE TABLE IF NOT EXISTS chat_queued_messages (
            id             TEXT PRIMARY KEY,
            session_id     TEXT NOT NULL,
            client_turn_id TEXT NOT NULL,
            request_hash   TEXT NOT NULL,
            payload_json   TEXT NOT NULL,
            created_at     INTEGER NOT NULL,
            UNIQUE(session_id, client_turn_id)
        );
        CREATE TABLE IF NOT EXISTS usage_limits (
            harness     TEXT NOT NULL,
            profile     TEXT NOT NULL DEFAULT '',
            reset_at    INTEGER NOT NULL,
            since       INTEGER NOT NULL,
            PRIMARY KEY(harness, profile)
        );
        CREATE TABLE IF NOT EXISTS chat_limit_timer_stops (
            session_id TEXT PRIMARY KEY,
            stopped_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_run_wakeups (
            run_id          TEXT NOT NULL,
            chat_session_id TEXT NOT NULL,
            requested_at    INTEGER NOT NULL,
            state           TEXT NOT NULL DEFAULT 'pending',
            claim_token     TEXT,
            claimed_at      INTEGER,
            delivered_at    INTEGER,
            monitoring_alerted INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(run_id, chat_session_id)
        );
        CREATE TABLE IF NOT EXISTS chat_delegates (
            session_id        TEXT PRIMARY KEY,
            parent_session_id TEXT NOT NULL,
            may_delegate      INTEGER NOT NULL,
            created_at        INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_subscriptions (
            subscriber_session_id TEXT NOT NULL,
            target_session_id     TEXT NOT NULL,
            created_at            INTEGER NOT NULL,
            paused                INTEGER NOT NULL DEFAULT 0,
            told_turn_id          TEXT,
            told_prompt_id        TEXT,
            claim_token           TEXT,
            claimed_at            INTEGER,
            PRIMARY KEY (subscriber_session_id, target_session_id)
        );
        CREATE TABLE IF NOT EXISTS chat_project_moves (
            session_id   TEXT PRIMARY KEY,
            name         TEXT NOT NULL,
            path         TEXT NOT NULL,
            requested_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS project_moves_in_flight (
            project_id TEXT PRIMARY KEY,
            state_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_turn_checkpoints (
            turn_id    TEXT PRIMARY KEY,
            keep_id    TEXT NOT NULL,
            offset     INTEGER NOT NULL,
            state_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS ssh_host_tests (
            host      TEXT PRIMARY KEY,
            reachable INTEGER NOT NULL,
            git_found INTEGER NOT NULL,
            tools_found INTEGER NOT NULL DEFAULT 0,
            missing_tools TEXT NOT NULL DEFAULT '',
            error     TEXT,
            tested_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS remote_cleanups (
            run_id          TEXT PRIMARY KEY,
            backend_json    TEXT NOT NULL,
            deleted         INTEGER NOT NULL,
            attempts        INTEGER NOT NULL DEFAULT 0,
            next_attempt_at INTEGER NOT NULL,
            last_error      TEXT
        );
        CREATE TABLE IF NOT EXISTS log_collections (
            run_id          TEXT PRIMARY KEY,
            collected       INTEGER NOT NULL DEFAULT 0,
            done            INTEGER NOT NULL DEFAULT 0,
            attempts        INTEGER NOT NULL DEFAULT 0,
            next_attempt_at INTEGER NOT NULL DEFAULT 0,
            last_error      TEXT
        );
        CREATE TABLE IF NOT EXISTS run_monitor_state (
            run_id TEXT PRIMARY KEY,
            state_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS run_monitor_events (
            run_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            kind TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            body_json TEXT NOT NULL,
            PRIMARY KEY (run_id, seq)
        );
        CREATE TABLE IF NOT EXISTS watch_looks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_session_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            state TEXT NOT NULL,
            reason TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            done_at INTEGER,
            summary_template TEXT,
            summary_text TEXT,
            usage_json TEXT,
            error TEXT
        );
        CREATE TABLE IF NOT EXISTS watch_look_runs (
            look_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            key TEXT NOT NULL,
            role TEXT NOT NULL,
            result TEXT,
            template TEXT,
            text TEXT,
            whole REAL,
            basis_json TEXT,
            cursor_json TEXT,
            PRIMARY KEY(look_id, run_id)
        );
        CREATE TABLE IF NOT EXISTS watch_auth_refusals (
            harness TEXT NOT NULL,
            profile TEXT NOT NULL,
            revision TEXT NOT NULL,
            PRIMARY KEY (harness, profile)
        );
        CREATE TABLE IF NOT EXISTS chat_watch_models (
            chat_session_id TEXT PRIMARY KEY,
            route           TEXT
        );
        CREATE TABLE IF NOT EXISTS watch_counts (
            run_id TEXT NOT NULL,
            pattern TEXT NOT NULL,
            lines INTEGER NOT NULL,
            offset INTEGER NOT NULL,
            ident TEXT NOT NULL,
            PRIMARY KEY(run_id, pattern)
        );
        CREATE TABLE IF NOT EXISTS signal_collections (
            run_id TEXT PRIMARY KEY,
            done INTEGER NOT NULL DEFAULT 0,
            refold INTEGER NOT NULL DEFAULT 0,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_attempt_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS remote_source_sweeps (
            host   TEXT NOT NULL,
            root   TEXT NOT NULL,
            due_at INTEGER NOT NULL,
            PRIMARY KEY (host, root)
        );
        CREATE TABLE IF NOT EXISTS overleaf_links (
            project_id TEXT NOT NULL,
            tex_path   TEXT NOT NULL,
            overleaf_project_id TEXT NOT NULL,
            host       TEXT NOT NULL,
            head       TEXT NOT NULL DEFAULT '',
            baseline   TEXT NOT NULL DEFAULT '{}',
            root       TEXT NOT NULL DEFAULT '',
            PRIMARY KEY (project_id, tex_path)
        );
        CREATE TABLE IF NOT EXISTS acp_sessions (
            session_id TEXT PRIMARY KEY REFERENCES chat_sessions(id) ON DELETE CASCADE,
            launch_json TEXT NOT NULL,
            configuration_json TEXT NOT NULL DEFAULT '[]'
        );
        CREATE TABLE IF NOT EXISTS project_env_vars (
            project_id  TEXT NOT NULL,
            key         TEXT NOT NULL,
            value       TEXT NOT NULL,
            description TEXT,
            created_at  INTEGER NOT NULL,
            PRIMARY KEY (project_id, key)
        );
        CREATE TABLE IF NOT EXISTS env_var_descriptions (
            key         TEXT PRIMARY KEY,
            description TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_report_versions (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_session_id TEXT NOT NULL,
            written_at      INTEGER NOT NULL,
            body            TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chat_reports (
            chat_session_id TEXT PRIMARY KEY,
            enabled         INTEGER,
            confirmed_at    INTEGER,
            error           TEXT,
            error_at        INTEGER,
            due_at          INTEGER,
            turn_due_at     INTEGER
        );
        CREATE TABLE IF NOT EXISTS dismissed_announcements (
            id TEXT PRIMARY KEY
        );
        CREATE TABLE IF NOT EXISTS chat_report_notes (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_session_id TEXT NOT NULL,
            note            TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS ui_state (
            id                       INTEGER PRIMARY KEY CHECK (id = 1),
            onboarding_completed     INTEGER NOT NULL DEFAULT 0,
            tour_completed           INTEGER NOT NULL DEFAULT 0,
            preferred_harness        TEXT,
            preferred_model          TEXT,
            preferred_service_tier   TEXT,
            preferred_permission_mode TEXT,
            preferred_reasoning_level TEXT
        );
        CREATE TABLE IF NOT EXISTS swarms (
            id                     TEXT PRIMARY KEY,
            project_id             TEXT NOT NULL,
            session_id             TEXT NOT NULL UNIQUE,
            title                  TEXT NOT NULL,
            goal                   TEXT NOT NULL,
            status                 TEXT NOT NULL DEFAULT 'running',
            config_json            TEXT NOT NULL,
            user_last_read_post_id INTEGER NOT NULL DEFAULT 0,
            started_at             INTEGER NOT NULL,
            ends_at                INTEGER,
            ended_at               INTEGER,
            stop_reason                 TEXT,
            created_at                  INTEGER NOT NULL,
            updated_at                  INTEGER NOT NULL,
            companion_session_id        TEXT,
            companion_last_read_post_id INTEGER NOT NULL DEFAULT 0,
            checkin_interval_ms         INTEGER,
            checkin_paused              INTEGER NOT NULL DEFAULT 0,
            next_checkin_at             INTEGER,
            last_checkin_at             INTEGER
        );
        CREATE TABLE IF NOT EXISTS swarm_members (
            id                 TEXT PRIMARY KEY,
            swarm_id           TEXT NOT NULL,
            session_id         TEXT NOT NULL UNIQUE,
            name               TEXT NOT NULL,
            shape              TEXT NOT NULL,
            tone               TEXT NOT NULL,
            harness            TEXT NOT NULL,
            profile_id         TEXT,
            model              TEXT NOT NULL,
            reasoning_level    TEXT,
            status_line        TEXT NOT NULL DEFAULT '',
            last_read_post_id  INTEGER NOT NULL DEFAULT 0,
            last_woken_post_id INTEGER NOT NULL DEFAULT 0,
            review_count       INTEGER NOT NULL DEFAULT 0,
            last_reviewed_at   INTEGER,
            created_at         INTEGER NOT NULL,
            UNIQUE(swarm_id, name)
        );
        CREATE TABLE IF NOT EXISTS swarm_posts (
            id               INTEGER PRIMARY KEY AUTOINCREMENT,
            swarm_id         TEXT NOT NULL,
            author_kind      TEXT NOT NULL,
            author_member_id TEXT,
            reply_to_post_id INTEGER,
            body             TEXT NOT NULL,
            meta_json        TEXT,
            created_at       INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS swarm_mentions (
            post_id  INTEGER NOT NULL,
            swarm_id TEXT NOT NULL,
            target   TEXT NOT NULL,
            PRIMARY KEY (post_id, target)
        );
        CREATE TABLE IF NOT EXISTS swarm_run_posts (
            swarm_id TEXT NOT NULL,
            run_id   TEXT NOT NULL,
            phase    TEXT NOT NULL,
            post_id  INTEGER NOT NULL,
            PRIMARY KEY (swarm_id, run_id, phase)
        );",
    )?;
    for ddl in [
        "ALTER TABLE native_invocation_identities ADD COLUMN session_id TEXT",
        "ALTER TABLE native_invocation_identities ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chat_usage_samples ADD COLUMN complete INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE runs ADD COLUMN commit_sha TEXT",
        "ALTER TABLE runs ADD COLUMN result_markdown TEXT",
        "ALTER TABLE runs ADD COLUMN cancel_requested INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chat_reports ADD COLUMN read_version INTEGER",
        "ALTER TABLE runs ADD COLUMN chat_session_id TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN permission_mode TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN service_tier TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN plan_mode INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chat_sessions ADD COLUMN plan_reset_pending INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chat_sessions ADD COLUMN reasoning_level TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chat_sessions ADD COLUMN context_usage_json TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN bootstrap_context TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN title_source TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN lit_sources_json TEXT",
        "ALTER TABLE local_projects ADD COLUMN paper_id TEXT",
        "ALTER TABLE local_projects ADD COLUMN github_sync_enabled INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE local_projects ADD COLUMN workspace_state_json TEXT",
        "ALTER TABLE local_projects ADD COLUMN icon_json TEXT",
        "ALTER TABLE local_projects ADD COLUMN settings_json TEXT",
        "ALTER TABLE local_projects ADD COLUMN proposal_id TEXT",
        "ALTER TABLE chat_project_moves ADD COLUMN proposal_id TEXT",
        "ALTER TABLE chat_project_moves ADD COLUMN scratch INTEGER",
        "ALTER TABLE local_experiments ADD COLUMN chat_session_id TEXT",
        "ALTER TABLE local_experiments ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE local_experiments ADD COLUMN run_monitor_json TEXT",
        "ALTER TABLE ssh_host_tests ADD COLUMN tools_found INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE ssh_host_tests ADD COLUMN missing_tools TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE chat_run_wakeups ADD COLUMN state TEXT NOT NULL DEFAULT 'pending'",
        "ALTER TABLE chat_run_wakeups ADD COLUMN engine_migrated INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chat_messages ADD COLUMN parent_id TEXT",
        "ALTER TABLE chat_messages ADD COLUMN base_native_session_id TEXT",
        "ALTER TABLE chat_messages ADD COLUMN result_native_session_id TEXT",
        "ALTER TABLE chat_messages ADD COLUMN native_harness TEXT",
        "ALTER TABLE chat_messages ADD COLUMN result_native_message_id TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN native_fork_at TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN active_leaf_id TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN goal TEXT",
        "ALTER TABLE chat_turns ADD COLUMN flag_input TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN side_parent_session_id TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN side_parent_leaf_id TEXT",
        "ALTER TABLE ui_state ADD COLUMN preferred_service_tier TEXT",
        "ALTER TABLE ui_state ADD COLUMN workspace_state_json TEXT",
        "ALTER TABLE ui_state ADD COLUMN nested_delegation INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE ui_state ADD COLUMN run_banner TEXT NOT NULL DEFAULT 'strip'",
        "ALTER TABLE ui_state ADD COLUMN run_watching INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE chat_messages ADD COLUMN completed_at INTEGER",
        "ALTER TABLE runs ADD COLUMN cancel_reason TEXT",
        "ALTER TABLE runs ADD COLUMN cancel_unconfirmed TEXT",
        "ALTER TABLE runs ADD COLUMN contact TEXT",
        "ALTER TABLE runs ADD COLUMN spec_digest TEXT",
        "ALTER TABLE runs ADD COLUMN submission_attempt INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE runs ADD COLUMN submission_fence TEXT",
        "ALTER TABLE runs ADD COLUMN cancel_accepted_at INTEGER",
        "ALTER TABLE runs ADD COLUMN launch_spec TEXT",
        "ALTER TABLE runs ADD COLUMN notify_cursor TEXT",
        "ALTER TABLE runs ADD COLUMN started_at INTEGER",
        "ALTER TABLE ui_state ADD COLUMN opencode_free_models INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE ui_state ADD COLUMN opencode_review_model TEXT",
        "ALTER TABLE chat_sessions ADD COLUMN profile_id TEXT",
        "ALTER TABLE ui_state ADD COLUMN preferred_profile TEXT",
        "ALTER TABLE ui_state ADD COLUMN favorite_models TEXT",
        "ALTER TABLE ui_state ADD COLUMN hidden_models TEXT",
        "ALTER TABLE ui_state ADD COLUMN hidden_agents TEXT",
        "ALTER TABLE ui_state ADD COLUMN model_section_order TEXT",
        "ALTER TABLE ui_state ADD COLUMN collapsed_model_sections TEXT",
        "ALTER TABLE ui_state ADD COLUMN model_sightings TEXT",
        "ALTER TABLE runs ADD COLUMN waiting_reason TEXT",
        "ALTER TABLE runs ADD COLUMN price_json TEXT",
        "ALTER TABLE runs ADD COLUMN billed_json TEXT",
        "ALTER TABLE runs ADD COLUMN monitor_config_json TEXT",
        "ALTER TABLE runs ADD COLUMN stop_context_json TEXT",
        "ALTER TABLE chat_usage_samples ADD COLUMN cost_micros INTEGER",
        "ALTER TABLE chat_usage_samples ADD COLUMN cost_currency TEXT",
        "ALTER TABLE chat_usage_samples ADD COLUMN recorded_at INTEGER",
        "ALTER TABLE ui_state ADD COLUMN seen_nudges TEXT",
        "ALTER TABLE ui_state ADD COLUMN created_at INTEGER",
        "ALTER TABLE chat_turns ADD COLUMN restart_retried INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE ui_state ADD COLUMN status_for_new_chats INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE ui_state ADD COLUMN machine_icon TEXT",
        "ALTER TABLE ui_state ADD COLUMN machine_names TEXT",
    ] {
        if let Err(error) = schema.execute(ddl, []) {
            if !matches!(
                &error,
                rusqlite::Error::SqliteFailure(_, Some(message))
                    if message.starts_with("duplicate column name:")
            ) {
                return Err(error)
                    .with_context(|| format!("Could not apply database update {ddl}"));
            }
        }
    }
    let cleanup_guard_installed: bool = schema.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema
                        WHERE type = 'trigger' AND name = 'protect_remote_cleanup')",
        [],
        |row| row.get(0),
    )?;
    if !cleanup_guard_installed {
        schema.execute_batch(
            "INSERT INTO signal_collections (run_id)
             SELECT runs.id FROM log_collections JOIN runs ON runs.id = log_collections.run_id
             WHERE log_collections.done = 0
               AND CASE WHEN json_valid(backend_json) THEN
                   json_extract(backend_json, '$.kind') IN ('ssh_job', 'slurm_job')
                   OR json_extract(backend_json, '$.handle.type') IN ('Ssh', 'Slurm') END
             ON CONFLICT(run_id) DO NOTHING;
             DELETE FROM remote_cleanups WHERE deleted = 0 AND (
                 EXISTS (SELECT 1 FROM log_collections
                         WHERE run_id = remote_cleanups.run_id AND done = 0)
                 OR EXISTS (SELECT 1 FROM signal_collections
                            WHERE run_id = remote_cleanups.run_id AND done = 0));",
        )?;
    }
    schema.execute(
        "DELETE FROM ssh_host_tests
         WHERE reachable = 1 AND tools_found = 0 AND missing_tools = ''",
        [],
    )?;
    migrate_chat_spawns(&schema)?;
    let schema_version: i64 = schema.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if schema_version < 1 {
        schema.execute(
            "UPDATE chat_messages AS m SET parent_id = (
                 SELECT p.id FROM chat_messages p
                 WHERE p.session_id = m.session_id
                   AND (p.created_at, p.rowid) < (m.created_at, m.rowid)
                 ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1
             ) WHERE m.parent_id IS NULL",
            [],
        )?;
        schema.execute(
            "UPDATE chat_sessions SET active_leaf_id = (
                 SELECT m.id FROM chat_messages m WHERE m.session_id = chat_sessions.id
                 ORDER BY m.created_at DESC, m.rowid DESC LIMIT 1
             ) WHERE active_leaf_id IS NULL",
            [],
        )?;
        schema.execute(
            "UPDATE chat_messages SET result_native_session_id = (
                 SELECT s.native_session_id FROM chat_sessions s WHERE s.id = session_id
             ) WHERE id IN (
                 SELECT active_leaf_id FROM chat_sessions WHERE active_leaf_id IS NOT NULL
             )",
            [],
        )?;
    }
    schema.execute(
        "UPDATE chat_sessions
         SET plan_mode = 1, permission_mode = 'ask'
         WHERE harness = 'codex' AND permission_mode = 'plan'",
        [],
    )?;
    schema.execute(
        "UPDATE chat_sessions
         SET plan_mode = 1, permission_mode = 'auto-approve'
         WHERE harness = 'opencode' AND permission_mode = 'plan'",
        [],
    )?;
    for (harness, old, new) in [
        ("claude-code", "ask", "manual"),
        ("claude-code", "default", "manual"),
        ("claude-code", "accept-edits", "acceptEdits"),
        ("claude-code", "bypass", "bypassPermissions"),
        ("codex", "auto", "approve-for-me"),
        ("codex", "bypass", "full-access"),
        ("codex", "accept-edits", "ask"),
        ("codex", "acceptEdits", "ask"),
        ("opencode", "default", "auto-approve"),
        ("opencode", "bypass", "auto-approve"),
        ("opencode", "ask", "auto-approve"),
        ("opencode", "accept-edits", "auto-approve"),
        ("opencode", "acceptEdits", "auto-approve"),
    ] {
        schema.execute(
            "UPDATE chat_sessions SET permission_mode = ?3
             WHERE harness = ?1 AND permission_mode = ?2",
            params![harness, old, new],
        )?;
    }
    schema.execute(
        "UPDATE chat_sessions SET permission_mode = 'auto'
         WHERE harness = 'claude-code'
           AND (permission_mode IS NULL OR permission_mode NOT IN
                ('manual', 'acceptEdits', 'plan', 'auto', 'bypassPermissions'))",
        [],
    )?;
    schema.execute(
        "UPDATE chat_sessions SET permission_mode = 'approve-for-me'
         WHERE harness = 'codex'
           AND (permission_mode IS NULL OR permission_mode NOT IN
                ('ask', 'approve-for-me', 'full-access'))",
        [],
    )?;
    schema.execute(
        "UPDATE chat_sessions SET permission_mode = 'auto-approve'
         WHERE harness = 'opencode'
           AND (permission_mode IS NULL OR permission_mode NOT IN
                ('manual', 'auto', 'auto-approve'))",
        [],
    )?;
    schema.execute(
        "INSERT OR IGNORE INTO ui_state (
             id, onboarding_completed, tour_completed,
             preferred_harness, preferred_model,
             preferred_service_tier, preferred_permission_mode, preferred_reasoning_level,
             created_at
         )
         SELECT 1,
                EXISTS(SELECT 1 FROM local_projects),
                EXISTS(SELECT 1 FROM local_projects),
                harness, model, service_tier, permission_mode, reasoning_level,
                ?1
         FROM (SELECT 1) seed
         LEFT JOIN chat_sessions ON chat_sessions.id = (
             SELECT id FROM chat_sessions ORDER BY updated_at DESC LIMIT 1
         )",
        [now_ms()],
    )?;
    schema.execute(
        "UPDATE ui_state SET preferred_permission_mode = 'ask'
         WHERE preferred_harness = 'codex' AND preferred_permission_mode = 'plan'",
        [],
    )?;
    schema.execute(
        "UPDATE ui_state SET preferred_permission_mode = 'auto-approve'
         WHERE preferred_harness = 'opencode' AND preferred_permission_mode = 'plan'",
        [],
    )?;
    schema.execute(
        "UPDATE ui_state SET preferred_permission_mode = 'auto'
         WHERE preferred_harness = 'claude-code' AND preferred_permission_mode = 'plan'",
        [],
    )?;
    for (harness, old, new) in [
        ("claude-code", "ask", "manual"),
        ("claude-code", "default", "manual"),
        ("claude-code", "accept-edits", "acceptEdits"),
        ("claude-code", "bypass", "bypassPermissions"),
        ("codex", "auto", "approve-for-me"),
        ("codex", "bypass", "full-access"),
        ("opencode", "default", "auto-approve"),
        ("opencode", "bypass", "auto-approve"),
    ] {
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = ?3
             WHERE preferred_harness = ?1 AND preferred_permission_mode = ?2",
            params![harness, old, new],
        )?;
    }
    schema.execute(
        "UPDATE ui_state SET preferred_permission_mode = 'auto'
         WHERE preferred_harness = 'claude-code'
           AND preferred_permission_mode NOT IN
               ('manual', 'acceptEdits', 'plan', 'auto', 'bypassPermissions')",
        [],
    )?;
    schema.execute(
        "UPDATE ui_state SET preferred_permission_mode = 'approve-for-me'
         WHERE preferred_harness = 'codex'
           AND preferred_permission_mode NOT IN ('ask', 'approve-for-me', 'full-access')",
        [],
    )?;
    schema.execute(
        "UPDATE ui_state SET preferred_permission_mode = 'auto-approve'
         WHERE preferred_harness = 'opencode'
           AND preferred_permission_mode NOT IN ('manual', 'auto', 'auto-approve')",
        [],
    )?;
    // NOTE: `reasoning_level` deliberately has NO migration for issue #123,
    // unlike the permission modes above. Rows written by older builds carry
    // an implicit effort (`high`), but every value the old builds wrote is
    // still a value the picker offers, so a blanket reset here would be
    // indistinguishable from — and would silently destroy — a level the user
    // just chose, on the very next open. That is the failure mode the NOTE
    // above warns about. Stale levels are reconciled where the information
    // to do it safely exists: `reconcileReasoning` in `ui/src/api.ts` drops
    // one the selected model doesn't offer, and each harness's mapper drops
    // it again before it can reach a CLI.
    schema.commit()?;
    Ok(())
}
