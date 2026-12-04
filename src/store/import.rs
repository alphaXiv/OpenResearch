use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};

use super::open::{
    connect, establish, migrate, read_only_uri, Store, LEGACY_STORE_FILE, STORE_FILE,
};
use super::schema::runs;
use super::{now_ms, TERMINAL};
use crate::error::{anyhow, bail, Context, Result};

const LAST_LEGACY_VERSION: &str = "0.2.32";
const LAST_LEGACY_SCHEMA: i64 = 2;

const LEGACY_RUN_LOST: &str = "This run was started by orx 0.2.x. This version of orx \
     no longer watches the supervisors 0.2.x left behind, so it cannot tell how the run ended. \
     Its process may still be running on its machine: check there, and run the experiment again \
     with `orx exp run` if you need its result.";

const LEGACY_RUN: &str = "(json_extract(backend_json, '$.kind') IS NOT 'engine' \
     OR json_extract(backend_json, '$.handle.type') IS 'Legacy')";

pub(crate) fn remove_with_sidecars(path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let file = PathBuf::from(file);
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Could not remove {}", file.display()))
            }
        }
    }
    Ok(())
}

pub(super) fn prepare(dir: &Path) -> Result<()> {
    let store = dir.join(STORE_FILE);
    if store
        .try_exists()
        .with_context(|| format!("Could not read {}", store.display()))?
    {
        return Ok(());
    }
    let legacy = dir.join(LEGACY_STORE_FILE);
    if !legacy
        .try_exists()
        .with_context(|| format!("Could not read {}", legacy.display()))?
    {
        return Ok(());
    }
    let source = read_only_uri(&legacy)?;
    require_last_schema(&legacy, &source)?;
    let importing = dir.join(format!("{STORE_FILE}.import"));
    remove_with_sidecars(&importing)?;
    let imported = transfer(dir, &source, &importing)
        .and_then(|unreadable| {
            std::fs::rename(&importing, &store).with_context(|| {
                format!(
                    "Could not move {} to {}",
                    importing.display(),
                    store.display()
                )
            })?;
            Ok(unreadable)
        })
        .map_err(|error| {
            anyhow!(
                "Could not import {} into {}, and {} is unchanged. Start orx again to retry \
                 the import. The error was: {error:#}",
                legacy.display(),
                store.display(),
                legacy.display()
            )
        });
    let cleaned = remove_with_sidecars(&importing);
    for unreadable in imported? {
        eprintln!(
            "orx up: imported {}, where {unreadable}. {} is unchanged.",
            legacy.display(),
            legacy.display()
        );
    }
    cleaned
}

#[derive(QueryableByName)]
struct UserVersion {
    #[diesel(sql_type = BigInt)]
    user_version: i64,
}

fn require_last_schema(legacy: &Path, source: &str) -> Result<()> {
    let unread = |error: diesel::result::Error| {
        anyhow!(
            "Could not read {}, so it was not imported: {error}",
            legacy.display()
        )
    };
    let mut conn = establish(source, legacy)?;
    let version = diesel::sql_query("PRAGMA user_version")
        .get_result::<UserVersion>(&mut conn)
        .map_err(unread)?
        .user_version;
    let complete: bool = diesel::select(sql::<Bool>(
        "EXISTS (SELECT 1 FROM pragma_table_info('ui_state') WHERE name = 'machine_names')",
    ))
    .get_result(&mut conn)
    .map_err(unread)?;
    let reader: Option<i64> = if complete {
        diesel::select(sql::<Nullable<BigInt>>(
            "(SELECT value FROM store_metadata WHERE key = 'min_reader_version')",
        ))
        .get_result(&mut conn)
        .map_err(unread)?
    } else {
        None
    };
    let path = legacy.display();
    if version > LAST_LEGACY_SCHEMA || reader.is_some_and(|reader| reader > 1) {
        bail!(
            "{path} was written by an orx newer than {LAST_LEGACY_VERSION} (schema version \
             {version}, minimum reader version {}), and this version of orx imports only what \
             orx {LAST_LEGACY_VERSION} writes (schema version {LAST_LEGACY_SCHEMA}). Update orx, \
             then start it again. {path} has not been changed.",
            reader.unwrap_or(1)
        );
    }
    if version < LAST_LEGACY_SCHEMA || !complete {
        let missing = if complete {
            ""
        } else {
            ", without the ui_state.machine_names column"
        };
        bail!(
            "{path} was last updated by an orx older than {LAST_LEGACY_VERSION} (schema version \
             {version}{missing}), and this version of orx imports only what orx \
             {LAST_LEGACY_VERSION} writes (schema version {LAST_LEGACY_SCHEMA}). Install orx \
             {LAST_LEGACY_VERSION}, start it once so it updates {path}, then start this version \
             again. {path} has not been changed."
        );
    }
    Ok(())
}

const TRANSFER_SQL: &str = "
INSERT INTO local_projects (id, name, slug, github_owner, github_repo, github_sync_enabled,
    baseline_branch, repo_path, run_command, paper_id, workspace_state_json, icon_json,
    settings_json, proposal_id, created_at, updated_at)
SELECT id, name, slug, github_owner, github_repo, github_sync_enabled, baseline_branch,
    repo_path, run_command, paper_id, @json(workspace_state_json), @json(icon_json),
    @json(settings_json), proposal_id, created_at, updated_at
FROM legacy.local_projects;

INSERT INTO project_moves (project_id, state)
SELECT project_id, jsonb(state_json) FROM legacy.project_moves_in_flight
WHERE json_valid(state_json);

INSERT INTO local_experiments (id, project_id, parent_experiment_id, slug, branch_name, title,
    description, run_command, chat_session_id, archived, run_monitor_json, created_at, updated_at)
SELECT id, project_id, parent_experiment_id, slug, branch_name, title, description, run_command,
    chat_session_id, archived, @json(run_monitor_json), created_at, updated_at
FROM legacy.local_experiments;

INSERT INTO project_env_vars SELECT project_id, key, value, description, created_at
FROM legacy.project_env_vars WHERE project_id IN (SELECT id FROM local_projects);

INSERT INTO env_var_descriptions SELECT key, description FROM legacy.env_var_descriptions;

INSERT INTO overleaf_links (project_id, tex_path, overleaf_project_id, host, head, baseline, root)
SELECT project_id, tex_path, overleaf_project_id, host, head, @json(baseline, '{}'), root
FROM legacy.overleaf_links;

INSERT INTO chat_sessions (id, project_id, harness, native_session_id, native_fork_at, title,
    title_source, model, service_tier, permission_mode, plan_mode, plan_reset_pending,
    reasoning_level, profile_id, archived, context_usage_json, bootstrap_context,
    lit_sources_json, active_leaf_id, side_parent_session_id, side_parent_leaf_id, goal,
    delegate_parent_id, may_delegate, delegated_at, project_move, acp_launch,
    acp_configuration, watch_model, limit_timer_stopped_at, created_at, updated_at)
SELECT s.id, s.project_id, s.harness, s.native_session_id, s.native_fork_at, s.title,
    s.title_source, s.model, s.service_tier, s.permission_mode, s.plan_mode,
    s.plan_reset_pending, s.reasoning_level, s.profile_id, s.archived,
    @json(s.context_usage_json), s.bootstrap_context, @json(s.lit_sources_json),
    s.active_leaf_id, s.side_parent_session_id, s.side_parent_leaf_id, s.goal,
    d.parent_session_id, d.may_delegate, d.created_at,
    CASE WHEN m.session_id IS NOT NULL THEN jsonb_object('name', m.name, 'path', m.path,
        'requested_at', m.requested_at, 'proposal_id', m.proposal_id,
        'scratch', CASE WHEN m.scratch IS NULL THEN NULL WHEN m.scratch THEN json('true')
            ELSE json('false') END) END,
    @json(a.launch_json), @json(a.configuration_json),
    CASE WHEN w.chat_session_id IS NOT NULL THEN jsonb_object('route', w.route) END,
    t.stopped_at, s.created_at, s.updated_at
FROM legacy.chat_sessions s
LEFT JOIN legacy.chat_delegates d ON d.session_id = s.id
    AND d.parent_session_id IN (SELECT id FROM legacy.chat_sessions)
LEFT JOIN legacy.chat_project_moves m ON m.session_id = s.id
LEFT JOIN legacy.acp_sessions a ON a.session_id = s.id
LEFT JOIN legacy.chat_watch_models w ON w.chat_session_id = s.id
LEFT JOIN legacy.chat_limit_timer_stops t ON t.session_id = s.id;

INSERT INTO chat_messages (rowid, id, session_id, role, parts_json, parent_id,
    base_native_session_id, result_native_session_id, native_harness, result_native_message_id,
    created_at, completed_at)
SELECT rowid, id, session_id, role, @json(parts_json, '[]'), parent_id, base_native_session_id,
    result_native_session_id, native_harness, result_native_message_id, created_at, completed_at
FROM legacy.chat_messages WHERE session_id IN (SELECT id FROM chat_sessions) ORDER BY rowid;

INSERT INTO chat_turns (rowid, id, session_id, user_message_id, assistant_message_id,
    client_turn_id, request_hash, prepared_input, flag_input, settings_json, state,
    delivery_state, attempt_count, next_retry_at, error_kind, error_message, recovery_action,
    recovered_by_turn_id, restart_retried, checkpoint_keep_id, checkpoint_offset,
    checkpoint_state, created_at, updated_at)
SELECT t.rowid, t.id, t.session_id, t.user_message_id, t.assistant_message_id, t.client_turn_id,
    t.request_hash, t.prepared_input, t.flag_input, @json(t.settings_json, '{}'), t.state,
    t.delivery_state, t.attempt_count, t.next_retry_at, t.error_kind, t.error_message,
    t.recovery_action, t.recovered_by_turn_id, t.restart_retried, c.keep_id, c.offset,
    @json(c.state_json), t.created_at, t.updated_at
FROM legacy.chat_turns t
LEFT JOIN legacy.chat_turn_checkpoints c ON c.turn_id = t.id
    AND t.state IN ('preparing', 'retrying', 'running')
WHERE t.session_id IN (SELECT id FROM chat_sessions) ORDER BY t.rowid;

INSERT INTO chat_steer_receipts SELECT session_id, client_turn_id, request_hash, delivered
FROM legacy.chat_steer_receipts WHERE session_id IN (SELECT id FROM chat_sessions);

INSERT INTO chat_queued_messages (rowid, id, session_id, client_turn_id, request_hash,
    payload_json, created_at)
SELECT rowid, id, session_id, client_turn_id, request_hash, @json(payload_json, '{}'), created_at
FROM legacy.chat_queued_messages WHERE session_id IN (SELECT id FROM chat_sessions)
ORDER BY rowid;

INSERT INTO chat_subscriptions (subscriber_session_id, target_session_id, paused, told_turn_id,
    told_prompt_id, created_at)
SELECT subscriber_session_id, target_session_id, paused, told_turn_id, told_prompt_id, created_at
FROM legacy.chat_subscriptions
WHERE subscriber_session_id IN (SELECT id FROM chat_sessions)
  AND target_session_id IN (SELECT id FROM chat_sessions);

INSERT INTO chat_reports SELECT chat_session_id, enabled, confirmed_at, error, error_at, due_at,
    turn_due_at, read_version
FROM legacy.chat_reports WHERE chat_session_id IN (SELECT id FROM chat_sessions);
INSERT INTO chat_report_versions SELECT id, chat_session_id, written_at, body
FROM legacy.chat_report_versions WHERE chat_session_id IN (SELECT id FROM chat_sessions);
INSERT INTO chat_report_notes SELECT id, chat_session_id, note
FROM legacy.chat_report_notes WHERE chat_session_id IN (SELECT id FROM chat_sessions);

INSERT INTO runs (id, experiment_id, project_id, chat_session_id, status, backend_json, command,
    commit_sha, result_markdown, cancel_requested, cancel_reason, cancel_unconfirmed,
    cancel_accepted_at, contact, spec_digest, submission_attempt, submission_fence, launch_spec,
    notify_cursor, waiting_reason, price_json, billed_json, monitor_config_json, monitor_state,
    stop_context_json, telemetry_identity, telemetry_report, created_at, updated_at, started_at,
    ended_at, exit_code)
SELECT r.id, r.experiment_id, r.project_id, r.chat_session_id, r.status,
    @json(r.backend_json, '{}'), r.command, r.commit_sha, r.result_markdown, r.cancel_requested,
    r.cancel_reason, @json(r.cancel_unconfirmed), r.cancel_accepted_at, @json(r.contact),
    r.spec_digest, r.submission_attempt, @json(r.submission_fence), @json(r.launch_spec),
    @json(r.notify_cursor), r.waiting_reason, @json(r.price_json), @json(r.billed_json),
    @json(r.monitor_config_json), @json(m.state_json), @json(r.stop_context_json),
    @json(t.identity_json), @json(t.report_json), r.created_at, r.updated_at, r.started_at,
    r.ended_at, r.exit_code
FROM legacy.runs r
LEFT JOIN legacy.run_monitor_state m ON m.run_id = r.id
LEFT JOIN legacy.run_telemetry t ON t.run_id = r.id;

INSERT INTO chat_runs (chat_session_id, run_id, subscribed_at, dismissed, woken_at)
SELECT chat_session_id, run_id, MAX(subscribed_at), MAX(dismissed), MAX(woken_at) FROM (
    SELECT chat_session_id, run_id, created_at AS subscribed_at, 0 AS dismissed, NULL AS woken_at
    FROM legacy.run_subscriptions
    UNION ALL SELECT chat_session_id, run_id, NULL, 1, NULL FROM legacy.run_dismissals
    UNION ALL SELECT chat_session_id, run_id, NULL, 0, requested_at FROM legacy.chat_run_wakeups
) WHERE chat_session_id IN (SELECT id FROM chat_sessions) AND run_id IN (SELECT id FROM runs)
GROUP BY chat_session_id, run_id;

INSERT INTO run_notices (id, run_id, chat_session_id, kind, flag_id, dedupe, body, created_at,
    client_turn_id, delivered_at, delivery_failures, first_failure_at, next_delivery_at,
    delivery_error, retired_at)
SELECT id, run_id, chat_session_id, kind, '', dedupe, body, created_at, client_turn_id,
    delivered_at, delivery_failures, first_failure_at, next_delivery_at, delivery_error, retired_at
FROM legacy.run_notices
WHERE chat_session_id IN (SELECT id FROM chat_sessions) AND run_id IN (SELECT id FROM runs)
  AND kind <> 'flag_wake'
ORDER BY id;

INSERT INTO run_notices (run_id, chat_session_id, kind, flag_id, dedupe, body, created_at,
    client_turn_id, delivered_at, delivery_failures, first_failure_at, next_delivery_at,
    delivery_error, retired_at)
SELECT run_id, chat_session_id, 'flag_wake', flag_id, dedupe, body, created_at, client_turn_id,
    delivered_at, delivery_failures, first_failure_at, next_delivery_at, delivery_error, retired_at
FROM legacy.flag_wakes
WHERE chat_session_id IN (SELECT id FROM chat_sessions) AND run_id IN (SELECT id FROM runs)
  AND flag_id <> ''
ORDER BY id;

INSERT INTO run_jobs (run_id, kind, done, collected, attempts, next_attempt_at, last_error)
SELECT run_id, 'log', done, collected, attempts, next_attempt_at, last_error
FROM legacy.log_collections WHERE run_id IN (SELECT id FROM runs);
INSERT INTO run_jobs (run_id, kind, done, refold, attempts, next_attempt_at)
SELECT run_id, 'signal', done, refold, attempts, next_attempt_at
FROM legacy.signal_collections WHERE run_id IN (SELECT id FROM runs);

INSERT INTO run_monitor_events SELECT run_id, seq, kind, created_at, @json(body_json, '{}')
FROM legacy.run_monitor_events WHERE run_id IN (SELECT id FROM runs);

INSERT INTO watch_counts SELECT run_id, pattern, lines, offset, ident
FROM legacy.watch_counts WHERE run_id IN (SELECT id FROM runs);

INSERT INTO watch_looks SELECT id, chat_session_id, kind, state, reason, created_at, done_at,
    summary_template, summary_text, @json(usage_json), error
FROM legacy.watch_looks WHERE chat_session_id IN (SELECT id FROM chat_sessions);

INSERT INTO watch_look_runs SELECT look_id, run_id, key, role, result, template, text, whole,
    @json(basis_json), @json(cursor_json)
FROM legacy.watch_look_runs
WHERE look_id IN (SELECT id FROM watch_looks) AND run_id IN (SELECT id FROM runs);

INSERT INTO watch_auth_refusals SELECT harness, profile, revision FROM legacy.watch_auth_refusals;

INSERT INTO remote_cleanups
SELECT run_id, @json(backend_json, '{}'), deleted, attempts, next_attempt_at, last_error
FROM legacy.remote_cleanups;

INSERT INTO hosts (alias, auth, reachable, tools_found, missing_tools, test_error, tested_at)
SELECT h.alias, @json(a.state_json), t.reachable, t.tools_found,
    CASE WHEN t.host IS NOT NULL THEN (
        SELECT jsonb(json_group_array(value))
        FROM json_each('[' || replace(json_quote(t.missing_tools), ',', '\",\"') || ']')
        WHERE value != ''
    ) END,
    t.error, t.tested_at
FROM (SELECT alias FROM legacy.engine_host_auth
    UNION SELECT alias FROM legacy.engine_hosts
    UNION SELECT host FROM legacy.ssh_host_tests
    UNION SELECT host FROM legacy.remote_source_sweeps) h
LEFT JOIN legacy.engine_host_auth a ON a.alias = h.alias
LEFT JOIN legacy.ssh_host_tests t ON t.host = h.alias;
INSERT INTO host_roots (alias, root, state)
SELECT alias, root, @json(state_json) FROM legacy.engine_hosts;
INSERT INTO host_roots (alias, root, sweep_due_at)
SELECT host, root, due_at FROM legacy.remote_source_sweeps WHERE true
ON CONFLICT (alias, root) DO UPDATE SET sweep_due_at = excluded.sweep_due_at;

INSERT INTO native_invocation_identities
SELECT harness, call_id, @json(identity_json), session_id, created_at
FROM legacy.native_invocation_identities
WHERE session_id IS NULL OR session_id IN (SELECT id FROM chat_sessions);

INSERT INTO telemetry_pending_events
SELECT event_id, @json(payload_json, '{}') FROM legacy.telemetry_pending_events;
INSERT INTO native_usage_totals
SELECT harness, native_scope, @json(totals_json, '{}') FROM legacy.native_usage_totals;
INSERT INTO native_usage_baselines
SELECT execution_id, prefix, @json(totals_json) FROM legacy.native_usage_baselines;
INSERT INTO chat_usage_executions
SELECT execution_id, turn_id, harness, report_id, suppressed, outcome
FROM legacy.chat_usage_executions;
INSERT INTO chat_usage_samples
SELECT execution_id, sample_id, harness, model, provider, @json(usage_json, '{}'), complete,
    cost_micros, cost_currency, recorded_at
FROM legacy.chat_usage_samples;
INSERT INTO usage_limits SELECT harness, profile, reset_at, since FROM legacy.usage_limits;
INSERT INTO dismissed_announcements SELECT id FROM legacy.dismissed_announcements;

INSERT OR REPLACE INTO ui_state (id, onboarding_completed, tour_completed, preferred_harness,
    preferred_model, preferred_service_tier, preferred_permission_mode,
    preferred_reasoning_level, preferred_profile, workspace_state_json, nested_delegation,
    run_banner, run_watching, opencode_free_models, opencode_review_model, favorite_models,
    hidden_models, hidden_agents, model_section_order, collapsed_model_sections,
    model_sightings, seen_nudges, status_for_new_chats, machine_icon, machine_names, created_at)
SELECT 1, onboarding_completed, tour_completed, preferred_harness, preferred_model,
    preferred_service_tier, preferred_permission_mode, preferred_reasoning_level,
    preferred_profile, @json(workspace_state_json), nested_delegation, run_banner, run_watching,
    opencode_free_models, opencode_review_model, @json(favorite_models), @json(hidden_models),
    @json(hidden_agents), @json(model_section_order), @json(collapsed_model_sections),
    @json(model_sightings), @json(seen_nudges), status_for_new_chats, @json(machine_icon),
    @json(machine_names), COALESCE(created_at, CAST(unixepoch('subsec') * 1000 AS INTEGER))
FROM legacy.ui_state WHERE id = 1;

INSERT INTO swarms SELECT id, project_id, session_id, title, goal, status,
    @json(config_json, '{}'), user_last_read_post_id, started_at, ends_at, ended_at, stop_reason,
    companion_session_id, companion_last_read_post_id, checkin_interval_ms, checkin_paused,
    next_checkin_at, last_checkin_at, created_at, updated_at
FROM legacy.swarms WHERE session_id IN (SELECT id FROM chat_sessions);
INSERT INTO swarm_members SELECT id, swarm_id, session_id, name, shape, tone, harness,
    profile_id, model, reasoning_level, status_line, last_read_post_id, last_woken_post_id,
    review_count, last_reviewed_at, created_at
FROM legacy.swarm_members WHERE swarm_id IN (SELECT id FROM swarms);
INSERT INTO swarm_posts SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id,
    body, @json(meta_json), created_at
FROM legacy.swarm_posts WHERE swarm_id IN (SELECT id FROM swarms);
INSERT INTO swarm_mentions SELECT post_id, target
FROM legacy.swarm_mentions WHERE post_id IN (SELECT id FROM swarm_posts);
INSERT INTO swarm_run_posts SELECT swarm_id, run_id, phase, post_id
FROM legacy.swarm_run_posts WHERE swarm_id IN (SELECT id FROM swarms);
";

fn unreadable_json(conn: &mut SqliteConnection, json: &regex::Regex) -> Result<Vec<String>> {
    let mut report = Vec::new();
    let mut count = |table: &str, column: &str, used: &str| -> Result<()> {
        let rows: i64 = diesel::select(sql::<BigInt>(&format!(
            "(SELECT COUNT(*) FROM legacy.{table} \
             WHERE {column} IS NOT NULL AND NOT json_valid({column}))"
        )))
        .get_result(conn)?;
        if rows > 0 {
            report.push(format!(
                "{rows} {table} rows have a {column} that is not valid JSON, and the import {used}"
            ));
        }
        Ok(())
    };
    count(
        "project_moves_in_flight",
        "state_json",
        "left those interrupted project moves out",
    )?;
    let legacy_table = regex::Regex::new(r"legacy\.(\w+)(?: (\w)\b)?")?;
    for statement in TRANSFER_SQL.split(';') {
        let tables: Vec<(&str, Option<&str>)> = legacy_table
            .captures_iter(statement)
            .filter_map(|table| Some((table.get(1)?.as_str(), table.get(2).map(|a| a.as_str()))))
            .collect();
        for found in json.captures_iter(statement) {
            let (alias, column) = match found[1].split_once('.') {
                Some((alias, column)) => (Some(alias), column),
                None => (None, &found[1]),
            };
            let Some((table, _)) = tables.iter().find(|(_, known)| *known == alias) else {
                bail!("internal: the import reads {} from no table", &found[0]);
            };
            let used = match found.get(2) {
                Some(fallback) => {
                    format!("used {} in its place", fallback.as_str().trim_matches('\''))
                }
                None => "left it empty".to_owned(),
            };
            count(table, column, &used)?;
        }
    }
    Ok(report)
}

fn transfer(dir: &Path, source: &str, importing: &Path) -> Result<Vec<String>> {
    let mut conn = connect(importing)?;
    migrate(&mut conn, importing)?;
    conn.batch_execute("PRAGMA foreign_keys = OFF")?;
    diesel::sql_query("ATTACH DATABASE ? AS legacy")
        .bind::<Text, _>(source)
        .execute(&mut conn)?;
    let json = regex::Regex::new(r"@json\(([\w.]+)(?:, ('[^']*'))?\)")?;
    let unreadable = unreadable_json(&mut conn, &json)?;
    let transfer_sql = json.replace_all(TRANSFER_SQL, |found: &regex::Captures| {
        let column = &found[1];
        let converted = format!("CASE WHEN json_valid({column}) THEN jsonb({column}) END");
        match found.get(2) {
            Some(fallback) => format!("COALESCE({converted}, jsonb({}))", fallback.as_str()),
            None => converted,
        }
    });
    let now = now_ms();
    let store = Store::wrap(conn, dir.to_path_buf());
    let tx = store.begin_immediate()?;
    store.conn().batch_execute(&transfer_sql)?;
    store.conn().batch_execute(&format!(
        "UPDATE runs SET contact = NULL WHERE {LEGACY_RUN}"
    ))?;
    let lost: Vec<String> = diesel::update(
        runs::table
            .filter(runs::status.eq_any(["submitting", "starting", "running"]))
            .filter(sql::<Bool>(LEGACY_RUN)),
    )
    .set((
        runs::status.eq("lost"),
        runs::result_markdown.eq(LEGACY_RUN_LOST),
        runs::updated_at.eq(now),
        runs::ended_at.eq(sql::<Nullable<BigInt>>("MAX(created_at, ")
            .bind::<BigInt, _>(now)
            .sql(")")),
    ))
    .returning(runs::id)
    .get_results(&mut *store.conn())?;
    for run_id in lost {
        let Some(run) = store.get_run(&run_id)? else {
            continue;
        };
        let body = store.terminal_notice_body(&run)?;
        for chat in store.run_subscribers(&run.id)? {
            store.insert_run_notice(&run.id, &chat, TERMINAL, TERMINAL, &body, now)?;
        }
    }
    tx.commit()?;
    let mut conn = store.into_conn();
    conn.batch_execute("DETACH DATABASE legacy; PRAGMA foreign_keys = ON;")?;
    let violations: i64 = diesel::select(sql::<BigInt>(
        "(SELECT COUNT(*) FROM pragma_foreign_key_check)",
    ))
    .get_result(&mut conn)?;
    if violations > 0 {
        return Err(anyhow!(
            "internal: the imported database breaks {violations} of its own references"
        ));
    }
    conn.batch_execute("PRAGMA journal_mode = DELETE")?;
    Ok(unreadable)
}
