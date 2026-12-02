use super::*;

/// The schema this build sets up, recorded in `store_metadata` once a store has it.
const SCHEMA: i64 = match i64::from_str_radix(env!("ORX_STORE_SCHEMA"), 10) {
    Ok(schema) => schema,
    Err(_) => panic!("ORX_STORE_SCHEMA is not an integer"),
};

pub(super) fn check_reader_floor(conn: &Connection) -> Result<()> {
    let has_floor: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'store_metadata')",
        [],
        |row| row.get(0),
    )?;
    if has_floor {
        let floor: Option<i64> = conn
            .query_row(
                "SELECT value FROM store_metadata WHERE key = 'min_reader_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(floor) = floor.filter(|floor| *floor > 1) {
            return Err(anyhow!("This database requires a newer OpenResearch reader (min_reader_version {}). Update orx before opening it.", floor));
        }
    }
    Ok(())
}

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
        let leased: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_turn_leases WHERE chat_session_id = ?1 AND heartbeat_at > ?2)",
            params![session_id, expired_before(CHAT_TURN_LEASE_TTL)], |row| row.get(0),
        )?;
        if leased {
            return Err(anyhow!(
                "Stop the older OpenResearch process before migrating its pending agent chats."
            ));
        }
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
    tx.execute_batch("DROP TABLE chat_spawns")?;
    Ok(())
}

impl Store {
    pub(super) fn open_at_with_move_lock(
        dir: PathBuf,
        data_dir_move_lock_path: PathBuf,
        busy_timeout: Duration,
    ) -> Result<Self> {
        crate::paths::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // SQLite and its sidecars contain scoped rental capabilities.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        crate::paths::create_dir_all(&dir.join("run-logs"))?;
        let conn = Connection::open(dir.join("orx.db"))?;
        let opened_at = std::time::Instant::now();
        conn.busy_timeout(busy_timeout)?;
        check_reader_floor(&conn)?;
        // WAL conversion can return SQLITE_BUSY without invoking SQLite's busy handler.
        conn.busy_timeout(busy_timeout.saturating_sub(opened_at.elapsed()))?;
        let mut delay = Duration::from_millis(1);
        while let Err(error) = conn.pragma_update(None, "journal_mode", "WAL") {
            let remaining = busy_timeout.saturating_sub(opened_at.elapsed());
            if remaining.is_zero()
                || error.sqlite_error_code() != Some(rusqlite::ErrorCode::DatabaseBusy)
            {
                return Err(error).with_context(|| {
                    format!(
                        "Could not prepare the database at {}. Try again.",
                        dir.join("orx.db").display()
                    )
                });
            }
            std::thread::sleep(delay.min(remaining));
            conn.busy_timeout(busy_timeout.saturating_sub(opened_at.elapsed()))?;
            delay = (delay * 2).min(Duration::from_millis(50));
        }
        conn.busy_timeout(busy_timeout.saturating_sub(opened_at.elapsed()))?;
        // WAL mode is crash-safe with NORMAL: commits skip per-write fsync and rely on checkpoints.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // Schemas only grow, so a store this build already set up needs no write lock to open,
        // unless an older build recreated a retired table that setup folds in and drops.
        let has_metadata: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'store_metadata')",
            [],
            |row| row.get(0),
        )?;
        let set_up: bool = has_metadata
            && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM store_metadata WHERE key = 'schema' AND value = ?1)
                    AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'chat_spawns')",
                params![SCHEMA],
                |row| row.get(0),
            )?;
        if set_up {
            conn.busy_timeout(busy_timeout)?;
            return Ok(Self {
                conn,
                data_dir: dir,
                data_dir_move_lock_path,
            });
        }
        let schema =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        schema.execute_batch(
            "CREATE TABLE IF NOT EXISTS store_metadata (
                key TEXT PRIMARY KEY,
                value INTEGER NOT NULL
            );
            INSERT OR IGNORE INTO store_metadata (key, value) VALUES ('min_reader_version', 1);
            CREATE TABLE IF NOT EXISTS runs (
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
            CREATE INDEX IF NOT EXISTS idx_run_notices_pending
                ON run_notices(chat_session_id, client_turn_id, id) WHERE delivered_at IS NULL;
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
            CREATE INDEX IF NOT EXISTS idx_flag_wakes_pending
                ON flag_wakes(chat_session_id, client_turn_id, id)
                WHERE delivered_at IS NULL AND retired_at IS NULL;
            CREATE VIEW IF NOT EXISTS pending_chat_run_outbox AS
                SELECT id, run_id, chat_session_id, kind, dedupe, body, created_at,
                       client_turn_id, next_delivery_at, 0 AS is_flag
                FROM run_notices WHERE delivered_at IS NULL AND retired_at IS NULL
                UNION ALL
                SELECT id, run_id, chat_session_id, NULL, dedupe, body, created_at,
                       client_turn_id, next_delivery_at, 1
                FROM flag_wakes w WHERE delivered_at IS NULL AND retired_at IS NULL
                  AND w.dedupe NOT GLOB 'resume:*'
                  AND (w.client_turn_id IS NULL OR w.client_turn_id GLOB 'flag-wake:*')
                  AND (EXISTS (
                      SELECT 1 FROM chat_turns t WHERE t.session_id = w.chat_session_id
                        AND t.client_turn_id = w.client_turn_id
                  ) OR (NOT EXISTS (
                      SELECT 1 FROM run_notices n
                      WHERE n.run_id = w.run_id AND n.chat_session_id = w.chat_session_id
                        AND n.kind = 'terminal' AND n.delivered_at IS NULL AND n.retired_at IS NULL
                  ) AND NOT EXISTS (
                      SELECT 1 FROM legacy_watches l JOIN runs r ON r.id = l.run_id
                      WHERE l.run_id = w.run_id AND r.status IN ('done', 'failed', 'lost')
                  )));
            CREATE TABLE IF NOT EXISTS legacy_watches (
                run_id TEXT PRIMARY KEY,
                seen_status TEXT,
                seen_updated_at INTEGER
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
            DROP TABLE IF EXISTS local_reports;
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
                parent_session_id TEXT,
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
            CREATE INDEX IF NOT EXISTS idx_chat_messages_session
                ON chat_messages(session_id, created_at);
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
            CREATE INDEX IF NOT EXISTS idx_chat_turns_session
                ON chat_turns(session_id, created_at);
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
            CREATE INDEX IF NOT EXISTS idx_chat_queued_messages_session
                ON chat_queued_messages(session_id, created_at);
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
            CREATE INDEX IF NOT EXISTS idx_chat_run_wakeups_requested
                ON chat_run_wakeups(requested_at);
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
            CREATE INDEX IF NOT EXISTS idx_chat_subscriptions_target
                ON chat_subscriptions(target_session_id);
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
            CREATE TABLE IF NOT EXISTS chat_turn_leases (
                chat_session_id TEXT PRIMARY KEY,
                claim_token     TEXT NOT NULL,
                heartbeat_at    INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_turn_checkpoints (
                turn_id    TEXT PRIMARY KEY,
                keep_id    TEXT NOT NULL,
                offset     INTEGER NOT NULL,
                state_json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS chat_turn_checkpoints_end
            AFTER UPDATE OF state ON chat_turns
            WHEN NEW.state NOT IN ('preparing', 'retrying', 'running')
            BEGIN
                DELETE FROM chat_turn_checkpoints WHERE turn_id = NEW.id;
            END;
            CREATE TRIGGER IF NOT EXISTS chat_turn_checkpoints_gone
            AFTER DELETE ON chat_turns
            BEGIN
                DELETE FROM chat_turn_checkpoints WHERE turn_id = OLD.id;
            END;
            CREATE TABLE IF NOT EXISTS data_dir_move_lease (
                id           INTEGER PRIMARY KEY CHECK (id = 1),
                claim_token  TEXT NOT NULL,
                heartbeat_at INTEGER NOT NULL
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
            CREATE INDEX IF NOT EXISTS idx_watch_looks_chat ON watch_looks(chat_session_id, created_at);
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
            CREATE INDEX IF NOT EXISTS idx_watch_look_runs_run ON watch_look_runs(run_id, look_id);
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
            CREATE INDEX IF NOT EXISTS idx_chat_report_versions_chat
                ON chat_report_versions(chat_session_id, id);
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
            CREATE INDEX IF NOT EXISTS idx_chat_report_notes_chat
                ON chat_report_notes(chat_session_id, id);
            CREATE TABLE IF NOT EXISTS ui_state (
                id                       INTEGER PRIMARY KEY CHECK (id = 1),
                onboarding_completed     INTEGER NOT NULL DEFAULT 0,
                tour_completed           INTEGER NOT NULL DEFAULT 0,
                preferred_harness        TEXT,
                preferred_model          TEXT,
                preferred_service_tier   TEXT,
                preferred_permission_mode TEXT,
                preferred_reasoning_level TEXT
            );",
        )?;
        // SQLite has no ADD COLUMN IF NOT EXISTS.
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
            "ALTER TABLE chat_run_wakeups ADD COLUMN claim_token TEXT",
            "ALTER TABLE chat_run_wakeups ADD COLUMN claimed_at INTEGER",
            "ALTER TABLE chat_run_wakeups ADD COLUMN delivered_at INTEGER",
            "ALTER TABLE chat_run_wakeups ADD COLUMN monitoring_alerted INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_run_wakeups ADD COLUMN engine_migrated INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_messages ADD COLUMN parent_id TEXT",
            "ALTER TABLE chat_messages ADD COLUMN base_native_session_id TEXT",
            "ALTER TABLE chat_messages ADD COLUMN result_native_session_id TEXT",
            "ALTER TABLE chat_messages ADD COLUMN native_harness TEXT",
            "ALTER TABLE chat_messages ADD COLUMN result_native_message_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN native_fork_at TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN active_leaf_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN parent_session_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN goal TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN autonomy TEXT",
            "ALTER TABLE chat_turns ADD COLUMN flag_input TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN side_parent_session_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN side_parent_leaf_id TEXT",
            "ALTER TABLE ui_state ADD COLUMN preferred_service_tier TEXT",
            "ALTER TABLE ui_state ADD COLUMN workspace_state_json TEXT",
            "ALTER TABLE ui_state ADD COLUMN preferred_autonomy TEXT",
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
        ] {
            if let Err(error) = schema.execute(ddl, []) {
                if !matches!(
                    &error,
                    rusqlite::Error::SqliteFailure(_, Some(message))
                        if message.starts_with("duplicate column name:")
                ) {
                    return Err(error).with_context(|| format!("Could not apply database update {ddl}"));
                }
            }
        }
        schema.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_usage_samples_recorded
                 ON chat_usage_samples(recorded_at);
             CREATE INDEX IF NOT EXISTS idx_chat_usage_executions_turn
                 ON chat_usage_executions(turn_id);
             CREATE TRIGGER IF NOT EXISTS delete_run_outbox AFTER DELETE ON runs BEGIN
                 DELETE FROM run_notices WHERE run_id = OLD.id;
                 DELETE FROM run_subscriptions WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_outbox AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM run_notices WHERE chat_session_id = OLD.id;
                 DELETE FROM run_subscriptions WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_run_flag_wakes AFTER DELETE ON runs BEGIN
                 DELETE FROM flag_wakes WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_flag_wakes AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM flag_wakes WHERE chat_session_id = OLD.id;
             END;",
        )?;
        schema.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS delete_run_dismissals AFTER DELETE ON runs BEGIN
                 DELETE FROM run_dismissals WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_run_dismissals AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM run_dismissals WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_report AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM chat_reports WHERE chat_session_id = OLD.id;
                 DELETE FROM chat_report_versions WHERE chat_session_id = OLD.id;
                 DELETE FROM chat_report_notes WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_watch_model AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM chat_watch_models WHERE chat_session_id = OLD.id;
             END;",
        )?;
        // Covers the periodic native-id scan so it never reads the large parts_json.
        schema.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_messages_native_ids
             ON chat_messages(base_native_session_id, result_native_session_id, session_id);",
        )?;
        // Lets the sidebar's awaiting-input check skip transcripts that never held a prompt card.
        schema.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_messages_prompts
             ON chat_messages(session_id) WHERE instr(parts_json, '\"prompt\"') > 0;",
        )?;
        // Keep the shown-runs projection proportional to what is live and unanswered, never to history.
        schema.execute_batch(&format!(
            "CREATE INDEX IF NOT EXISTS idx_runs_unsettled ON runs(chat_session_id, id) WHERE {UNSETTLED_RUN};
             CREATE INDEX IF NOT EXISTS idx_runs_experiment ON runs(experiment_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_runs_chat ON runs(chat_session_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_run_notices_terminal ON run_notices(chat_session_id, delivered_at) WHERE kind = 'terminal' AND delivered_at IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_chat_turns_completed ON chat_turns(session_id, updated_at) WHERE state = 'completed';
             CREATE INDEX IF NOT EXISTS idx_run_monitor_flags ON run_monitor_events(run_id) WHERE kind = 'flag';"
        ))?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_signal_collection AFTER DELETE ON runs BEGIN DELETE FROM signal_collections WHERE run_id = OLD.id; END;")?;
        let cleanup_guard_installed: bool = schema.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema
                            WHERE type = 'trigger' AND name = 'protect_remote_cleanup')",
            [],
            |row| row.get(0),
        )?;
        if !cleanup_guard_installed {
            let enqueue_settled = remote_collections_settled("NEW.run_id");
            let queued_settled = remote_collections_settled("remote_cleanups.run_id");
            // Released writers queue the log before publishing the terminal phase. Triggers, so a
            // writer that knows only `log_collections` still owes signals and cannot clean up first.
            schema.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS queue_remote_signal_collection
                 AFTER INSERT ON log_collections WHEN NEW.done = 0 BEGIN
                     INSERT INTO signal_collections (run_id)
                     SELECT id FROM runs WHERE id = NEW.run_id AND {REMOTE_RUNS}
                     ON CONFLICT(run_id) DO NOTHING;
                 END;
                 CREATE TRIGGER protect_remote_cleanup
                 BEFORE INSERT ON remote_cleanups
                 WHEN NEW.deleted = 0 AND NOT ({enqueue_settled}) BEGIN
                     SELECT RAISE(IGNORE);
                 END;
                 INSERT INTO signal_collections (run_id)
                 SELECT runs.id FROM log_collections JOIN runs ON runs.id = log_collections.run_id
                 WHERE log_collections.done = 0 AND {REMOTE_RUNS}
                 ON CONFLICT(run_id) DO NOTHING;
                 DELETE FROM remote_cleanups WHERE deleted = 0 AND NOT ({queued_settled});"
            ))?;
        }
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_run_monitor_state AFTER DELETE ON runs BEGIN DELETE FROM run_monitor_state WHERE run_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_run_monitor_events AFTER DELETE ON runs BEGIN DELETE FROM run_monitor_events WHERE run_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_run_watch_counts AFTER DELETE ON runs BEGIN DELETE FROM watch_counts WHERE run_id = OLD.id; END;")?;
        schema.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS delete_run_watch_looks AFTER DELETE ON runs BEGIN
                 DELETE FROM watch_look_runs WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_watch_looks AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM watch_look_runs WHERE look_id IN (SELECT id FROM watch_looks WHERE chat_session_id = OLD.id);
                 DELETE FROM watch_looks WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_empty_watch_look AFTER DELETE ON watch_look_runs BEGIN
                 UPDATE watch_looks SET summary_template = NULL, summary_text = NULL WHERE id = OLD.look_id;
                 DELETE FROM watch_looks WHERE id = OLD.look_id
                   AND NOT EXISTS (SELECT 1 FROM watch_look_runs WHERE look_id = OLD.look_id);
             END;",
        )?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_project_env_vars AFTER DELETE ON local_projects BEGIN DELETE FROM project_env_vars WHERE project_id = OLD.id; END;")?;
        // Released orx versions write a project's whole row from an earlier read; once a scratch
        // repository (`scratch/<id>` in any data directory) has moved out, such a write would point
        // the project back at a folder that is gone.
        schema.execute_batch(
            r"CREATE TRIGGER IF NOT EXISTS keep_promoted_repo_path
             BEFORE UPDATE OF repo_path ON local_projects
             WHEN substr(NEW.repo_path, -length(NEW.id) - 9) IN ('/scratch/' || NEW.id, '\scratch\' || NEW.id)
              AND substr(OLD.repo_path, -length(OLD.id) - 9) NOT IN ('/scratch/' || OLD.id, '\scratch\' || OLD.id)
             BEGIN
                 SELECT RAISE(ABORT, 'This project moved to its own folder while the change was being made. Run the command again to apply it there.');
             END;",
        )?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_log_collection AFTER DELETE ON runs BEGIN DELETE FROM log_collections WHERE run_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_steer_receipts AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_steer_receipts WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_project_move AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_project_moves WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_invocation_identities AFTER DELETE ON chat_sessions BEGIN DELETE FROM native_invocation_identities WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_acp_session AFTER DELETE ON chat_sessions BEGIN DELETE FROM acp_sessions WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_subscriptions AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_subscriptions WHERE subscriber_session_id = OLD.id OR target_session_id = OLD.id; END;")?;
        // A delegate that outlives its delegator, in a worktree of its own, stands as the user's.
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_delegates AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_delegates WHERE session_id = OLD.id OR parent_session_id = OLD.id; END;")?;
        // Legacy tool failures cannot identify the missing dependency, so require one fresh check.
        schema.execute(
            "DELETE FROM ssh_host_tests
             WHERE reachable = 1 AND tools_found = 0 AND missing_tools = ''",
            [],
        )?;
        migrate_chat_spawns(&schema)?;
        // Chat messages became a tree (forked turns). Legacy rows are one linear
        // chain each; after this a NULL parent_id genuinely means "branch root".
        // All-or-nothing, because a half-applied backfill that still bumped the
        // marker would leave those transcripts unparented for good.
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
            // Legacy turns never recorded where the harness stood, so hand the
            // session's live id to its newest message: without it, switching
            // back to a pre-upgrade branch would resume from nothing and strand
            // that conversation's harness history.
            schema.execute(
                "UPDATE chat_messages SET result_native_session_id = (
                     SELECT s.native_session_id FROM chat_sessions s WHERE s.id = session_id
                 ) WHERE id IN (
                     SELECT active_leaf_id FROM chat_sessions WHERE active_leaf_id IS NOT NULL
                 )",
                [],
            )?;
            schema.pragma_update(None, "user_version", 1)?;
        }
        schema.execute_batch(include_str!("search.sql"))?;
        // Older builds of this branch created a one-root-per-project unique
        // index; multiple baselines are allowed, so make sure it's gone.
        schema.execute(
            "DROP INDEX IF EXISTS uidx_local_experiments_project_baseline",
            [],
        )?;
        // Provider-owned permission ids + the independent Codex/OpenCode Plan
        // axis. These updates are idempotent and intentionally do not touch
        // Claude's native `plan`, Manual, or Accept edits modes.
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
        // Seed before normalizing preferences: on the first open of an older
        // database the latest session may itself carry a retired mode or Plan.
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
        // Preferred-agent state never carries Plan for command-activated
        // harnesses: new sessions start in Build/Default until `/plan` is used.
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
        schema.execute(
            "INSERT INTO store_metadata (key, value) VALUES ('schema', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![SCHEMA],
        )?;
        schema.commit()?;
        conn.busy_timeout(busy_timeout)?;
        Ok(Self {
            conn,
            data_dir: dir,
            data_dir_move_lock_path,
        })
    }

    /// Whether `table` has `column`: a store an older orx last wrote, opened
    /// read-only, lacks the columns added since.
    pub(super) fn has_column(&self, table: &str, column: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            params![table, column],
            |row| row.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    #[test]
    fn open_busy_timeout_applies_before_schema_reads() {
        if !crate::config::in_test_child(&[]) {
            return;
        }

        drop(Store::open().unwrap());
        let locked = Connection::open(data_dir().join("orx.db")).unwrap();
        locked
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE;
                 BEGIN EXCLUSIVE;
                 UPDATE store_metadata SET value = value;",
            )
            .unwrap();

        let start = std::time::Instant::now();
        let error = Store::open_for_reading_within(Duration::ZERO)
            .err()
            .expect("the other connection holds the database exclusively");
        let elapsed = start.elapsed();
        assert_eq!(
            error
                .downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    }

    #[test]
    fn wal_setup_honors_the_lock_timeout() {
        if !crate::config::in_test_child(&[]) {
            return;
        }

        std::fs::create_dir_all(data_dir()).unwrap();
        let locked = Connection::open(data_dir().join("orx.db")).unwrap();
        locked
            .execute_batch(
                "CREATE TABLE preserved (value TEXT);
                 INSERT INTO preserved VALUES ('kept');
                 BEGIN;
                 SELECT * FROM preserved;",
            )
            .unwrap();

        for timeout in [Duration::ZERO, Duration::from_millis(50)] {
            let start = std::time::Instant::now();
            let error = Store::open_for_reading_within(timeout)
                .err()
                .expect("the reader blocks the journal mode change");
            let elapsed = start.elapsed();
            assert_eq!(
                error
                    .downcast_ref::<rusqlite::Error>()
                    .unwrap()
                    .sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            assert!(elapsed >= timeout, "{elapsed:?}");
            assert!(elapsed < timeout + Duration::from_secs(1), "{elapsed:?}");
        }

        locked.execute_batch("ROLLBACK").unwrap();
        let store = Store::open().unwrap();
        let mode: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[test]
    fn only_a_store_this_build_set_up_opens_without_the_write_lock() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-schema-set-up").unwrap();
        let open_unwaiting = || {
            Store::open_at_with_move_lock(
                dir.path().to_path_buf(),
                dir.path().join(".orx-data-dir-move.lock"),
                Duration::ZERO,
            )
        };
        let writer = Connection::open(dir.path().join("orx.db")).unwrap();
        drop(Store::open_at(dir.path().to_path_buf()).unwrap());

        for other_build in [
            "DELETE FROM store_metadata WHERE key = 'schema'",
            "UPDATE store_metadata SET value = value + 1 WHERE key = 'schema'",
        ] {
            writer.execute_batch("BEGIN IMMEDIATE").unwrap();
            open_unwaiting().unwrap();
            writer.execute(other_build, []).unwrap();
            writer.execute_batch("COMMIT; BEGIN IMMEDIATE").unwrap();
            let error = open_unwaiting()
                .err()
                .expect("setting up waits for the lock");
            assert_eq!(
                error
                    .downcast_ref::<rusqlite::Error>()
                    .unwrap()
                    .sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            writer.execute_batch("ROLLBACK").unwrap();
            drop(Store::open_at(dir.path().to_path_buf()).unwrap());
        }
    }

    #[test]
    fn schema_setup_rolls_back_when_a_later_statement_fails() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-schema-rollback").unwrap();
        let conn = Connection::open(dir.path().join("orx.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE preserved (value TEXT);
             INSERT INTO preserved VALUES ('kept');
             CREATE VIEW runs AS SELECT 'id' AS id;",
        )
        .unwrap();

        assert!(Store::open_at(dir.path().to_path_buf()).is_err());
        let schema_created: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'store_metadata')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!schema_created);

        conn.execute_batch("DROP VIEW runs").unwrap();
        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        let preserved: String = store
            .conn
            .query_row("SELECT value FROM preserved", [], |row| row.get(0))
            .unwrap();
        assert_eq!(preserved, "kept");
    }

    #[test]
    fn schema_setup_rolls_back_when_permission_migration_fails() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-migration-rollback").unwrap();
        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        store.put_chat_session("chat", "codex");
        store
            .conn
            .execute_batch(
                "UPDATE chat_sessions SET permission_mode = 'auto' WHERE id = 'chat';
             DROP TABLE engine_host_auth;
             CREATE TRIGGER fail_permission_update BEFORE UPDATE OF permission_mode ON chat_sessions
                 BEGIN SELECT RAISE(ABORT, 'permission migration failed'); END;",
            )
            .unwrap();
        set_up_by_another_build(store.data_dir());

        let error = Store::open_at(dir.path().to_path_buf()).err().unwrap();
        assert!(format!("{error:#}").contains("permission migration failed"));
        assert!(
            store.engine_host_auth("host").is_err(),
            "schema creation rolled back"
        );

        store.conn.busy_timeout(Duration::ZERO).unwrap();
        store
            .conn
            .execute_batch("DROP TRIGGER fail_permission_update")
            .unwrap();
        let reopened = Store::open_at(dir.path().to_path_buf()).unwrap();
        assert_eq!(
            reopened
                .get_chat_session("chat")
                .unwrap()
                .unwrap()
                .permission_mode
                .as_deref(),
            Some("approve-for-me")
        );
        reopened.engine_host_auth("host").unwrap();
    }

    #[test]
    fn concurrent_opens_apply_the_schema_without_partial_state() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-schema-concurrent").unwrap();
        let ready = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        ready.wait();
                        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
                        assert!(!store.ui_state().unwrap().onboarding_completed);
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
        });
    }

    #[test]
    fn min_reader_version_refuses_before_migrations_on_every_open() {
        let dir = std::env::temp_dir().join(format!("orx-reader-floor-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = Connection::open(dir.join("orx.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE store_metadata (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
            INSERT INTO store_metadata VALUES ('min_reader_version', 2);",
        )
        .unwrap();
        let error = Store::open_at(dir.clone()).err().unwrap();
        assert!(error.to_string().contains("min_reader_version 2"));
        let migrated: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'runs')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!migrated);
        conn.execute("UPDATE store_metadata SET value = 1", [])
            .unwrap();
        drop(Store::open_at(dir.clone()).unwrap());
        conn.execute("UPDATE store_metadata SET value = 2", [])
            .unwrap();
        assert!(Store::open_at(dir.clone()).is_err());
        drop(conn);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn store_protects_existing_data_and_sqlite_sidecars() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("orx-private-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let store = Store::open_at(dir.clone()).unwrap();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Released binaries keep opening the store, so a column one knows keeps its
    /// type, nullability and default, and a column it doesn't know accepts its inserts.
    #[test]
    fn schema_only_grows_from_the_last_release() {
        let snapshot: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/contracts/store-schema.json")).unwrap();
        let release = snapshot["release"].as_str().unwrap();
        let dir = std::env::temp_dir().join(format!("orx-store-schema-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();

        for (table, released) in snapshot["tables"].as_object().unwrap() {
            let mut statement = store
                .conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let current: Vec<serde_json::Value> = statement
                .query_map([], |row| {
                    Ok(serde_json::json!({
                        "name": row.get::<_, String>(1)?,
                        "type": row.get::<_, String>(2)?,
                        "notnull": row.get::<_, bool>(3)?,
                        "default": row.get::<_, Option<String>>(4)?,
                        "pk": row.get::<_, i64>(5)?,
                    }))
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert!(!current.is_empty(), "{table} from {release} was dropped");

            let released = released.as_array().unwrap();
            for old in released {
                let name = &old["name"];
                let new = current
                    .iter()
                    .find(|column| &column["name"] == name)
                    .unwrap_or_else(|| panic!("{table}.{name} from {release} was dropped"));
                assert_eq!(new["type"], old["type"], "{table}.{name} type");
                assert_eq!(new["pk"], old["pk"], "{table}.{name} primary key");
                assert!(
                    new["notnull"] == false || old["notnull"] == true,
                    "{table}.{name} became NOT NULL"
                );
                assert!(
                    old["default"].is_null() || !new["default"].is_null(),
                    "{table}.{name} lost its default"
                );
            }
            for new in &current {
                let added = !released.iter().any(|old| old["name"] == new["name"]);
                let insertable = new["notnull"] == false || !new["default"].is_null();
                assert!(
                    !added || insertable,
                    "{table}.{} rejects inserts from {release}",
                    new["name"]
                );
            }
        }
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn opening_repairs_remote_cleanup_only_when_installing_the_guard() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-cleanup-repair").unwrap();
        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        store
            .conn
            .execute_batch(
                "DROP TRIGGER protect_remote_cleanup;
                 DROP TRIGGER queue_remote_signal_collection;",
            )
            .unwrap();
        set_up_by_another_build(store.data_dir());
        let mut run = run_fixture("remote", "done", None);
        run.backend_json = r#"{"kind":"ssh_job"}"#.into();
        store.upsert_run(&run).unwrap();
        store.queue_log_collection(&run.id).unwrap();
        assert!(!store.signal_collection_pending(&run.id).unwrap());
        drop(store);

        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        assert!(store.signal_collection_pending(&run.id).unwrap());
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER reject_repeated_repair BEFORE INSERT ON signal_collections BEGIN
                SELECT RAISE(ABORT, 'remote signal repair already ran');
             END;",
            )
            .unwrap();
        set_up_by_another_build(store.data_dir());
        drop(store);

        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        assert!(store.signal_collection_pending(&run.id).unwrap());
    }

    #[test]
    fn ui_state_singleton_seeds_existing_projects_and_latest_session() {
        let dir =
            std::env::temp_dir().join(format!("orx-store-ui-migrate-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_local_project(&LocalProject {
                id: "project".into(),
                name: "Project".into(),
                slug: "project".into(),
                github_owner: String::new(),
                github_repo: String::new(),
                github_sync_enabled: false,
                baseline_branch: "main".into(),
                repo_path: dir.join("project").to_string_lossy().into_owned(),
                run_command: None,
                paper_id: None,
                icon: None,
                proposal: None,
                created_at: 1,
                updated_at: 1,
            })
            .unwrap();
        let mut older = chat_session_fixture("older");
        older.harness = "codex".into();
        store.create_chat_session(&older).unwrap();
        let mut session = chat_session_fixture("latest");
        session.harness = "claude-code".into();
        session.model = Some("model".into());
        session.permission_mode = Some("plan".into());
        session.updated_at = 2;
        store.create_chat_session(&session).unwrap();
        store.conn.execute("DELETE FROM ui_state", []).unwrap();
        set_up_by_another_build(store.data_dir());
        drop(store);

        let migrated = Store::open_at(dir.clone()).unwrap().ui_state().unwrap();
        assert!(migrated.onboarding_completed);
        assert!(migrated.tour_completed);
        let preferred = migrated.preferred_agent.unwrap();
        assert_eq!(preferred.harness, "claude-code");
        assert_eq!(preferred.permission_mode.as_deref(), Some("auto"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_and_plan_migration_preserves_each_harness_native_contract() {
        let dir =
            std::env::temp_dir().join(format!("orx-store-plan-migrate-{}", uuid::Uuid::new_v4()));
        {
            let store = Store::open_at(dir.clone()).unwrap();
            for (id, harness, mode) in [
                ("claude_manual", "claude-code", "ask"),
                ("claude_edits", "claude-code", "accept-edits"),
                ("claude_plan", "claude-code", "plan"),
                ("codex_plan", "codex", "plan"),
                ("codex_auto", "codex", "auto"),
                ("codex_bypass", "codex", "bypass"),
                ("codex_invalid", "codex", "retired-mode"),
                ("open_plan", "opencode", "plan"),
                ("open_default", "opencode", "default"),
                ("open_ask", "opencode", "ask"),
                ("open_manual", "opencode", "manual"),
                ("open_auto", "opencode", "auto"),
                ("open_bypass", "opencode", "bypass"),
                ("open_invalid", "opencode", "retired-mode"),
            ] {
                let mut session = chat_session_fixture(id);
                session.harness = harness.into();
                session.permission_mode = Some(mode.into());
                store.create_chat_session(&session).unwrap();
            }
            set_up_by_another_build(store.data_dir());
        }
        let store = Store::open_at(dir.clone()).unwrap();
        let state = |id: &str| {
            let session = store.get_chat_session(id).unwrap().unwrap();
            (session.permission_mode.unwrap(), session.plan_mode)
        };
        assert_eq!(state("claude_manual"), ("manual".into(), false));
        assert_eq!(state("claude_edits"), ("acceptEdits".into(), false));
        assert_eq!(state("claude_plan"), ("plan".into(), false));
        assert_eq!(state("codex_plan"), ("ask".into(), true));
        assert_eq!(state("codex_auto"), ("approve-for-me".into(), false));
        assert_eq!(state("codex_bypass"), ("full-access".into(), false));
        assert_eq!(state("codex_invalid"), ("approve-for-me".into(), false));
        assert_eq!(state("open_plan"), ("auto-approve".into(), true));
        assert_eq!(state("open_default"), ("auto-approve".into(), false));
        assert_eq!(state("open_ask"), ("auto-approve".into(), false));
        assert_eq!(state("open_manual"), ("manual".into(), false));
        assert_eq!(state("open_auto"), ("auto".into(), false));
        assert_eq!(state("open_bypass"), ("auto-approve".into(), false));
        assert_eq!(state("open_invalid"), ("auto-approve".into(), false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_chains_a_legacy_transcript_into_one_branch() {
        let dir = std::env::temp_dir().join(format!("orx-store-tree-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_1"))
            .unwrap();
        for (i, (id, role)) in [("m1", "user"), ("m2", "assistant"), ("m3", "user")]
            .into_iter()
            .enumerate()
        {
            store
                .upsert_chat_message(&StoredChatMessage {
                    id: id.into(),
                    session_id: "chat_1".into(),
                    role: role.into(),
                    parts_json: "[]".into(),
                    created_at: i as i64,
                    completed_at: None,
                    parent_id: None,
                    base_native_session_id: None,
                    result_native_session_id: None,
                    result_native_message_id: None,
                    native_harness: None,
                })
                .unwrap();
        }
        // Rewind the marker so reopening replays the backfill against rows that
        // look exactly like a pre-fork database: every parent NULL.
        store.conn.pragma_update(None, "user_version", 0).unwrap();
        set_up_by_another_build(store.data_dir());
        store
            .conn
            .execute(
                "UPDATE chat_sessions SET active_leaf_id = NULL, native_session_id = 'sess-abc'",
                [],
            )
            .unwrap();
        drop(store);

        let store = Store::open_at(dir.clone()).unwrap();
        let parents = store
            .list_chat_messages("chat_1")
            .unwrap()
            .into_iter()
            .map(|m| (m.id, m.parent_id))
            .collect::<Vec<_>>();
        assert_eq!(
            parents,
            vec![
                ("m1".to_string(), None),
                ("m2".to_string(), Some("m1".into())),
                ("m3".to_string(), Some("m2".into())),
            ]
        );
        // The session resumes where it left off, not at the start.
        let session = store.get_chat_session("chat_1").unwrap().unwrap();
        assert_eq!(session.active_leaf_id.as_deref(), Some("m3"));
        // The newest message inherits the live harness id, so paging back to a
        // pre-upgrade branch resumes that conversation instead of starting over.
        let tip = store.get_chat_message("m3").unwrap().unwrap();
        assert_eq!(tip.result_native_session_id.as_deref(), Some("sess-abc"));
        assert_eq!(
            store
                .get_chat_message("m1")
                .unwrap()
                .unwrap()
                .result_native_session_id,
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_spawns_migrate_only_unadmitted_opening_messages() {
        let dir =
            std::env::temp_dir().join(format!("orx-spawn-migration-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store.conn.execute_batch("CREATE TABLE chat_spawns (session_id TEXT PRIMARY KEY, prompt TEXT NOT NULL, requested_at INTEGER NOT NULL, state TEXT NOT NULL)").unwrap();
        for (id, state) in [
            ("pending", "pending"),
            ("brief", "starting"),
            ("admitted", "starting"),
            ("running", "running"),
            ("waking", "waking"),
            ("done", "done"),
        ] {
            store
                .create_chat_session(&chat_session_fixture(id))
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO chat_spawns VALUES (?1, 'Opening task', 1, ?2)",
                    params![id, state],
                )
                .unwrap();
        }
        let parts =
            serde_json::to_string(&[crate::local::chat::WirePart::text("part", "Opening task")])
                .unwrap();
        store.conn.execute("INSERT INTO chat_messages (id, session_id, role, parts_json, created_at) VALUES ('brief-user', 'brief', 'user', ?1, 1)", params![parts]).unwrap();
        store.conn.execute("INSERT INTO chat_turns (id, session_id, assistant_message_id, client_turn_id, request_hash, prepared_input, settings_json, state, delivery_state, created_at, updated_at) VALUES ('turn', 'admitted', 'assistant', 'ct', 'hash', 'task', '{}', 'interrupted', 'accepted', 1, 1)", []).unwrap();
        drop(store);
        let store = Store::open_at(dir.clone()).unwrap();
        let queued = store.list_queued_chat_messages().unwrap();
        assert_eq!(queued.len(), 2);
        let brief = queued.iter().find(|m| m.session_id == "brief").unwrap();
        assert_eq!(brief.client_turn_id, "legacy_spawn_brief");
        let payload: serde_json::Value = serde_json::from_str(&brief.payload_json).unwrap();
        assert_eq!(payload["transcriptText"], "");
        assert_eq!(store.list_chat_messages("brief").unwrap().len(), 1);
        assert_eq!(store.list_all_chat_sessions().unwrap().len(), 6);
        let exists: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'chat_spawns')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!exists);
        drop(store);
        assert_eq!(
            Store::open_at(dir.clone())
                .unwrap()
                .list_queued_chat_messages()
                .unwrap()
                .len(),
            2
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
