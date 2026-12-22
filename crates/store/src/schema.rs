// @generated automatically by Diesel CLI.

diesel::table! {
    chat_messages (id) {
        id -> Text,
        session_id -> Text,
        role -> Text,
        parts_json -> Jsonb,
        parent_id -> Nullable<Text>,
        base_native_session_id -> Nullable<Text>,
        result_native_session_id -> Nullable<Text>,
        native_harness -> Nullable<Text>,
        result_native_message_id -> Nullable<Text>,
        created_at -> BigInt,
        completed_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    chat_queued_messages (id) {
        id -> Text,
        session_id -> Text,
        client_turn_id -> Text,
        request_hash -> Text,
        payload_json -> Jsonb,
        created_at -> BigInt,
    }
}

diesel::table! {
    chat_report_notes (id) {
        id -> BigInt,
        chat_session_id -> Text,
        note -> Text,
    }
}

diesel::table! {
    chat_report_versions (id) {
        id -> BigInt,
        chat_session_id -> Text,
        written_at -> BigInt,
        body -> Text,
    }
}

diesel::table! {
    chat_reports (chat_session_id) {
        chat_session_id -> Text,
        enabled -> Nullable<Bool>,
        confirmed_at -> Nullable<BigInt>,
        error -> Nullable<Text>,
        error_at -> Nullable<BigInt>,
        due_at -> Nullable<BigInt>,
        turn_due_at -> Nullable<BigInt>,
        read_version -> Nullable<BigInt>,
    }
}

diesel::table! {
    chat_runs (chat_session_id, run_id) {
        chat_session_id -> Text,
        run_id -> Text,
        subscribed_at -> Nullable<BigInt>,
        dismissed -> Bool,
        woken_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    chat_sessions (id) {
        id -> Text,
        project_id -> Text,
        harness -> Text,
        native_session_id -> Nullable<Text>,
        native_fork_at -> Nullable<Text>,
        title -> Nullable<Text>,
        title_source -> Nullable<Text>,
        model -> Nullable<Text>,
        service_tier -> Nullable<Text>,
        permission_mode -> Nullable<Text>,
        plan_mode -> Bool,
        plan_reset_pending -> Bool,
        reasoning_level -> Nullable<Text>,
        profile_id -> Nullable<Text>,
        suggested_project_name -> Nullable<Text>,
        archived -> Bool,
        context_usage_json -> Nullable<Jsonb>,
        bootstrap_context -> Nullable<Text>,
        lit_sources_json -> Nullable<Jsonb>,
        active_leaf_id -> Nullable<Text>,
        side_parent_session_id -> Nullable<Text>,
        side_parent_leaf_id -> Nullable<Text>,
        goal -> Nullable<Text>,
        delegate_parent_id -> Nullable<Text>,
        may_delegate -> Nullable<Bool>,
        delegated_at -> Nullable<BigInt>,
        project_move -> Nullable<Jsonb>,
        acp_launch -> Nullable<Jsonb>,
        acp_configuration -> Nullable<Jsonb>,
        watch_model -> Nullable<Jsonb>,
        limit_timer_stopped_at -> Nullable<BigInt>,
        created_at -> BigInt,
        updated_at -> BigInt,
        experiment_executor -> Bool,
    }
}

diesel::table! {
    chat_steer_receipts (session_id, client_turn_id) {
        session_id -> Text,
        client_turn_id -> Text,
        request_hash -> Text,
        delivered -> Bool,
    }
}

diesel::table! {
    chat_subscriptions (subscriber_session_id, target_session_id) {
        subscriber_session_id -> Text,
        target_session_id -> Text,
        paused -> Bool,
        told_turn_id -> Nullable<Text>,
        told_prompt_id -> Nullable<Text>,
        created_at -> BigInt,
    }
}

diesel::table! {
    chat_turns (id) {
        id -> Text,
        session_id -> Text,
        user_message_id -> Nullable<Text>,
        assistant_message_id -> Text,
        client_turn_id -> Text,
        request_hash -> Text,
        prepared_input -> Text,
        flag_input -> Nullable<Text>,
        settings_json -> Jsonb,
        state -> Text,
        delivery_state -> Text,
        attempt_count -> BigInt,
        next_retry_at -> Nullable<BigInt>,
        error_kind -> Nullable<Text>,
        error_message -> Nullable<Text>,
        recovery_action -> Nullable<Text>,
        recovered_by_turn_id -> Nullable<Text>,
        restart_retried -> Bool,
        checkpoint_keep_id -> Nullable<Text>,
        checkpoint_offset -> Nullable<BigInt>,
        checkpoint_state -> Nullable<Jsonb>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    chat_usage_executions (execution_id) {
        execution_id -> Text,
        turn_id -> Text,
        harness -> Text,
        report_id -> Text,
        suppressed -> Bool,
        outcome -> Nullable<Text>,
    }
}

diesel::table! {
    chat_usage_samples (execution_id, sample_id) {
        execution_id -> Text,
        sample_id -> Text,
        harness -> Text,
        model -> Nullable<Text>,
        provider -> Nullable<Text>,
        usage_json -> Jsonb,
        complete -> Bool,
        cost_micros -> Nullable<BigInt>,
        cost_currency -> Nullable<Text>,
        recorded_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    dismissed_announcements (id) {
        id -> Text,
    }
}

diesel::table! {
    env_var_descriptions (key) {
        key -> Text,
        description -> Text,
    }
}

diesel::table! {
    host_roots (alias, root) {
        alias -> Text,
        root -> Text,
        state -> Nullable<Jsonb>,
        sweep_due_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    hosts (alias) {
        alias -> Text,
        auth -> Nullable<Jsonb>,
        reachable -> Nullable<Bool>,
        tools_found -> Nullable<Bool>,
        missing_tools -> Nullable<Jsonb>,
        test_error -> Nullable<Text>,
        tested_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    local_experiments (id) {
        id -> Text,
        project_id -> Text,
        parent_experiment_id -> Nullable<Text>,
        slug -> Text,
        branch_name -> Text,
        title -> Nullable<Text>,
        description -> Nullable<Text>,
        run_command -> Text,
        chat_session_id -> Nullable<Text>,
        archived -> Bool,
        run_monitor_json -> Nullable<Jsonb>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    local_projects (id) {
        id -> Text,
        name -> Text,
        slug -> Text,
        github_owner -> Text,
        github_repo -> Text,
        github_sync_enabled -> Bool,
        baseline_branch -> Text,
        repo_path -> Text,
        run_command -> Nullable<Text>,
        paper_id -> Nullable<Text>,
        workspace_state_json -> Nullable<Jsonb>,
        icon_json -> Nullable<Jsonb>,
        settings_json -> Nullable<Jsonb>,
        proposal_id -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    native_invocation_identities (harness, call_id) {
        harness -> Text,
        call_id -> Text,
        identity_json -> Jsonb,
        session_id -> Nullable<Text>,
        created_at -> BigInt,
    }
}

diesel::table! {
    native_usage_baselines (execution_id, prefix) {
        execution_id -> Text,
        prefix -> Text,
        totals_json -> Nullable<Jsonb>,
    }
}

diesel::table! {
    native_usage_totals (harness, native_scope) {
        harness -> Text,
        native_scope -> Text,
        totals_json -> Jsonb,
    }
}

diesel::table! {
    overleaf_links (project_id, tex_path) {
        project_id -> Text,
        tex_path -> Text,
        overleaf_project_id -> Text,
        host -> Text,
        head -> Text,
        baseline -> Jsonb,
        root -> Text,
    }
}

diesel::table! {
    project_env_vars (project_id, key) {
        project_id -> Text,
        key -> Text,
        value -> Text,
        description -> Nullable<Text>,
        created_at -> BigInt,
    }
}

diesel::table! {
    project_moves (project_id) {
        project_id -> Text,
        state -> Jsonb,
    }
}

diesel::table! {
    remote_cleanups (run_id) {
        run_id -> Text,
        backend_json -> Jsonb,
        deleted -> Bool,
        attempts -> BigInt,
        next_attempt_at -> BigInt,
        last_error -> Nullable<Text>,
    }
}

diesel::table! {
    research_branches (session_id) {
        session_id -> Text,
        parent_id -> Text,
        message_id -> Text,
        experiment_id -> Text,
        base_commit -> Text,
        full_history -> Bool,
    }
}

diesel::table! {
    run_collections (run_id, kind) {
        run_id -> Text,
        kind -> Text,
        done -> Bool,
        collected -> Bool,
        refold -> Bool,
        attempts -> BigInt,
        next_attempt_at -> BigInt,
        last_error -> Nullable<Text>,
    }
}

diesel::table! {
    run_monitor_events (run_id, seq) {
        run_id -> Text,
        seq -> BigInt,
        kind -> Text,
        created_at -> BigInt,
        body_json -> Jsonb,
    }
}

diesel::table! {
    run_notices (id) {
        id -> BigInt,
        run_id -> Text,
        chat_session_id -> Text,
        kind -> Text,
        flag_id -> Text,
        dedupe -> Text,
        body -> Text,
        created_at -> BigInt,
        client_turn_id -> Nullable<Text>,
        delivered_at -> Nullable<BigInt>,
        delivery_failures -> BigInt,
        first_failure_at -> Nullable<BigInt>,
        next_delivery_at -> Nullable<BigInt>,
        delivery_error -> Nullable<Text>,
        retired_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    runs (id) {
        id -> Text,
        experiment_id -> Text,
        project_id -> Text,
        chat_session_id -> Nullable<Text>,
        status -> Text,
        backend_json -> Jsonb,
        command -> Text,
        commit_sha -> Nullable<Text>,
        result_markdown -> Nullable<Text>,
        cancel_requested -> Bool,
        cancel_reason -> Nullable<Text>,
        cancel_unconfirmed -> Nullable<Jsonb>,
        cancel_accepted_at -> Nullable<BigInt>,
        contact -> Nullable<Jsonb>,
        spec_digest -> Nullable<Text>,
        submission_attempt -> BigInt,
        submission_fence -> Nullable<Jsonb>,
        launch_spec -> Nullable<Jsonb>,
        notify_cursor -> Nullable<Jsonb>,
        waiting_reason -> Nullable<Text>,
        price_json -> Nullable<Jsonb>,
        billed_json -> Nullable<Jsonb>,
        monitor_config_json -> Nullable<Jsonb>,
        monitor_state -> Nullable<Jsonb>,
        stop_context_json -> Nullable<Jsonb>,
        telemetry_report -> Nullable<Jsonb>,
        created_at -> BigInt,
        updated_at -> BigInt,
        started_at -> Nullable<BigInt>,
        ended_at -> Nullable<BigInt>,
        exit_code -> Nullable<BigInt>,
    }
}

diesel::table! {
    swarm_members (id) {
        id -> Text,
        swarm_id -> Text,
        session_id -> Text,
        name -> Text,
        shape -> Text,
        tone -> Text,
        harness -> Text,
        profile_id -> Nullable<Text>,
        model -> Text,
        reasoning_level -> Nullable<Text>,
        status_line -> Text,
        last_read_post_id -> BigInt,
        last_woken_post_id -> BigInt,
        review_count -> BigInt,
        last_reviewed_at -> Nullable<BigInt>,
        created_at -> BigInt,
    }
}

diesel::table! {
    swarm_mentions (post_id, target) {
        post_id -> BigInt,
        target -> Text,
    }
}

diesel::table! {
    swarm_posts (id) {
        id -> BigInt,
        swarm_id -> Text,
        author_kind -> Text,
        author_member_id -> Nullable<Text>,
        reply_to_post_id -> Nullable<BigInt>,
        body -> Text,
        meta_json -> Nullable<Jsonb>,
        created_at -> BigInt,
    }
}

diesel::table! {
    swarm_question_subscribers (question_id, member_id) {
        question_id -> Text,
        swarm_id -> Text,
        member_id -> Text,
        delivered_at -> Nullable<BigInt>,
        created_at -> BigInt,
    }
}

diesel::table! {
    swarm_questions (id) {
        id -> Text,
        swarm_id -> Text,
        asker_kind -> Text,
        asker_member_id -> Nullable<Text>,
        audience -> Text,
        status -> Text,
        title -> Text,
        body -> Text,
        options_json -> Nullable<Jsonb>,
        multi_select -> Bool,
        fallback_action -> Nullable<Text>,
        director_note -> Nullable<Text>,
        board_post_id -> Nullable<BigInt>,
        merged_into_id -> Nullable<Text>,
        answer_options_json -> Nullable<Jsonb>,
        answer_text -> Nullable<Text>,
        answered_by -> Nullable<Text>,
        answered_at -> Nullable<BigInt>,
        answer_delivered_at -> Nullable<BigInt>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    swarm_run_posts (swarm_id, run_id, phase) {
        swarm_id -> Text,
        run_id -> Text,
        phase -> Text,
        post_id -> BigInt,
    }
}

diesel::table! {
    swarms (id) {
        id -> Text,
        project_id -> Text,
        session_id -> Text,
        title -> Text,
        goal -> Text,
        status -> Text,
        config_json -> Jsonb,
        user_last_read_post_id -> BigInt,
        started_at -> BigInt,
        ends_at -> Nullable<BigInt>,
        ended_at -> Nullable<BigInt>,
        stop_reason -> Nullable<Text>,
        companion_session_id -> Nullable<Text>,
        companion_last_read_post_id -> BigInt,
        checkin_interval_ms -> Nullable<BigInt>,
        checkin_paused -> Bool,
        next_checkin_at -> Nullable<BigInt>,
        last_checkin_at -> Nullable<BigInt>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    telemetry_pending_events (event_id) {
        event_id -> Text,
        payload_json -> Jsonb,
    }
}

diesel::table! {
    ui_state (id) {
        id -> BigInt,
        onboarding_completed -> Bool,
        tour_completed -> Bool,
        preferred_agent -> Nullable<Jsonb>,
        workspace_state_json -> Nullable<Jsonb>,
        nested_delegation -> Bool,
        run_banner -> Text,
        run_watching -> Bool,
        opencode_free_models -> Bool,
        opencode_review_model -> Nullable<Text>,
        favorite_models -> Nullable<Jsonb>,
        hidden_models -> Nullable<Jsonb>,
        hidden_agents -> Nullable<Jsonb>,
        model_section_order -> Nullable<Jsonb>,
        collapsed_model_sections -> Nullable<Jsonb>,
        model_sightings -> Nullable<Jsonb>,
        seen_nudges -> Nullable<Jsonb>,
        status_for_new_chats -> Bool,
        machine_icon -> Nullable<Jsonb>,
        machine_names -> Nullable<Jsonb>,
        created_at -> Nullable<BigInt>,
        execution_route -> Nullable<Text>,
        watcher_route -> Nullable<Text>,
    }
}

diesel::table! {
    usage_limits (harness, profile, model) {
        harness -> Text,
        profile -> Text,
        model -> Text,
        reset_at -> BigInt,
        since -> BigInt,
    }
}

diesel::table! {
    watch_auth_refusals (harness, profile) {
        harness -> Text,
        profile -> Text,
        revision -> Text,
    }
}

diesel::table! {
    watch_counts (run_id, pattern) {
        run_id -> Text,
        pattern -> Text,
        lines -> BigInt,
        offset -> BigInt,
        ident -> Text,
    }
}

diesel::table! {
    watch_look_runs (look_id, run_id) {
        look_id -> BigInt,
        run_id -> Text,
        key -> Text,
        role -> Text,
        result -> Nullable<Text>,
        template -> Nullable<Text>,
        text -> Nullable<Text>,
        whole -> Nullable<Double>,
        basis_json -> Nullable<Jsonb>,
        cursor_json -> Nullable<Jsonb>,
    }
}

diesel::table! {
    watch_looks (id) {
        id -> BigInt,
        chat_session_id -> Text,
        kind -> Text,
        state -> Text,
        reason -> Text,
        created_at -> BigInt,
        done_at -> Nullable<BigInt>,
        summary_template -> Nullable<Text>,
        summary_text -> Nullable<Text>,
        usage_json -> Nullable<Jsonb>,
        error -> Nullable<Text>,
    }
}

diesel::joinable!(chat_messages -> chat_sessions (session_id));
diesel::joinable!(chat_queued_messages -> chat_sessions (session_id));
diesel::joinable!(chat_report_notes -> chat_sessions (chat_session_id));
diesel::joinable!(chat_report_versions -> chat_sessions (chat_session_id));
diesel::joinable!(chat_reports -> chat_sessions (chat_session_id));
diesel::joinable!(chat_runs -> chat_sessions (chat_session_id));
diesel::joinable!(chat_runs -> runs (run_id));
diesel::joinable!(chat_steer_receipts -> chat_sessions (session_id));
diesel::joinable!(chat_turns -> chat_sessions (session_id));
diesel::joinable!(host_roots -> hosts (alias));
diesel::joinable!(local_experiments -> local_projects (project_id));
diesel::joinable!(native_invocation_identities -> chat_sessions (session_id));
diesel::joinable!(overleaf_links -> local_projects (project_id));
diesel::joinable!(project_env_vars -> local_projects (project_id));
diesel::joinable!(research_branches -> chat_sessions (session_id));
diesel::joinable!(run_collections -> runs (run_id));
diesel::joinable!(run_monitor_events -> runs (run_id));
diesel::joinable!(run_notices -> chat_sessions (chat_session_id));
diesel::joinable!(run_notices -> runs (run_id));
diesel::joinable!(swarm_members -> swarms (swarm_id));
diesel::joinable!(swarm_mentions -> swarm_posts (post_id));
diesel::joinable!(swarm_posts -> swarms (swarm_id));
diesel::joinable!(swarm_question_subscribers -> swarm_questions (question_id));
diesel::joinable!(swarm_question_subscribers -> swarms (swarm_id));
diesel::joinable!(swarm_questions -> swarms (swarm_id));
diesel::joinable!(swarm_run_posts -> swarms (swarm_id));
diesel::joinable!(swarms -> chat_sessions (session_id));
diesel::joinable!(watch_counts -> runs (run_id));
diesel::joinable!(watch_look_runs -> runs (run_id));
diesel::joinable!(watch_look_runs -> watch_looks (look_id));
diesel::joinable!(watch_looks -> chat_sessions (chat_session_id));

diesel::allow_tables_to_appear_in_same_query!(
    chat_messages,
    chat_queued_messages,
    chat_report_notes,
    chat_report_versions,
    chat_reports,
    chat_runs,
    chat_sessions,
    chat_steer_receipts,
    chat_subscriptions,
    chat_turns,
    chat_usage_executions,
    chat_usage_samples,
    dismissed_announcements,
    env_var_descriptions,
    host_roots,
    hosts,
    local_experiments,
    local_projects,
    native_invocation_identities,
    native_usage_baselines,
    native_usage_totals,
    overleaf_links,
    project_env_vars,
    project_moves,
    remote_cleanups,
    research_branches,
    run_collections,
    run_monitor_events,
    run_notices,
    runs,
    swarm_members,
    swarm_mentions,
    swarm_posts,
    swarm_question_subscribers,
    swarm_questions,
    swarm_run_posts,
    swarms,
    telemetry_pending_events,
    ui_state,
    usage_limits,
    watch_auth_refusals,
    watch_counts,
    watch_look_runs,
    watch_looks,
);
