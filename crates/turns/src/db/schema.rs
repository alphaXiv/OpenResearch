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
    turn_sessions (session_id) {
        session_id -> Text,
        native_session_id -> Nullable<Text>,
        native_fork_at -> Nullable<Text>,
        plan_reset_pending -> Bool,
        context_usage_json -> Nullable<Jsonb>,
        bootstrap_context -> Nullable<Text>,
        active_leaf_id -> Nullable<Text>,
        acp_launch -> Nullable<Jsonb>,
        acp_configuration -> Nullable<Jsonb>,
        updated_at -> BigInt,
    }
}


diesel::allow_tables_to_appear_in_same_query!(
    chat_messages,
    chat_turns,
    chat_usage_executions,
    chat_usage_samples,
    native_invocation_identities,
    native_usage_baselines,
    native_usage_totals,
    turn_sessions,
);
