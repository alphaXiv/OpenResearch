// @generated automatically by Diesel CLI.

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

diesel::joinable!(host_roots -> hosts (alias));

diesel::allow_tables_to_appear_in_same_query!(host_roots, hosts,);
