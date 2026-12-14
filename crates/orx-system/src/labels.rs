pub static LABELS: std::sync::LazyLock<std::collections::HashMap<String, String>> =
    std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../ui/messages/en.json"))
            .expect("English message catalog")
    });
