const TOKEN_PREFIXES: &[(&str, usize, &str)] = &[
    ("sk-ant-", 20, "Anthropic API key"),
    ("sk-", 32, "API key"),
    ("ghp_", 30, "GitHub token"),
    ("gho_", 30, "GitHub token"),
    ("ghs_", 30, "GitHub token"),
    ("github_pat_", 30, "GitHub token"),
    ("hf_", 30, "Hugging Face token"),
    ("AKIA", 16, "AWS access key"),
    ("xoxb-", 20, "Slack token"),
    ("xoxp-", 20, "Slack token"),
];

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

pub fn find_secret(text: &str) -> Option<&'static str> {
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY-----") {
        return Some("private key");
    }
    let bytes = text.as_bytes();
    TOKEN_PREFIXES.iter().find_map(|(prefix, min, label)| {
        text.match_indices(prefix).find_map(|(at, _)| {
            if at > 0 && is_token_byte(bytes[at - 1]) {
                return None;
            }
            let length = bytes[at + prefix.len()..]
                .iter()
                .take_while(|byte| is_token_byte(**byte))
                .count();
            (length >= *min).then_some(*label)
        })
    })
}
