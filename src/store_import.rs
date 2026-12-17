mod legacy_upgrade;

use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};

use store::schema::runs;
use store::{
    connect, establish, is_db_locked, migrate, read_only_uri, Store, StoredRun, ATTENTION,
    IMPORTING_STORE_FILE, LEGACY_STORE_FILE, RECOVERED, STORE_FILE, TERMINAL,
};
use system::error::{anyhow, bail, Context, Result};
use system::now_ms;

const LAST_LEGACY_VERSION: &str = "0.2.32";
const LAST_LEGACY_SCHEMA: i64 = 2;
const IMPORTED_READER: i64 = 2;
const UPGRADING_FILE: &str = "orx.db.upgrade";

const LEGACY_RUN_LOST: &str = "This run was started by orx 0.2.x, and this version of orx \
     cannot check or stop it, so how it ended is unknown. It may still be running and using its \
     machine. Before running the experiment again, ask the user to look on that machine and stop \
     the run there if it is still going.";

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

pub(crate) fn prepare(dir: &Path) -> Result<()> {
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
    let older = require_known_schema(&legacy, &source)?;
    let importing = dir.join(IMPORTING_STORE_FILE);
    let upgrading = dir.join(UPGRADING_FILE);
    let leftovers = || {
        for leftover in [&importing, &upgrading] {
            if let Err(error) = remove_with_sidecars(leftover) {
                eprintln!("orx up: a leftover of the import was not removed: {error:#}");
            }
        }
    };
    let source = match older {
        false => source,
        true => match upgrade(&legacy, &source, &upgrading) {
            Ok(source) => source,
            Err(error) => {
                leftovers();
                let path = legacy.display();
                if retryable(&error) {
                    bail!(
                        "Could not update a copy of {path} for the import, and {path} has not \
                         been changed. Start orx again to retry. The error was: {error:#}"
                    );
                }
                bail!(
                    "{path} was last updated by an orx older than {LAST_LEGACY_VERSION}, and \
                     this version of orx could not update a copy of it for the import: \
                     {error:#}. Install orx {LAST_LEGACY_VERSION} from \
                     {}/releases/tag/v{LAST_LEGACY_VERSION}, start it once so it updates \
                     {path}, then install this version again and start it. {path} has not been \
                     changed.",
                    account::updates::REPO_URL
                );
            }
        },
    };
    let imported = remove_with_sidecars(&importing)
        .and_then(|()| transfer(dir, &source, &importing))
        .and_then(|report| {
            fence(&legacy).with_context(|| {
                format!(
                    "Could not mark {} as imported, which keeps orx 0.2.x from writing to it \
                     after the import",
                    legacy.display()
                )
            })?;
            remove_with_sidecars(&store)?;
            std::fs::rename(&importing, &store).with_context(|| {
                format!(
                    "Could not move {} to {}",
                    importing.display(),
                    store.display()
                )
            })?;
            Ok(report)
        })
        .map_err(|error| {
            let legacy = legacy.display();
            let unchanged = format!(
                "Could not import {legacy} into {}, and {legacy} still holds everything it held.",
                store.display()
            );
            if retryable(&error) {
                anyhow!("{unchanged} Start orx again to retry the import. The error was: {error:#}")
            } else {
                anyhow!(
                    "{unchanged} Starting orx again will fail the same way. Report this message \
                     with `orx feedback` and keep {legacy}, so that a version of orx with a fix \
                     can import it. To use orx before then, run `orx delete database`: it \
                     permanently deletes {legacy} and the projects, chats and run records in it, \
                     and orx starts empty. Project folders are not deleted. The error was: \
                     {error:#}"
                )
            }
        });
    leftovers();
    for note in imported? {
        eprintln!(
            "orx up: imported {}, but {}. {} keeps the originals.",
            legacy.display(),
            note.plain,
            legacy.display()
        );
        eprintln!("orx up: import detail: {}.", note.detail);
    }
    Ok(())
}

fn fence(legacy: &Path) -> Result<()> {
    let path = legacy
        .to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8", legacy.display()))?;
    establish(path, legacy)?.batch_execute(&format!(
        "CREATE TABLE IF NOT EXISTS store_metadata (key TEXT PRIMARY KEY, value INTEGER NOT NULL); \
         INSERT INTO store_metadata (key, value) VALUES ('min_reader_version', {IMPORTED_READER}) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value"
    ))?;
    Ok(())
}

pub(crate) fn not_a_database(path: &Path, cause: &str) -> Option<system::error::Error> {
    (cause.contains("not a database") || cause.contains("malformed")).then(|| {
        anyhow!(
            "{} is not a database orx can read ({cause}). It has not been changed. Replace it \
             with a backup copy and start orx again, or run `orx delete database` to permanently \
             delete it and start orx empty.",
            path.display()
        )
    })
}

fn retryable(error: &system::error::Error) -> bool {
    is_db_locked(error)
        || error.chain().any(|cause| {
            cause.downcast_ref::<std::io::Error>().is_some()
                || cause.downcast_ref::<diesel::ConnectionError>().is_some()
                || matches!(
                    cause.downcast_ref::<diesel::result::Error>(),
                    Some(diesel::result::Error::DatabaseError(_, info))
                        if ["disk is full", "disk I/O error", "unable to open database file"]
                            .iter()
                            .any(|transient| info.message().contains(transient))
                )
                || matches!(
                    cause
                        .downcast_ref::<rusqlite::Error>()
                        .and_then(rusqlite::Error::sqlite_error_code),
                    Some(
                        rusqlite::ErrorCode::DiskFull
                            | rusqlite::ErrorCode::SystemIoFailure
                            | rusqlite::ErrorCode::CannotOpen
                            | rusqlite::ErrorCode::DatabaseBusy
                            | rusqlite::ErrorCode::DatabaseLocked
                    )
                )
        })
}

fn upgrade(legacy: &Path, source: &str, upgrading: &Path) -> Result<String> {
    let copy = system::paths::absolute(upgrading)
        .with_context(|| format!("Could not find the full path of {}", upgrading.display()))?;
    let copy = copy
        .to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8", upgrading.display()))?
        .replace('\'', "''");
    remove_with_sidecars(upgrading)?;
    establish(source, legacy)?
        .batch_execute(&format!("VACUUM INTO '{copy}'"))
        .with_context(|| {
            format!(
                "Could not copy {} to {}",
                legacy.display(),
                upgrading.display()
            )
        })?;
    legacy_upgrade::upgrade(upgrading).with_context(|| {
        format!(
            "Could not update {} the way orx {LAST_LEGACY_VERSION} does",
            upgrading.display()
        )
    })?;
    let source = read_only_uri(upgrading)?;
    if require_known_schema(upgrading, &source)? {
        bail!(
            "{} is still older than orx {LAST_LEGACY_VERSION} after the update",
            upgrading.display()
        );
    }
    Ok(source)
}

fn require_known_schema(legacy: &Path, source: &str) -> Result<bool> {
    let unread = |error: diesel::result::Error| {
        let text = error.to_string();
        not_a_database(legacy, &text).unwrap_or_else(|| {
            anyhow!(
                "Could not read {}, so it was not imported: {text}",
                legacy.display()
            )
        })
    };
    let mut conn = establish(source, legacy)?;
    let version: i64 = diesel::select(sql::<BigInt>(
        "(SELECT user_version FROM pragma_user_version)",
    ))
    .get_result(&mut conn)
    .map_err(unread)?;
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
    let orx: bool = diesel::select(sql::<Bool>(
        "EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'local_projects')",
    ))
    .get_result(&mut conn)
    .map_err(unread)?;
    if !orx {
        bail!(
            "{path} has no local_projects table, so it is not a database orx wrote, and nothing \
             was imported from it. It has not been changed. Move it out of the data directory, \
             then start orx again."
        );
    }
    if version > LAST_LEGACY_SCHEMA || reader.is_some_and(|reader| reader > IMPORTED_READER) {
        bail!(
            "{path} was written by an orx newer than {LAST_LEGACY_VERSION} (schema version \
             {version}, minimum reader version {}), and this version of orx imports only what \
             orx {LAST_LEGACY_VERSION} writes (schema version {LAST_LEGACY_SCHEMA}). Update orx, \
             then start it again. {path} has not been changed.",
            reader.unwrap_or(1)
        );
    }
    Ok(version < LAST_LEGACY_SCHEMA || !complete)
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
FROM legacy.local_experiments WHERE project_id IN (SELECT id FROM local_projects);

INSERT INTO project_env_vars SELECT project_id, key, value, description, created_at
FROM legacy.project_env_vars WHERE project_id IN (SELECT id FROM local_projects);

INSERT INTO env_var_descriptions SELECT key, description FROM legacy.env_var_descriptions;

INSERT INTO overleaf_links (project_id, tex_path, overleaf_project_id, host, head, baseline, root)
SELECT project_id, tex_path, overleaf_project_id, host, head, @json(baseline, '{}'), root
FROM legacy.overleaf_links WHERE project_id IN (SELECT id FROM local_projects);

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
        'requestedAt', m.requested_at, 'proposal', m.proposal_id,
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
    stop_context_json, telemetry_report, created_at, updated_at, started_at,
    ended_at, exit_code)
SELECT r.id, r.experiment_id, r.project_id, r.chat_session_id, r.status,
    @json(r.backend_json, '{}'), r.command, r.commit_sha, r.result_markdown, r.cancel_requested,
    r.cancel_reason, @json(r.cancel_unconfirmed), r.cancel_accepted_at, @json(r.contact),
    r.spec_digest, r.submission_attempt, @json(r.submission_fence), @json(r.launch_spec),
    @json(r.notify_cursor), r.waiting_reason, @json(r.price_json), @json(r.billed_json),
    @json(r.monitor_config_json),
    CASE WHEN json_valid(m.state_json) THEN
        CASE WHEN json_type(m.state_json) = 'object' THEN jsonb(m.state_json) END END,
    @json(r.stop_context_json),
    @json(t.report_json), r.created_at, r.updated_at, r.started_at,
    r.ended_at, r.exit_code
FROM legacy.runs r
LEFT JOIN legacy.run_monitor_state m ON m.run_id = r.id
LEFT JOIN legacy.run_telemetry t ON t.run_id = r.id;

INSERT INTO chat_runs (chat_session_id, run_id, subscribed_at, dismissed, woken_at)
SELECT chat_session_id, run_id, MAX(subscribed_at), MAX(dismissed), MAX(woken_at) FROM (
    SELECT chat_session_id, run_id, created_at AS subscribed_at, 0 AS dismissed, NULL AS woken_at
    FROM legacy.run_subscriptions
    UNION ALL SELECT chat_session_id, run_id, NULL, 1, NULL FROM legacy.run_dismissals
    UNION ALL SELECT w.chat_session_id, w.run_id,
        CASE WHEN w.engine_migrated = 0 AND w.state IN ('pending', 'claimed')
            AND r.status NOT IN ('done', 'failed', 'cancelled', 'lost') THEN w.requested_at END,
        0, w.requested_at
    FROM legacy.chat_run_wakeups w LEFT JOIN legacy.runs r ON r.id = w.run_id
) WHERE chat_session_id IN (SELECT id FROM chat_sessions) AND run_id IN (SELECT id FROM runs)
GROUP BY chat_session_id, run_id;

INSERT INTO run_notices (id, run_id, chat_session_id, kind, flag_id, dedupe, body, created_at,
    client_turn_id, delivered_at, delivery_failures, first_failure_at, next_delivery_at,
    delivery_error, retired_at)
SELECT id, run_id, chat_session_id, kind, '', dedupe, body, created_at, client_turn_id,
    delivered_at, delivery_failures, first_failure_at, next_delivery_at, delivery_error, retired_at
FROM legacy.run_notices
WHERE chat_session_id IN (SELECT id FROM chat_sessions) AND run_id IN (SELECT id FROM runs)
  AND kind <> 'watch_flag'
ORDER BY id;

INSERT INTO run_notices (run_id, chat_session_id, kind, flag_id, dedupe, body, created_at,
    client_turn_id, delivered_at, delivery_failures, first_failure_at, next_delivery_at,
    delivery_error, retired_at)
SELECT run_id, chat_session_id, 'watch_flag', flag_id, dedupe, body, created_at, client_turn_id,
    delivered_at, delivery_failures, first_failure_at, next_delivery_at, delivery_error, retired_at
FROM legacy.flag_wakes
WHERE chat_session_id IN (SELECT id FROM chat_sessions) AND run_id IN (SELECT id FROM runs)
  AND flag_id <> ''
ORDER BY id;

INSERT INTO run_collections (run_id, kind, done, collected, attempts, next_attempt_at, last_error)
SELECT run_id, 'log', done, collected, attempts, next_attempt_at, last_error
FROM legacy.log_collections WHERE run_id IN (SELECT id FROM runs);
INSERT INTO run_collections (run_id, kind, done, refold, attempts, next_attempt_at)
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
SELECT harness, call_id, jsonb(identity_json), session_id, created_at
FROM legacy.native_invocation_identities
WHERE json_valid(identity_json)
  AND (session_id IS NULL OR session_id IN (SELECT id FROM chat_sessions));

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
INSERT INTO usage_limits (harness, profile, reset_at, since) SELECT harness, profile, reset_at, since FROM legacy.usage_limits;
INSERT INTO dismissed_announcements SELECT id FROM legacy.dismissed_announcements;

INSERT OR REPLACE INTO ui_state (id, onboarding_completed, tour_completed, preferred_agent,
    workspace_state_json, nested_delegation,
    run_banner, run_watching, opencode_free_models, opencode_review_model, favorite_models,
    hidden_models, hidden_agents, model_section_order, collapsed_model_sections,
    model_sightings, seen_nudges, status_for_new_chats, machine_icon, machine_names, created_at)
SELECT 1, onboarding_completed, tour_completed,
    CASE WHEN preferred_harness IS NOT NULL THEN jsonb_object('profile', preferred_profile,
        'harness', preferred_harness, 'model', preferred_model,
        'serviceTier', preferred_service_tier, 'permissionMode', preferred_permission_mode,
        'reasoningLevel', preferred_reasoning_level) END,
    @json(workspace_state_json), nested_delegation, run_banner, run_watching,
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

struct Note {
    plain: String,
    detail: String,
}

fn records(table: &str, count: i64) -> String {
    let (one, many) = match table {
        "acp_sessions" => ("agent session", "agent sessions"),
        "chat_delegates" => ("chat delegation", "chat delegations"),
        "chat_limit_timer_stops" => ("usage-limit pause", "usage-limit pauses"),
        "chat_messages" => ("message", "messages"),
        "chat_project_moves" => ("chat move", "chat moves"),
        "chat_queued_messages" => ("queued message", "queued messages"),
        "chat_report_notes" => ("report note", "report notes"),
        "chat_report_versions" => ("report version", "report versions"),
        "chat_reports" => ("report", "reports"),
        "chat_sessions" => ("chat", "chats"),
        "chat_steer_receipts" => ("steering message", "steering messages"),
        "chat_subscriptions" => (
            "chat following another chat",
            "chats following another chat",
        ),
        "chat_turn_checkpoints" => ("turn checkpoint", "turn checkpoints"),
        "chat_turns" => ("agent turn", "agent turns"),
        "chat_watch_models" => ("watch setting", "watch settings"),
        "dismissed_announcements" => ("dismissed announcement", "dismissed announcements"),
        "env_var_descriptions" | "project_env_vars" => {
            ("environment variable", "environment variables")
        }
        "flag_wakes" => ("run flag alert", "run flag alerts"),
        "local_experiments" => ("experiment", "experiments"),
        "local_projects" => ("project", "projects"),
        "overleaf_links" => ("Overleaf link", "Overleaf links"),
        "project_moves_in_flight" => ("unfinished project move", "unfinished project moves"),
        "remote_cleanups" => ("remote cleanup", "remote cleanups"),
        "run_dismissals" => ("dismissed run", "dismissed runs"),
        "run_notices" | "chat_run_wakeups" => ("run notification", "run notifications"),
        "run_subscriptions" => ("chat following a run", "chats following a run"),
        "run_telemetry" => ("run detail record", "run detail records"),
        "runs" => ("run", "runs"),
        "swarm_members" => ("swarm member", "swarm members"),
        "swarm_mentions" => ("swarm mention", "swarm mentions"),
        "swarm_posts" => ("swarm post", "swarm posts"),
        "swarm_run_posts" => ("swarm run post", "swarm run posts"),
        "swarms" => ("swarm", "swarms"),
        "telemetry_pending_events" => ("unsent telemetry event", "unsent telemetry events"),
        "ui_state" => ("app setting", "app settings"),
        "usage_limits" => ("usage limit", "usage limits"),
        "chat_usage_executions"
        | "chat_usage_samples"
        | "native_usage_baselines"
        | "native_usage_totals"
        | "native_invocation_identities" => ("usage record", "usage records"),
        "engine_host_auth" | "engine_hosts" | "ssh_host_tests" | "remote_source_sweeps" => {
            ("machine record", "machine records")
        }
        "log_collections" | "signal_collections" => ("run log record", "run log records"),
        "run_monitor_events" | "run_monitor_state" => {
            ("run monitoring record", "run monitoring records")
        }
        table if table.starts_with("watch_") => ("run watch record", "run watch records"),
        _ => ("saved record", "saved records"),
    };
    format!("{count} {}", if count == 1 { one } else { many })
}

fn was(count: i64) -> &'static str {
    if count == 1 {
        "was"
    } else {
        "were"
    }
}

fn unreadable_json(conn: &mut SqliteConnection, json: &regex::Regex) -> Result<Vec<Note>> {
    let mut report = Vec::new();
    const UNREADABLE: &str = "{records} could not be read and {was} not carried over";
    const RESET: &str =
        "{records} had details that could not be read, and those details were reset";
    let mut note = |table: &str, filter: &str, plain: &str, what: &str| -> Result<()> {
        let found: i64 = diesel::select(sql::<BigInt>(&format!(
            "(SELECT COUNT(*) FROM legacy.{table} WHERE {filter})"
        )))
        .get_result(conn)?;
        if found > 0 {
            report.push(Note {
                plain: plain
                    .replace("{records}", &records(table, found))
                    .replace("{was}", was(found)),
                detail: format!("{found} {what}"),
            });
        }
        Ok(())
    };
    let mut count = |table: &str, column: &str, used: &str| {
        note(
            table,
            &format!("{column} IS NOT NULL AND NOT json_valid({column})"),
            if used.starts_with("left those") {
                UNREADABLE
            } else {
                RESET
            },
            &format!("{table} rows have a {column} that is not valid JSON, and the import {used}"),
        )
    };
    count(
        "project_moves_in_flight",
        "state_json",
        "left those interrupted project moves out",
    )?;
    count(
        "native_invocation_identities",
        "identity_json",
        "left those rows out",
    )?;
    count("run_monitor_state", "state_json", "left it empty")?;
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
    note(
        "run_monitor_state",
        "CASE WHEN json_valid(state_json) THEN json_type(state_json) <> 'object' END",
        RESET,
        "run_monitor_state rows have a state_json that is not a JSON object, and the import \
         left it empty",
    )?;
    note(
        "flag_wakes",
        "flag_id = ''",
        "{records} that named no flag {was} not carried over",
        "flag_wakes rows have an empty flag_id, and the import left those rows out",
    )?;
    note(
        "run_notices",
        "kind = 'watch_flag'",
        "{records} about a flag that named no flag {was} not carried over",
        "run_notices rows of kind watch_flag carry no flag_id, and the import left those rows out",
    )?;
    Ok(report)
}

#[derive(QueryableByName)]
struct Wakeup {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Text)]
    chat_session_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = BigInt)]
    requested_at: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivered_at: Option<i64>,
    #[diesel(sql_type = Bool)]
    monitoring_alerted: bool,
}

fn migrate_run_wakeups(store: &Store) -> Result<()> {
    let wakeups: Vec<Wakeup> = diesel::sql_query(
        "SELECT w.run_id, w.chat_session_id, w.state, r.status, w.requested_at, w.delivered_at,
            w.monitoring_alerted
         FROM legacy.chat_run_wakeups w JOIN legacy.runs r ON r.id = w.run_id
         WHERE w.engine_migrated = 0 AND w.run_id IN (SELECT id FROM main.runs)
           AND w.chat_session_id IN (SELECT id FROM main.chat_sessions)
         ORDER BY w.run_id, w.chat_session_id",
    )
    .load(&mut *store.conn())?;
    let delivered = |run_id: &str, chat: &str, dedupe: &str, at: i64| -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?4
             WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<Text, _>(dedupe)
        .bind::<BigInt, _>(at)
        .execute(&mut *store.conn())?;
        Ok(())
    };
    for wakeup in wakeups {
        let (run_id, chat) = (&wakeup.run_id, &wakeup.chat_session_id);
        let at = wakeup.delivered_at.unwrap_or(wakeup.requested_at);
        if matches!(wakeup.state.as_str(), "pending" | "claimed")
            && matches!(wakeup.status.as_str(), "done" | "failed" | "lost")
        {
            let Some(run) = ::runs::Runs::get_run(store, run_id)? else {
                continue;
            };
            let body = ::runs::notify::terminal_notice_body(store, &run).unwrap_or_else(|error| {
                eprintln!(
                    "orx up: could not read the log and signals of run {}, so its chats are \
                         told only how it ended: {error:#}",
                    run.id
                );
                format!(
                    "[orx] Run `{}` finished with status **{}**.\n",
                    run.id,
                    compute::label(&format!("status_{}", run.status))
                )
            });
            ::runs::Runs::insert_run_notice(
                store,
                run_id,
                chat,
                TERMINAL,
                TERMINAL,
                &body,
                wakeup.requested_at,
            )?;
        } else if wakeup.state == "delivered" {
            ::runs::Runs::insert_run_notice(
                store,
                run_id,
                chat,
                TERMINAL,
                TERMINAL,
                "",
                wakeup.requested_at,
            )?;
            delivered(run_id, chat, TERMINAL, at)?;
        }
        if wakeup.monitoring_alerted {
            let generation: i64 = diesel::select(
                sql::<BigInt>("(SELECT COUNT(*) FROM run_notices WHERE run_id = ")
                    .bind::<Text, _>(run_id)
                    .sql(" AND chat_session_id = ")
                    .bind::<Text, _>(chat)
                    .sql(" AND kind = ")
                    .bind::<Text, _>(RECOVERED)
                    .sql(")"),
            )
            .get_result(&mut *store.conn())?;
            let dedupe = format!("{ATTENTION}:{generation}");
            ::runs::Runs::insert_run_notice(
                store,
                run_id,
                chat,
                ATTENTION,
                &dedupe,
                "",
                wakeup.requested_at,
            )?;
            delivered(run_id, chat, &dedupe, at)?;
        }
    }
    Ok(())
}

fn orphans(conn: &mut SqliteConnection) -> Result<Vec<Note>> {
    let mut report = Vec::new();
    let legacy_table = regex::Regex::new(r"legacy\.(\w+)(?: (\w)\b)?")?;
    let parent = regex::Regex::new(r"([\w.]+) IN \(SELECT id FROM (\w+)\)")?;
    for statement in TRANSFER_SQL.split(';') {
        if statement.contains("UNION ALL") {
            continue;
        }
        let Some(table) = legacy_table.captures(statement) else {
            continue;
        };
        let mut missing = Vec::new();
        let mut parents = Vec::new();
        for found in parent.captures_iter(statement) {
            let (column, parent) = (&found[1], &found[2]);
            missing.push(format!(
                "({column} IS NOT NULL AND {column} NOT IN (SELECT id FROM main.{parent}))"
            ));
            if !parents.contains(&parent.to_owned()) {
                parents.push(parent.to_owned());
            }
        }
        if missing.is_empty() {
            continue;
        }
        let rows: i64 = diesel::select(sql::<BigInt>(&format!(
            "(SELECT COUNT(*) FROM {} WHERE {})",
            &table[0],
            missing.join(" OR ")
        )))
        .get_result(conn)?;
        if rows > 0 {
            let gone: Vec<String> = parents
                .iter()
                .map(|parent| records(parent, 1).trim_start_matches("1 ").to_owned())
                .collect();
            report.push(Note {
                plain: format!(
                    "{} whose {} no longer exists {} not carried over",
                    records(&table[1], rows),
                    gone.join(" or "),
                    was(rows)
                ),
                detail: format!(
                    "{rows} {} rows refer to {} rows that were not imported, and the import left \
                     those rows out",
                    &table[1],
                    parents.join(" or ")
                ),
            });
        }
    }
    Ok(report)
}

fn transfer(dir: &Path, source: &str, importing: &Path) -> Result<Vec<Note>> {
    let mut conn = connect(importing)?;
    migrate(&mut conn, importing)?;
    conn.batch_execute("PRAGMA foreign_keys = OFF")?;
    diesel::sql_query("ATTACH DATABASE ? AS legacy")
        .bind::<Text, _>(source)
        .execute(&mut conn)?;
    let json = regex::Regex::new(r"@json\(([\w.]+)(?:, ('[^']*'))?\)")?;
    let mut report = unreadable_json(&mut conn, &json)?;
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
    report.extend(orphans(&mut store.conn())?);
    store.conn().batch_execute(&format!(
        "UPDATE runs SET contact = NULL WHERE {LEGACY_RUN}"
    ))?;
    let lost: Vec<StoredRun> = diesel::update(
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
    .returning(StoredRun::as_returning())
    .get_results(&mut *store.conn())?;
    for run in lost {
        let body = ::runs::notify::terminal_notice_body(&store, &run).unwrap_or_else(|error| {
            eprintln!(
                "orx up: could not read the log and signals of run {}, so its chats are \
                     told only that its outcome is unknown: {error:#}",
                run.id
            );
            format!(
                "[orx] Run `{}` finished with status **{}**.\nReason: {LEGACY_RUN_LOST}\n",
                run.id,
                compute::label("status_lost")
            )
        });
        for chat in ::runs::Runs::run_followers(&store, &run.id)? {
            ::runs::Runs::insert_run_notice(
                &store, &run.id, &chat, TERMINAL, TERMINAL, &body, now,
            )?;
        }
    }
    migrate_run_wakeups(&store)?;
    tx.commit()?;
    let mut conn = store.into_conn();
    conn.batch_execute("DETACH DATABASE legacy; PRAGMA foreign_keys = ON;")?;
    let (violations, first): (i64, Option<String>) = diesel::select((
        sql::<BigInt>("(SELECT COUNT(*) FROM pragma_foreign_key_check)"),
        sql::<Nullable<Text>>(
            "(SELECT group_concat(broken, '; ') FROM (SELECT \"table\" || ' row ' \
             || COALESCE(rowid, 'without a rowid') || ' refers to a ' || parent \
             || ' row that was not imported' AS broken FROM pragma_foreign_key_check LIMIT 5))",
        ),
    ))
    .get_result(&mut conn)?;
    if violations > 0 {
        bail!(
            "{violations} imported rows refer to rows that were not imported. The first are: {}",
            first.unwrap_or_default()
        );
    }
    conn.batch_execute("PRAGMA journal_mode = DELETE")?;
    Ok(report)
}
