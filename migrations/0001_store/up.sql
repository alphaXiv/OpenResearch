CREATE TABLE local_projects (
    id                  TEXT PRIMARY KEY NOT NULL,
    name                TEXT NOT NULL,
    slug                TEXT NOT NULL UNIQUE,
    github_owner        TEXT NOT NULL,
    github_repo         TEXT NOT NULL,
    github_sync_enabled BOOLEAN NOT NULL DEFAULT 1,
    baseline_branch     TEXT NOT NULL DEFAULT 'main',
    repo_path           TEXT NOT NULL,
    run_command         TEXT,
    paper_id            TEXT,
    workspace_state_json JSONB BLOB,
    icon_json           JSONB BLOB,
    settings_json       JSONB BLOB,
    proposal_id         TEXT,
    created_at          BIGINT NOT NULL,
    updated_at          BIGINT NOT NULL
);

CREATE TABLE project_moves (
    project_id TEXT PRIMARY KEY NOT NULL,
    state      JSONB BLOB NOT NULL
);

CREATE TABLE local_experiments (
    id                   TEXT PRIMARY KEY NOT NULL,
    project_id           TEXT NOT NULL REFERENCES local_projects(id) ON DELETE CASCADE,
    parent_experiment_id TEXT,
    slug                 TEXT NOT NULL,
    branch_name          TEXT NOT NULL,
    title                TEXT,
    description          TEXT,
    run_command          TEXT NOT NULL,
    chat_session_id      TEXT,
    archived             BOOLEAN NOT NULL DEFAULT 0,
    run_monitor_json     JSONB BLOB,
    created_at           BIGINT NOT NULL,
    updated_at           BIGINT NOT NULL,
    UNIQUE(project_id, slug)
);

CREATE TABLE project_env_vars (
    project_id  TEXT NOT NULL REFERENCES local_projects(id) ON DELETE CASCADE,
    key         TEXT NOT NULL,
    value       TEXT NOT NULL,
    description TEXT,
    created_at  BIGINT NOT NULL,
    PRIMARY KEY (project_id, key)
);

CREATE TABLE env_var_descriptions (
    key         TEXT PRIMARY KEY NOT NULL,
    description TEXT NOT NULL
);

CREATE TABLE overleaf_links (
    project_id          TEXT NOT NULL REFERENCES local_projects(id) ON DELETE CASCADE,
    tex_path            TEXT NOT NULL,
    overleaf_project_id TEXT NOT NULL,
    host                TEXT NOT NULL,
    head                TEXT NOT NULL DEFAULT '',
    baseline            JSONB BLOB NOT NULL DEFAULT (jsonb('{}')),
    root                TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (project_id, tex_path)
);

CREATE TABLE chat_sessions (
    id                     TEXT PRIMARY KEY NOT NULL,
    project_id             TEXT NOT NULL,
    harness                TEXT NOT NULL,
    native_session_id      TEXT,
    native_fork_at         TEXT,
    title                  TEXT,
    title_source           TEXT,
    model                  TEXT,
    service_tier           TEXT,
    permission_mode        TEXT,
    plan_mode              BOOLEAN NOT NULL DEFAULT 0,
    plan_reset_pending     BOOLEAN NOT NULL DEFAULT 0,
    reasoning_level        TEXT,
    profile_id             TEXT,
    suggested_project_name TEXT,
    archived               BOOLEAN NOT NULL DEFAULT 0,
    context_usage_json     JSONB BLOB,
    bootstrap_context      TEXT,
    lit_sources_json       JSONB BLOB,
    active_leaf_id         TEXT,
    side_parent_session_id TEXT,
    side_parent_leaf_id    TEXT,
    goal                   TEXT,
    delegate_parent_id     TEXT REFERENCES chat_sessions(id) ON DELETE SET NULL,
    may_delegate           BOOLEAN,
    delegated_at           BIGINT,
    project_move           JSONB BLOB,
    acp_launch             JSONB BLOB,
    acp_configuration      JSONB BLOB,
    watch_model            JSONB BLOB,
    limit_timer_stopped_at BIGINT,
    created_at             BIGINT NOT NULL,
    updated_at             BIGINT NOT NULL
);
CREATE INDEX idx_chat_sessions_project ON chat_sessions(project_id);
CREATE INDEX idx_chat_sessions_delegate_parent ON chat_sessions(delegate_parent_id);

CREATE TABLE chat_messages (
    id                       TEXT PRIMARY KEY NOT NULL,
    session_id               TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    role                     TEXT NOT NULL,
    parts_json               JSONB BLOB NOT NULL,
    parent_id                TEXT,
    base_native_session_id   TEXT,
    result_native_session_id TEXT,
    native_harness           TEXT,
    result_native_message_id TEXT,
    created_at               BIGINT NOT NULL,
    completed_at             BIGINT
);
CREATE INDEX idx_chat_messages_session ON chat_messages(session_id, created_at);
CREATE INDEX idx_chat_messages_native_ids
    ON chat_messages(base_native_session_id, result_native_session_id, session_id);
CREATE INDEX idx_chat_messages_prompts
    ON chat_messages(session_id) WHERE instr(parts_json, 'prompt') > 0;
CREATE INDEX idx_chat_messages_streaming
    ON chat_messages(completed_at) WHERE role = 'assistant' AND completed_at IS NULL;

CREATE TABLE chat_turns (
    id                    TEXT PRIMARY KEY NOT NULL,
    session_id            TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    user_message_id       TEXT,
    assistant_message_id  TEXT NOT NULL,
    client_turn_id        TEXT NOT NULL,
    request_hash          TEXT NOT NULL,
    prepared_input        TEXT NOT NULL,
    flag_input            TEXT,
    settings_json         JSONB BLOB NOT NULL,
    state                 TEXT NOT NULL,
    delivery_state        TEXT NOT NULL,
    attempt_count         BIGINT NOT NULL DEFAULT 0,
    next_retry_at         BIGINT,
    error_kind            TEXT,
    error_message         TEXT,
    recovery_action       TEXT,
    recovered_by_turn_id  TEXT,
    restart_retried       BOOLEAN NOT NULL DEFAULT 0,
    checkpoint_keep_id    TEXT,
    checkpoint_offset     BIGINT,
    checkpoint_state      JSONB BLOB,
    created_at            BIGINT NOT NULL,
    updated_at            BIGINT NOT NULL,
    UNIQUE(session_id, client_turn_id)
);
CREATE INDEX idx_chat_turns_session ON chat_turns(session_id, created_at);
CREATE INDEX idx_chat_turns_completed ON chat_turns(session_id, updated_at) WHERE state = 'completed';
CREATE TRIGGER chat_turn_checkpoint_end AFTER UPDATE OF state ON chat_turns
WHEN NEW.state NOT IN ('preparing', 'retrying', 'running')
BEGIN
    UPDATE chat_turns SET checkpoint_keep_id = NULL, checkpoint_offset = NULL,
        checkpoint_state = NULL
    WHERE id = NEW.id;
END;

CREATE TABLE chat_steer_receipts (
    session_id     TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    client_turn_id TEXT NOT NULL,
    request_hash   TEXT NOT NULL,
    delivered      BOOLEAN NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, client_turn_id)
);

CREATE TABLE chat_queued_messages (
    id             TEXT PRIMARY KEY NOT NULL,
    session_id     TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    client_turn_id TEXT NOT NULL,
    request_hash   TEXT NOT NULL,
    payload_json   JSONB BLOB NOT NULL,
    created_at     BIGINT NOT NULL,
    UNIQUE(session_id, client_turn_id)
);
CREATE INDEX idx_chat_queued_messages_session ON chat_queued_messages(session_id, created_at);

CREATE TABLE chat_subscriptions (
    subscriber_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    target_session_id     TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    paused                BOOLEAN NOT NULL DEFAULT 0,
    told_turn_id          TEXT,
    told_prompt_id        TEXT,
    created_at            BIGINT NOT NULL,
    PRIMARY KEY (subscriber_session_id, target_session_id)
);
CREATE INDEX idx_chat_subscriptions_target ON chat_subscriptions(target_session_id);

CREATE TABLE chat_reports (
    chat_session_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    enabled         BOOLEAN,
    confirmed_at    BIGINT,
    error           TEXT,
    error_at        BIGINT,
    due_at          BIGINT,
    turn_due_at     BIGINT,
    read_version    BIGINT
);

CREATE TABLE chat_report_versions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    written_at      BIGINT NOT NULL,
    body            TEXT NOT NULL
);
CREATE INDEX idx_chat_report_versions_chat ON chat_report_versions(chat_session_id, id);

CREATE TABLE chat_report_notes (
    id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    note            TEXT NOT NULL
);
CREATE INDEX idx_chat_report_notes_chat ON chat_report_notes(chat_session_id, id);

CREATE TABLE runs (
    id                  TEXT PRIMARY KEY NOT NULL,
    experiment_id       TEXT NOT NULL,
    project_id          TEXT NOT NULL,
    chat_session_id     TEXT,
    status              TEXT NOT NULL,
    backend_json        JSONB BLOB NOT NULL,
    command             TEXT NOT NULL DEFAULT '',
    commit_sha          TEXT,
    result_markdown     TEXT,
    cancel_requested    BOOLEAN NOT NULL DEFAULT 0,
    cancel_reason       TEXT,
    cancel_unconfirmed  JSONB BLOB,
    cancel_accepted_at  BIGINT,
    contact             JSONB BLOB,
    spec_digest         TEXT,
    submission_attempt  BIGINT NOT NULL DEFAULT 1,
    submission_fence    JSONB BLOB,
    launch_spec         JSONB BLOB,
    notify_cursor       JSONB BLOB,
    waiting_reason      TEXT,
    price_json          JSONB BLOB,
    billed_json         JSONB BLOB,
    monitor_config_json JSONB BLOB,
    monitor_state       JSONB BLOB,
    stop_context_json   JSONB BLOB,
    telemetry_report    JSONB BLOB,
    created_at          BIGINT NOT NULL,
    updated_at          BIGINT NOT NULL,
    started_at          BIGINT,
    ended_at            BIGINT,
    exit_code           BIGINT
);
CREATE INDEX idx_runs_unsettled ON runs(chat_session_id, id)
    WHERE status NOT IN ('done', 'failed', 'cancelled', 'lost')
       OR cancel_unconfirmed IS NOT NULL
       OR json_extract(contact, '$.type') = 'stopping';
CREATE INDEX idx_runs_experiment ON runs(experiment_id, created_at);
CREATE INDEX idx_runs_chat ON runs(chat_session_id, created_at);
CREATE INDEX idx_runs_project ON runs(project_id, created_at);

CREATE TABLE chat_runs (
    chat_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    run_id          TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    subscribed_at   BIGINT,
    dismissed       BOOLEAN NOT NULL DEFAULT 0,
    woken_at        BIGINT,
    PRIMARY KEY (chat_session_id, run_id)
);
CREATE INDEX idx_chat_runs_run ON chat_runs(run_id);

CREATE TABLE run_notices (
    id                INTEGER PRIMARY KEY NOT NULL,
    run_id            TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    chat_session_id   TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    kind              TEXT NOT NULL,
    flag_id           TEXT NOT NULL DEFAULT '',
    dedupe            TEXT NOT NULL,
    body              TEXT NOT NULL,
    created_at        BIGINT NOT NULL,
    client_turn_id    TEXT,
    delivered_at      BIGINT,
    delivery_failures BIGINT NOT NULL DEFAULT 0,
    first_failure_at  BIGINT,
    next_delivery_at  BIGINT,
    delivery_error    TEXT,
    retired_at        BIGINT,
    UNIQUE(run_id, chat_session_id, flag_id, dedupe),
    CHECK ((kind = 'watch_flag') = (flag_id <> ''))
);
CREATE INDEX idx_run_notices_pending
    ON run_notices(chat_session_id, client_turn_id, id)
    WHERE delivered_at IS NULL AND retired_at IS NULL;
CREATE INDEX idx_run_notices_terminal ON run_notices(chat_session_id, delivered_at)
    WHERE kind = 'terminal' AND delivered_at IS NOT NULL;

CREATE TABLE run_collections (
    run_id          TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL CHECK (kind IN ('log', 'signal')),
    done            BOOLEAN NOT NULL DEFAULT 0,
    collected       BOOLEAN NOT NULL DEFAULT 0,
    refold          BOOLEAN NOT NULL DEFAULT 0,
    attempts        BIGINT NOT NULL DEFAULT 0,
    next_attempt_at BIGINT NOT NULL DEFAULT 0,
    last_error      TEXT,
    PRIMARY KEY (run_id, kind)
);

CREATE TABLE run_monitor_events (
    run_id     TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    seq        BIGINT NOT NULL,
    kind       TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    body_json  JSONB BLOB NOT NULL,
    PRIMARY KEY (run_id, seq)
);
CREATE INDEX idx_run_monitor_flags ON run_monitor_events(run_id) WHERE kind = 'flag';

CREATE TABLE watch_counts (
    run_id  TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    pattern TEXT NOT NULL,
    lines   BIGINT NOT NULL,
    offset  BIGINT NOT NULL,
    ident   TEXT NOT NULL,
    PRIMARY KEY (run_id, pattern)
);

CREATE TABLE watch_looks (
    id               INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_session_id  TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    kind             TEXT NOT NULL,
    state            TEXT NOT NULL,
    reason           TEXT NOT NULL,
    created_at       BIGINT NOT NULL,
    done_at          BIGINT,
    summary_template TEXT,
    summary_text     TEXT,
    usage_json       JSONB BLOB,
    error            TEXT
);
CREATE INDEX idx_watch_looks_chat ON watch_looks(chat_session_id, created_at);

CREATE TABLE watch_look_runs (
    look_id     BIGINT NOT NULL REFERENCES watch_looks(id) ON DELETE CASCADE,
    run_id      TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    key         TEXT NOT NULL,
    role        TEXT NOT NULL,
    result      TEXT,
    template    TEXT,
    text        TEXT,
    whole       DOUBLE,
    basis_json  JSONB BLOB,
    cursor_json JSONB BLOB,
    PRIMARY KEY (look_id, run_id)
);
CREATE INDEX idx_watch_look_runs_run ON watch_look_runs(run_id, look_id);
CREATE TRIGGER delete_empty_watch_look AFTER DELETE ON watch_look_runs BEGIN
    UPDATE watch_looks SET summary_template = NULL, summary_text = NULL WHERE id = OLD.look_id;
    DELETE FROM watch_looks WHERE id = OLD.look_id
      AND NOT EXISTS (SELECT 1 FROM watch_look_runs WHERE look_id = OLD.look_id);
END;

CREATE TABLE watch_auth_refusals (
    harness  TEXT NOT NULL,
    profile  TEXT NOT NULL,
    revision TEXT NOT NULL,
    PRIMARY KEY (harness, profile)
);

CREATE TABLE remote_cleanups (
    run_id          TEXT PRIMARY KEY NOT NULL,
    backend_json    JSONB BLOB NOT NULL,
    deleted         BOOLEAN NOT NULL,
    attempts        BIGINT NOT NULL DEFAULT 0,
    next_attempt_at BIGINT NOT NULL,
    last_error      TEXT
);

CREATE TABLE hosts (
    alias         TEXT PRIMARY KEY NOT NULL,
    auth          JSONB BLOB,
    reachable     BOOLEAN,
    tools_found   BOOLEAN,
    missing_tools JSONB BLOB,
    test_error    TEXT,
    tested_at     BIGINT
);

CREATE TABLE host_roots (
    alias        TEXT NOT NULL REFERENCES hosts(alias) ON DELETE CASCADE,
    root         TEXT NOT NULL,
    state        JSONB BLOB,
    sweep_due_at BIGINT,
    PRIMARY KEY (alias, root)
);

CREATE TABLE native_invocation_identities (
    harness       TEXT NOT NULL,
    call_id       TEXT NOT NULL,
    identity_json JSONB BLOB NOT NULL,
    session_id    TEXT REFERENCES chat_sessions(id) ON DELETE CASCADE,
    created_at    BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (harness, call_id)
);
CREATE INDEX idx_native_invocation_identities_session
    ON native_invocation_identities(session_id);

CREATE TABLE telemetry_pending_events (
    event_id     TEXT PRIMARY KEY NOT NULL,
    payload_json JSONB BLOB NOT NULL
);

CREATE TABLE native_usage_totals (
    harness      TEXT NOT NULL,
    native_scope TEXT NOT NULL,
    totals_json  JSONB BLOB NOT NULL,
    PRIMARY KEY (harness, native_scope)
);

CREATE TABLE native_usage_baselines (
    execution_id TEXT NOT NULL,
    prefix       TEXT NOT NULL,
    totals_json  JSONB BLOB,
    PRIMARY KEY (execution_id, prefix)
);

CREATE TABLE chat_usage_executions (
    execution_id TEXT PRIMARY KEY NOT NULL,
    turn_id      TEXT NOT NULL,
    harness      TEXT NOT NULL,
    report_id    TEXT NOT NULL,
    suppressed   BOOLEAN NOT NULL,
    outcome      TEXT
);
CREATE INDEX idx_chat_usage_executions_turn ON chat_usage_executions(turn_id);

CREATE TABLE chat_usage_samples (
    execution_id  TEXT NOT NULL,
    sample_id     TEXT NOT NULL,
    harness       TEXT NOT NULL,
    model         TEXT,
    provider      TEXT,
    usage_json    JSONB BLOB NOT NULL,
    complete      BOOLEAN NOT NULL DEFAULT 0,
    cost_micros   BIGINT,
    cost_currency TEXT,
    recorded_at   BIGINT,
    PRIMARY KEY (execution_id, sample_id)
);
CREATE INDEX idx_chat_usage_samples_recorded ON chat_usage_samples(recorded_at);

CREATE TABLE usage_limits (
    harness  TEXT NOT NULL,
    profile  TEXT NOT NULL DEFAULT '',
    reset_at BIGINT NOT NULL,
    since    BIGINT NOT NULL,
    PRIMARY KEY (harness, profile)
);

CREATE TABLE dismissed_announcements (
    id TEXT PRIMARY KEY NOT NULL
);

CREATE TABLE ui_state (
    id                        INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    onboarding_completed      BOOLEAN NOT NULL DEFAULT 0,
    tour_completed            BOOLEAN NOT NULL DEFAULT 0,
    preferred_agent           JSONB BLOB,
    workspace_state_json      JSONB BLOB,
    nested_delegation         BOOLEAN NOT NULL DEFAULT 0,
    run_banner                TEXT NOT NULL DEFAULT 'strip',
    run_watching              BOOLEAN NOT NULL DEFAULT 1,
    opencode_free_models      BOOLEAN NOT NULL DEFAULT 1,
    opencode_review_model     TEXT,
    favorite_models           JSONB BLOB,
    hidden_models             JSONB BLOB,
    hidden_agents             JSONB BLOB,
    model_section_order       JSONB BLOB,
    collapsed_model_sections  JSONB BLOB,
    model_sightings           JSONB BLOB,
    seen_nudges               JSONB BLOB,
    status_for_new_chats      BOOLEAN NOT NULL DEFAULT 1,
    machine_icon              JSONB BLOB,
    machine_names             JSONB BLOB,
    created_at                BIGINT
);

CREATE TABLE swarms (
    id                          TEXT PRIMARY KEY NOT NULL,
    project_id                  TEXT NOT NULL,
    session_id                  TEXT NOT NULL UNIQUE REFERENCES chat_sessions(id) ON DELETE CASCADE,
    title                       TEXT NOT NULL,
    goal                        TEXT NOT NULL,
    status                      TEXT NOT NULL DEFAULT 'running',
    config_json                 JSONB BLOB NOT NULL,
    user_last_read_post_id      BIGINT NOT NULL DEFAULT 0,
    started_at                  BIGINT NOT NULL,
    ends_at                     BIGINT,
    ended_at                    BIGINT,
    stop_reason                 TEXT,
    companion_session_id        TEXT,
    companion_last_read_post_id BIGINT NOT NULL DEFAULT 0,
    checkin_interval_ms         BIGINT,
    checkin_paused              BOOLEAN NOT NULL DEFAULT 0,
    next_checkin_at             BIGINT,
    last_checkin_at             BIGINT,
    created_at                  BIGINT NOT NULL,
    updated_at                  BIGINT NOT NULL
);
CREATE INDEX idx_swarms_project ON swarms(project_id, updated_at DESC);

CREATE TABLE swarm_members (
    id                 TEXT PRIMARY KEY NOT NULL,
    swarm_id           TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
    session_id         TEXT NOT NULL UNIQUE,
    name               TEXT NOT NULL,
    shape              TEXT NOT NULL,
    tone               TEXT NOT NULL,
    harness            TEXT NOT NULL,
    profile_id         TEXT,
    model              TEXT NOT NULL,
    reasoning_level    TEXT,
    status_line        TEXT NOT NULL DEFAULT '',
    last_read_post_id  BIGINT NOT NULL DEFAULT 0,
    last_woken_post_id BIGINT NOT NULL DEFAULT 0,
    review_count       BIGINT NOT NULL DEFAULT 0,
    last_reviewed_at   BIGINT,
    created_at         BIGINT NOT NULL,
    UNIQUE(swarm_id, name)
);

CREATE TABLE swarm_posts (
    id               INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    swarm_id         TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
    author_kind      TEXT NOT NULL,
    author_member_id TEXT,
    reply_to_post_id BIGINT,
    body             TEXT NOT NULL,
    meta_json        JSONB BLOB,
    created_at       BIGINT NOT NULL
);
CREATE INDEX idx_swarm_posts_swarm ON swarm_posts(swarm_id, id ASC);

CREATE TABLE swarm_mentions (
    post_id BIGINT NOT NULL REFERENCES swarm_posts(id) ON DELETE CASCADE,
    target  TEXT NOT NULL,
    PRIMARY KEY (post_id, target)
);

CREATE TABLE swarm_run_posts (
    swarm_id TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
    run_id   TEXT NOT NULL,
    phase    TEXT NOT NULL,
    post_id  BIGINT NOT NULL,
    PRIMARY KEY (swarm_id, run_id, phase)
);

CREATE TABLE swarm_questions (
    id                  TEXT PRIMARY KEY NOT NULL,
    swarm_id            TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
    asker_kind          TEXT NOT NULL,
    asker_member_id     TEXT,
    audience            TEXT NOT NULL,
    status              TEXT NOT NULL DEFAULT 'open',
    title               TEXT NOT NULL,
    body                TEXT NOT NULL,
    options_json        JSONB BLOB,
    multi_select        BOOLEAN NOT NULL DEFAULT 0,
    fallback_action     TEXT,
    director_note       TEXT,
    board_post_id       BIGINT,
    merged_into_id      TEXT,
    answer_options_json JSONB BLOB,
    answer_text         TEXT,
    answered_by         TEXT,
    answered_at         BIGINT,
    answer_delivered_at BIGINT,
    created_at          BIGINT NOT NULL,
    updated_at          BIGINT NOT NULL
);
CREATE INDEX idx_swarm_questions_swarm
    ON swarm_questions(swarm_id, status, audience, created_at ASC);

CREATE TABLE swarm_question_subscribers (
    question_id  TEXT NOT NULL REFERENCES swarm_questions(id) ON DELETE CASCADE,
    swarm_id     TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
    member_id    TEXT NOT NULL,
    delivered_at BIGINT,
    created_at   BIGINT NOT NULL,
    PRIMARY KEY (question_id, member_id)
);
CREATE INDEX idx_swarm_question_subscribers_pending
    ON swarm_question_subscribers(swarm_id, delivered_at);

INSERT INTO ui_state (id, created_at) VALUES (1, CAST(unixepoch('subsec') * 1000 AS INTEGER));
