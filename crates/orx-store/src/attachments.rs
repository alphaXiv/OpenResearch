pub const ATTACHMENTS_DIR: &str = "chat-attachments";

pub const ATTACHMENT_ID_LEN: usize = 12;

pub fn stays_in_attachments_dir(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    parts.len() <= 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
}

pub fn is_attachment_name(name: &str) -> bool {
    if !stays_in_attachments_dir(name) {
        return false;
    }
    match name.split_once('/') {
        None => name.starts_with("att-"),
        Some((id, _)) => id.len() == ATTACHMENT_ID_LEN && id.bytes().all(|b| b.is_ascii_hexdigit()),
    }
}

pub fn attachment_path(dir: &std::path::Path, file_name: &str) -> std::path::PathBuf {
    file_name
        .split('/')
        .fold(dir.to_path_buf(), |path, part| path.join(part))
}
