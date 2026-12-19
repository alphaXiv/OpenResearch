// @generated automatically by Diesel CLI.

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
    chat_sessions (id) {
        id -> Text,
        project_id -> Text,
        harness -> Text,
        title -> Nullable<Text>,
        title_source -> Nullable<Text>,
        model -> Nullable<Text>,
        service_tier -> Nullable<Text>,
        permission_mode -> Nullable<Text>,
        plan_mode -> Bool,
        reasoning_level -> Nullable<Text>,
        profile_id -> Nullable<Text>,
        suggested_project_name -> Nullable<Text>,
        archived -> Bool,
        lit_sources_json -> Nullable<Jsonb>,
        side_parent_session_id -> Nullable<Text>,
        side_parent_leaf_id -> Nullable<Text>,
        goal -> Nullable<Text>,
        delegate_parent_id -> Nullable<Text>,
        may_delegate -> Nullable<Bool>,
        delegated_at -> Nullable<BigInt>,
        project_move -> Nullable<Jsonb>,
        watch_model -> Nullable<Jsonb>,
        limit_timer_stopped_at -> Nullable<BigInt>,
        created_at -> BigInt,
        updated_at -> BigInt,
        paused_at -> Nullable<BigInt>,
        research_from -> Nullable<BigInt>,
        research_reviewed_at -> Nullable<BigInt>,
        research_woke_at -> Nullable<BigInt>,
        research_quiet_wakes -> BigInt,
        research_reviews -> BigInt,
        research_stopped_at -> Nullable<BigInt>,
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
    usage_limits (harness, profile, model) {
        harness -> Text,
        profile -> Text,
        model -> Text,
        reset_at -> BigInt,
        since -> BigInt,
    }
}

diesel::joinable!(chat_queued_messages -> chat_sessions (session_id));
diesel::joinable!(chat_report_notes -> chat_sessions (chat_session_id));
diesel::joinable!(chat_report_versions -> chat_sessions (chat_session_id));
diesel::joinable!(chat_reports -> chat_sessions (chat_session_id));
diesel::joinable!(chat_steer_receipts -> chat_sessions (session_id));
diesel::joinable!(swarm_members -> swarms (swarm_id));
diesel::joinable!(swarm_mentions -> swarm_posts (post_id));
diesel::joinable!(swarm_posts -> swarms (swarm_id));
diesel::joinable!(swarm_question_subscribers -> swarm_questions (question_id));
diesel::joinable!(swarm_question_subscribers -> swarms (swarm_id));
diesel::joinable!(swarm_questions -> swarms (swarm_id));
diesel::joinable!(swarm_run_posts -> swarms (swarm_id));
diesel::joinable!(swarms -> chat_sessions (session_id));

diesel::allow_tables_to_appear_in_same_query!(
    chat_queued_messages,
    chat_report_notes,
    chat_report_versions,
    chat_reports,
    chat_sessions,
    chat_steer_receipts,
    chat_subscriptions,
    swarm_members,
    swarm_mentions,
    swarm_posts,
    swarm_question_subscribers,
    swarm_questions,
    swarm_run_posts,
    swarms,
    usage_limits,
);
