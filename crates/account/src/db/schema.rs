// @generated automatically by Diesel CLI.

diesel::table! {
    dismissed_announcements (id) {
        id -> Text,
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
        keep_researching -> Bool,
    }
}

diesel::allow_tables_to_appear_in_same_query!(
    dismissed_announcements,
    telemetry_pending_events,
    ui_state,
);
