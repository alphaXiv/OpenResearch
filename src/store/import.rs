mod legacy;

use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};

use super::open::{connect, migrate, Store, LEGACY_STORE_FILE, STORE_FILE};
use super::{now_ms, StoredRun, TERMINAL};
use crate::error::{anyhow, Context, Result};

pub(crate) const LEGACY_RUN_LOST: &str = "This run was started by orx 0.2.x. This version of orx \
     no longer watches the supervisors 0.2.x left behind, so it cannot tell how the run ended. \
     Its process may still be running on its machine: check there, and run the experiment again \
     with `orx exp run` if you need its result.";

fn sidecars(path: &Path) -> [PathBuf; 4] {
    let name = path.as_os_str();
    let with = |suffix: &str| {
        let mut name = name.to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    [
        path.to_owned(),
        with("-wal"),
        with("-shm"),
        with("-journal"),
    ]
}

fn remove_with_sidecars(path: &Path) -> Result<()> {
    for file in sidecars(path) {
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
    let copy = dir.join(format!("{LEGACY_STORE_FILE}.import"));
    let importing = dir.join(format!("{STORE_FILE}.import"));
    remove_with_sidecars(&copy)?;
    remove_with_sidecars(&importing)?;
    copy_legacy(&legacy, &copy)?;
    let imported = (|| -> Result<()> {
        legacy::upgrade(&rusqlite::Connection::open(&copy)?)?;
        transfer(dir, &copy, &importing)?;
        std::fs::rename(&importing, &store).with_context(|| {
            format!(
                "Could not move {} to {}",
                importing.display(),
                store.display()
            )
        })
    })()
    .with_context(|| {
        format!(
            "Could not import {} into {}. {} is unchanged; start orx again to retry the import.",
            legacy.display(),
            store.display(),
            legacy.display()
        )
    });
    let cleaned = remove_with_sidecars(&copy).and(remove_with_sidecars(&importing));
    imported?;
    cleaned
}

fn copy_legacy(legacy: &Path, copy: &Path) -> Result<()> {
    let source =
        rusqlite::Connection::open_with_flags(legacy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("Could not open {}", legacy.display()))?;
    source.busy_timeout(super::open::BUSY_TIMEOUT)?;
    let mut target = rusqlite::Connection::open(copy)
        .with_context(|| format!("Could not create {}", copy.display()))?;
    rusqlite::backup::Backup::new(&source, &mut target)?
        .run_to_completion(256, std::time::Duration::ZERO, None)
        .with_context(|| format!("Could not copy {}", legacy.display()))?;
    Ok(())
}

fn json(column: &str) -> String {
    format!("CASE WHEN json_valid({column}) THEN jsonb({column}) END")
}

fn json_or(column: &str, fallback: &str) -> String {
    format!("COALESCE({}, jsonb('{fallback}'))", json(column))
}

fn transfer_sql(now: i64) -> String {
    let j = json;
    let chat = |column: &str| format!("{column} IN (SELECT id FROM legacy.chat_sessions)");
    let run = |column: &str| format!("{column} IN (SELECT id FROM legacy.runs)");
    format!(
        "
INSERT INTO local_projects (id, name, slug, github_owner, github_repo, github_sync_enabled,
    baseline_branch, repo_path, run_command, paper_id, workspace_state_json, icon_json,
    settings_json, proposal_id, created_at, updated_at)
SELECT p.id, p.name, p.slug, p.github_owner, p.github_repo, p.github_sync_enabled,
    p.baseline_branch, p.repo_path, p.run_command, p.paper_id, {}, {}, {}, p.proposal_id,
    p.created_at, p.updated_at
FROM legacy.local_projects p;

INSERT INTO project_moves (project_id, state)
SELECT project_id, jsonb(state_json) FROM legacy.project_moves_in_flight
WHERE json_valid(state_json);

INSERT INTO local_experiments (id, project_id, parent_experiment_id, slug, branch_name, title,
    description, run_command, agent_status, chat_session_id, archived, run_monitor_json,
    created_at, updated_at)
SELECT id, project_id, parent_experiment_id, slug, branch_name, title, description, run_command,
    agent_status, chat_session_id, archived, {}, created_at, updated_at
FROM legacy.local_experiments;

INSERT INTO project_env_vars SELECT project_id, key, value, description, created_at
FROM legacy.project_env_vars WHERE project_id IN (SELECT id FROM local_projects);

INSERT INTO env_var_descriptions SELECT key, description FROM legacy.env_var_descriptions;

INSERT INTO overleaf_links (project_id, tex_path, overleaf_project_id, host, head, baseline, root)
SELECT project_id, tex_path, overleaf_project_id, host, head, {}, root FROM legacy.overleaf_links;

INSERT INTO chat_sessions (id, project_id, harness, native_session_id, native_fork_at, title,
    title_source, model, service_tier, permission_mode, plan_mode, plan_reset_pending,
    reasoning_level, profile_id, archived, context_usage_json, bootstrap_context,
    lit_sources_json, active_leaf_id, parent_session_id, side_parent_session_id,
    side_parent_leaf_id, goal, autonomy, project_move, acp_launch, acp_configuration,
    watch_model, limit_timer_stopped_at, created_at, updated_at)
SELECT s.id, s.project_id, s.harness, s.native_session_id, s.native_fork_at, s.title,
    s.title_source, s.model, s.service_tier, s.permission_mode, s.plan_mode,
    s.plan_reset_pending, s.reasoning_level, s.profile_id, s.archived, {}, s.bootstrap_context,
    {}, s.active_leaf_id, s.parent_session_id, s.side_parent_session_id, s.side_parent_leaf_id,
    s.goal, s.autonomy,
    CASE WHEN m.session_id IS NOT NULL THEN jsonb_object('name', m.name, 'path', m.path,
        'requested_at', m.requested_at, 'proposal_id', m.proposal_id,
        'scratch', CASE WHEN m.scratch IS NULL THEN NULL WHEN m.scratch THEN json('true')
            ELSE json('false') END) END,
    {}, {},
    CASE WHEN w.chat_session_id IS NOT NULL THEN jsonb_object('route', w.route) END,
    t.stopped_at, s.created_at, s.updated_at
FROM legacy.chat_sessions s
LEFT JOIN legacy.chat_project_moves m ON m.session_id = s.id
LEFT JOIN legacy.acp_sessions a ON a.session_id = s.id
LEFT JOIN legacy.chat_watch_models w ON w.chat_session_id = s.id
LEFT JOIN legacy.chat_limit_timer_stops t ON t.session_id = s.id;

UPDATE chat_sessions SET
    delegate_parent_id = (SELECT d.parent_session_id FROM legacy.chat_delegates d
        WHERE d.session_id = chat_sessions.id
          AND d.parent_session_id IN (SELECT id FROM legacy.chat_sessions)),
    may_delegate = (SELECT d.may_delegate FROM legacy.chat_delegates d
        WHERE d.session_id = chat_sessions.id),
    delegated_at = (SELECT d.created_at FROM legacy.chat_delegates d
        WHERE d.session_id = chat_sessions.id)
WHERE id IN (SELECT d.session_id FROM legacy.chat_delegates d
    WHERE d.parent_session_id IN (SELECT id FROM legacy.chat_sessions));

INSERT INTO chat_messages (rowid, id, session_id, role, parts_json, parent_id,
    base_native_session_id, result_native_session_id, native_harness, result_native_message_id,
    created_at, completed_at)
SELECT rowid, id, session_id, role, {}, parent_id, base_native_session_id,
    result_native_session_id, native_harness, result_native_message_id, created_at, completed_at
FROM legacy.chat_messages WHERE {} ORDER BY rowid;

INSERT INTO chat_turns (rowid, id, session_id, user_message_id, assistant_message_id,
    client_turn_id, request_hash, prepared_input, flag_input, settings_json, state,
    delivery_state, attempt_count, next_retry_at, error_kind, error_message, recovery_action,
    recovered_by_turn_id, restart_retried, checkpoint_keep_id, checkpoint_offset,
    checkpoint_state, checkpoint_updated_at, created_at, updated_at)
SELECT t.rowid, t.id, t.session_id, t.user_message_id, t.assistant_message_id, t.client_turn_id,
    t.request_hash, t.prepared_input, t.flag_input, {}, t.state, t.delivery_state,
    t.attempt_count, t.next_retry_at, t.error_kind, t.error_message, t.recovery_action,
    t.recovered_by_turn_id, t.restart_retried, c.keep_id, c.offset, {}, c.updated_at,
    t.created_at, t.updated_at
FROM legacy.chat_turns t
LEFT JOIN legacy.chat_turn_checkpoints c ON c.turn_id = t.id
    AND t.state IN ('preparing', 'retrying', 'running')
WHERE {} ORDER BY t.rowid;

INSERT INTO chat_steer_receipts SELECT session_id, client_turn_id, request_hash, delivered
FROM legacy.chat_steer_receipts WHERE {};

INSERT INTO chat_queued_messages (rowid, id, session_id, client_turn_id, request_hash,
    payload_json, created_at)
SELECT rowid, id, session_id, client_turn_id, request_hash, {}, created_at
FROM legacy.chat_queued_messages WHERE {} ORDER BY rowid;

INSERT INTO chat_subscriptions (subscriber_session_id, target_session_id, paused, told_turn_id,
    told_prompt_id, created_at)
SELECT subscriber_session_id, target_session_id, paused, told_turn_id, told_prompt_id, created_at
FROM legacy.chat_subscriptions WHERE {} AND {};

INSERT INTO chat_reports SELECT chat_session_id, enabled, confirmed_at, error, error_at, due_at,
    turn_due_at, read_version
FROM legacy.chat_reports WHERE {};
INSERT INTO chat_report_versions SELECT id, chat_session_id, written_at, body
FROM legacy.chat_report_versions WHERE {};
INSERT INTO chat_report_notes SELECT id, chat_session_id, note
FROM legacy.chat_report_notes WHERE {};

INSERT INTO runs (id, experiment_id, project_id, chat_session_id, status, backend_json, command,
    commit_sha, result_markdown, cancel_requested, cancel_reason, cancel_unconfirmed,
    cancel_accepted_at, contact, spec_digest, submission_attempt, submission_fence, launch_spec,
    notify_cursor, waiting_reason, price_json, billed_json, monitor_config_json, monitor_state,
    stop_context_json, telemetry_identity, telemetry_report, created_at, updated_at, started_at,
    ended_at, exit_code)
SELECT r.id, r.experiment_id, r.project_id, r.chat_session_id, r.status, {}, r.command,
    r.commit_sha, r.result_markdown, r.cancel_requested, r.cancel_reason, {},
    r.cancel_accepted_at, {}, r.spec_digest, r.submission_attempt, {}, {}, {}, r.waiting_reason,
    {}, {}, {}, {}, {}, {}, {}, r.created_at, r.updated_at, r.started_at, r.ended_at, r.exit_code
FROM legacy.runs r
LEFT JOIN legacy.run_monitor_state m ON m.run_id = r.id
LEFT JOIN legacy.run_telemetry t ON t.run_id = r.id;

INSERT INTO chat_runs (chat_session_id, run_id, subscribed_at, dismissed, woken_at)
SELECT chat_session_id, run_id, MAX(subscribed_at), MAX(dismissed), MAX(woken_at) FROM (
    SELECT chat_session_id, run_id, created_at AS subscribed_at, 0 AS dismissed, NULL AS woken_at
    FROM legacy.run_subscriptions
    UNION ALL SELECT chat_session_id, run_id, NULL, 1, NULL FROM legacy.run_dismissals
    UNION ALL SELECT chat_session_id, run_id, NULL, 0, requested_at FROM legacy.chat_run_wakeups
) WHERE {} AND {}
GROUP BY chat_session_id, run_id;

INSERT INTO run_notices (id, run_id, chat_session_id, kind, flag_id, dedupe, body, created_at,
    client_turn_id, delivered_at, delivery_failures, first_failure_at, next_delivery_at,
    delivery_error, retired_at)
SELECT id, run_id, chat_session_id, kind, '', dedupe, body, created_at, client_turn_id,
    delivered_at, delivery_failures, first_failure_at, next_delivery_at, delivery_error, retired_at
FROM legacy.run_notices WHERE {} AND {} ORDER BY id;

INSERT INTO run_notices (run_id, chat_session_id, kind, flag_id, dedupe, body, created_at,
    client_turn_id, delivered_at, delivery_failures, first_failure_at, next_delivery_at,
    delivery_error, retired_at)
SELECT run_id, chat_session_id, 'flag_wake', flag_id, dedupe, body, created_at, client_turn_id,
    delivered_at, delivery_failures, first_failure_at, next_delivery_at, delivery_error, retired_at
FROM legacy.flag_wakes WHERE {} AND {} ORDER BY id;

INSERT INTO run_jobs (run_id, kind, done, collected, attempts, next_attempt_at, last_error)
SELECT run_id, 'log', done, collected, attempts, next_attempt_at, last_error
FROM legacy.log_collections WHERE {};
INSERT INTO run_jobs (run_id, kind, done, refold, attempts, next_attempt_at)
SELECT run_id, 'signal', done, refold, attempts, next_attempt_at
FROM legacy.signal_collections WHERE {};

INSERT INTO run_monitor_events SELECT run_id, seq, kind, created_at, {}
FROM legacy.run_monitor_events WHERE {};

INSERT INTO watch_counts SELECT run_id, pattern, lines, offset, ident
FROM legacy.watch_counts WHERE {};

INSERT INTO watch_looks SELECT id, chat_session_id, kind, state, reason, created_at, done_at,
    summary_template, summary_text, {}, error
FROM legacy.watch_looks WHERE {};

INSERT INTO watch_look_runs SELECT look_id, run_id, key, role, result, template, text, whole,
    {}, {}
FROM legacy.watch_look_runs
WHERE look_id IN (SELECT id FROM watch_looks) AND {};

INSERT INTO watch_auth_refusals SELECT harness, profile, revision FROM legacy.watch_auth_refusals;

INSERT INTO remote_cleanups SELECT run_id, {}, deleted, attempts, next_attempt_at, last_error
FROM legacy.remote_cleanups;

INSERT INTO hosts (alias)
SELECT alias FROM legacy.engine_host_auth
UNION SELECT alias FROM legacy.engine_hosts
UNION SELECT host FROM legacy.ssh_host_tests
UNION SELECT host FROM legacy.remote_source_sweeps;
UPDATE hosts SET auth = (SELECT {} FROM legacy.engine_host_auth a WHERE a.alias = hosts.alias);
UPDATE hosts SET (reachable, tools_found, missing_tools, test_error, tested_at) = (
    SELECT t.reachable, t.tools_found, t.missing_tools, t.error, t.tested_at
    FROM legacy.ssh_host_tests t WHERE t.host = hosts.alias)
WHERE alias IN (SELECT host FROM legacy.ssh_host_tests);
INSERT INTO host_roots (alias, root, state)
SELECT alias, root, {} FROM legacy.engine_hosts;
INSERT INTO host_roots (alias, root, sweep_due_at)
SELECT host, root, due_at FROM legacy.remote_source_sweeps WHERE true
ON CONFLICT (alias, root) DO UPDATE SET sweep_due_at = excluded.sweep_due_at;

INSERT INTO native_invocation_identities SELECT harness, call_id, {}, session_id, created_at
FROM legacy.native_invocation_identities
WHERE session_id IS NULL OR {};

INSERT INTO telemetry_pending_events SELECT event_id, {} FROM legacy.telemetry_pending_events;
INSERT INTO native_usage_totals SELECT harness, native_scope, {} FROM legacy.native_usage_totals;
INSERT INTO native_usage_baselines SELECT execution_id, prefix, {}
FROM legacy.native_usage_baselines;
INSERT INTO chat_usage_executions SELECT execution_id, turn_id, harness, report_id, suppressed,
    outcome FROM legacy.chat_usage_executions;
INSERT INTO chat_usage_samples SELECT execution_id, sample_id, harness, model, provider, {},
    complete, cost_micros, cost_currency, recorded_at FROM legacy.chat_usage_samples;
INSERT INTO usage_limits SELECT harness, profile, reset_at, since FROM legacy.usage_limits;
INSERT INTO dismissed_announcements SELECT id FROM legacy.dismissed_announcements;

DELETE FROM ui_state;
INSERT INTO ui_state (id, onboarding_completed, tour_completed, preferred_harness,
    preferred_model, preferred_service_tier, preferred_permission_mode,
    preferred_reasoning_level, preferred_autonomy, preferred_profile, workspace_state_json,
    nested_delegation, run_banner, run_watching, opencode_free_models, opencode_review_model,
    favorite_models, hidden_models, hidden_agents, model_section_order,
    collapsed_model_sections, model_sightings, seen_nudges, status_for_new_chats, machine_icon,
    machine_names, created_at)
SELECT 1, onboarding_completed, tour_completed, preferred_harness, preferred_model,
    preferred_service_tier, preferred_permission_mode, preferred_reasoning_level,
    preferred_autonomy, preferred_profile, {}, nested_delegation, run_banner, run_watching,
    opencode_free_models, opencode_review_model, {}, {}, {}, {}, {}, {}, {},
    status_for_new_chats, {}, {}, COALESCE(created_at, {now})
FROM legacy.ui_state WHERE id = 1;

INSERT INTO swarms SELECT id, project_id, session_id, title, goal, status, {},
    user_last_read_post_id, started_at, ends_at, ended_at, stop_reason, companion_session_id,
    companion_last_read_post_id, checkin_interval_ms, checkin_paused, next_checkin_at,
    last_checkin_at, created_at, updated_at
FROM legacy.swarms WHERE {};
INSERT INTO swarm_members SELECT id, swarm_id, session_id, name, shape, tone, harness,
    profile_id, model, reasoning_level, status_line, last_read_post_id, last_woken_post_id,
    review_count, last_reviewed_at, created_at
FROM legacy.swarm_members WHERE swarm_id IN (SELECT id FROM swarms);
INSERT INTO swarm_posts SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id,
    body, {}, created_at
FROM legacy.swarm_posts WHERE swarm_id IN (SELECT id FROM swarms);
INSERT INTO swarm_mentions SELECT post_id, swarm_id, target
FROM legacy.swarm_mentions WHERE post_id IN (SELECT id FROM swarm_posts);
INSERT INTO swarm_run_posts SELECT swarm_id, run_id, phase, post_id
FROM legacy.swarm_run_posts WHERE swarm_id IN (SELECT id FROM swarms);

INSERT INTO chat_search (rowid, text)
SELECT t.message_rowid, t.text FROM chat_search_text t
JOIN chat_messages m ON m.rowid = t.message_rowid
WHERE m.role != 'assistant' OR m.completed_at IS NOT NULL;
",
        j("p.workspace_state_json"),
        j("p.icon_json"),
        j("p.settings_json"),
        j("run_monitor_json"),
        json_or("baseline", "{}"),
        j("s.context_usage_json"),
        j("s.lit_sources_json"),
        j("a.launch_json"),
        j("a.configuration_json"),
        json_or("parts_json", "[]"),
        chat("session_id"),
        json_or("t.settings_json", "{}"),
        j("c.state_json"),
        chat("t.session_id"),
        chat("session_id"),
        json_or("payload_json", "{}"),
        chat("session_id"),
        chat("subscriber_session_id"),
        chat("target_session_id"),
        chat("chat_session_id"),
        chat("chat_session_id"),
        chat("chat_session_id"),
        json_or("r.backend_json", "{}"),
        j("r.cancel_unconfirmed"),
        j("r.contact"),
        j("r.submission_fence"),
        j("r.launch_spec"),
        j("r.notify_cursor"),
        j("r.price_json"),
        j("r.billed_json"),
        j("r.monitor_config_json"),
        j("m.state_json"),
        j("r.stop_context_json"),
        j("t.identity_json"),
        j("t.report_json"),
        chat("chat_session_id"),
        run("run_id"),
        chat("chat_session_id"),
        run("run_id"),
        chat("chat_session_id"),
        run("run_id"),
        run("run_id"),
        run("run_id"),
        json_or("body_json", "{}"),
        run("run_id"),
        run("run_id"),
        j("usage_json"),
        chat("chat_session_id"),
        j("basis_json"),
        j("cursor_json"),
        run("run_id"),
        json_or("backend_json", "{}"),
        j("a.state_json"),
        j("state_json"),
        j("identity_json"),
        chat("session_id"),
        json_or("payload_json", "{}"),
        json_or("totals_json", "{}"),
        j("totals_json"),
        json_or("usage_json", "{}"),
        j("workspace_state_json"),
        j("favorite_models"),
        j("hidden_models"),
        j("hidden_agents"),
        j("model_section_order"),
        j("collapsed_model_sections"),
        j("model_sightings"),
        j("seen_nudges"),
        j("machine_icon"),
        j("machine_names"),
        json_or("config_json", "{}"),
        chat("session_id"),
        j("meta_json"),
    )
}

#[derive(QueryableByName)]
struct Wakeup {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Text)]
    chat_session_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = BigInt)]
    requested_at: i64,
}

#[derive(QueryableByName)]
struct LostRun {
    #[diesel(sql_type = Text)]
    id: String,
}

fn transfer(dir: &Path, copy: &Path, importing: &Path) -> Result<()> {
    let mut conn = connect(importing)?;
    migrate(&mut conn, importing)?;
    conn.batch_execute("PRAGMA foreign_keys = OFF")?;
    diesel::sql_query("ATTACH DATABASE ? AS legacy")
        .bind::<Text, _>(
            copy.to_str()
                .ok_or_else(|| anyhow!("{} is not valid UTF-8", copy.display()))?,
        )
        .execute(&mut conn)?;
    let now = now_ms();
    let store = Store::wrap(conn, dir.to_path_buf());
    let tx = store.begin_immediate()?;
    store.conn().batch_execute(&transfer_sql(now))?;
    let wakeups: Vec<Wakeup> = diesel::sql_query(
        "SELECT w.run_id, w.chat_session_id, w.state, w.requested_at
         FROM legacy.chat_run_wakeups w
         WHERE w.engine_migrated = 0
           AND w.run_id IN (SELECT id FROM runs)
           AND w.chat_session_id IN (SELECT id FROM chat_sessions)
         ORDER BY w.run_id, w.chat_session_id",
    )
    .load(&mut *store.conn())?;
    let lost: Vec<LostRun> = diesel::sql_query(
        "SELECT id FROM runs
         WHERE status IN ('submitting', 'starting', 'running')
           AND json_extract(backend_json, '$.kind') IS NOT 'engine'
         ORDER BY id",
    )
    .load(&mut *store.conn())?;
    for run in &lost {
        diesel::sql_query(
            "UPDATE runs SET status = 'lost', ended_at = MAX(created_at, ?2), updated_at = ?2,
                 result_markdown = ?3
             WHERE id = ?1",
        )
        .bind::<Text, _>(&run.id)
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(LEGACY_RUN_LOST)
        .execute(&mut *store.conn())?;
    }
    for wakeup in &wakeups {
        if matches!(wakeup.state.as_str(), "pending" | "claimed") {
            store.subscribe_run(&wakeup.run_id, &wakeup.chat_session_id, wakeup.requested_at)?;
        }
    }
    let mut finished: Vec<String> = lost.into_iter().map(|run| run.id).collect();
    finished.extend(
        wakeups
            .iter()
            .filter(|wakeup| matches!(wakeup.state.as_str(), "pending" | "claimed"))
            .map(|wakeup| wakeup.run_id.clone()),
    );
    finished.sort();
    finished.dedup();
    for run_id in finished {
        let Some(run) = store.get_run(&run_id)? else {
            continue;
        };
        if !matches!(run.status.as_str(), "done" | "failed" | "lost") {
            continue;
        }
        notify_finished(&store, &run, now)?;
    }
    tx.commit()?;
    let mut conn = store.into_conn();
    conn.batch_execute("DETACH DATABASE legacy; PRAGMA foreign_keys = ON;")?;
    let violations: i64 = diesel::select(diesel::dsl::sql::<BigInt>(
        "(SELECT COUNT(*) FROM pragma_foreign_key_check)",
    ))
    .get_result(&mut conn)?;
    if violations > 0 {
        return Err(anyhow!(
            "internal: the imported database breaks {violations} of its own references"
        ));
    }
    conn.batch_execute("PRAGMA journal_mode = DELETE")?;
    Ok(())
}

fn notify_finished(store: &Store, run: &StoredRun, now: i64) -> Result<()> {
    let body = store.terminal_notice_body(run)?;
    for chat in store.run_subscribers(&run.id)? {
        store.insert_run_notice(&run.id, &chat, TERMINAL, TERMINAL, &body, now)?;
    }
    Ok(())
}
