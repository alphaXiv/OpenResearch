use base64::Engine as _;
use serde::{Deserialize, Serialize};

use super::wire::WirePart;
use crate::error::{anyhow, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageAttachment {
    pub media_type: String,
    pub data_base64: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextAnnotation {
    pub text: String,
}

pub struct SavedAttachment {
    pub file_name: String,
    pub path: std::path::PathBuf,
    pub display_name: String,
}

pub const ATTACHMENTS_DIR: &str = "chat-attachments";

pub fn attachments_dir() -> Result<std::path::PathBuf> {
    let dir = crate::store::data_dir().join(ATTACHMENTS_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

fn attachment_ext(media_type: &str, original: Option<&str>) -> String {
    let canonical = match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "application/pdf" => "pdf",
        _ => {
            return original
                .map(basename)
                .and_then(|base| base.rsplit_once('.'))
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .filter(|ext| {
                    ext.len() <= 16
                        && !ext.is_empty()
                        && ext.chars().all(|c| c.is_ascii_alphanumeric())
                })
                .unwrap_or_default()
        }
    };
    canonical.into()
}

pub(super) fn without_attachment_tokens(text: &str) -> std::borrow::Cow<'_, str> {
    static TOKEN: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\[(?:Image|PDF|File) #\d+\] ?").unwrap());
    TOKEN.replace_all(text, "")
}

fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

pub(super) fn is_picture_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "gif" | "webp")
}

/// Sanitize an original file name into the `<name>[.<ext>]` form embedded in the
/// server-minted attachment file name — ASCII alnum / `-` / `_` only (the set
/// the attachment route allows), no dots in the stem so the result can never
/// contain a `..` traversal sequence.
fn safe_attachment_name(original: Option<&str>, ext: &str) -> String {
    let base = original
        .map(basename)
        .and_then(|b| b.rsplit_once('.').map(|(stem, _)| stem).or(Some(b)))
        .unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut safe = cleaned
        .trim_matches('-')
        .chars()
        .take(60)
        .collect::<String>();
    if safe.is_empty() {
        safe = if is_picture_ext(ext) {
            "image".into()
        } else {
            "document".into()
        };
    }
    if ext.is_empty() {
        safe
    } else {
        format!("{safe}.{ext}")
    }
}

const ATTACHMENT_ID_LEN: usize = 12;

pub(crate) fn stays_in_attachments_dir(name: &str) -> bool {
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

pub(crate) fn is_attachment_name(name: &str) -> bool {
    if !stays_in_attachments_dir(name) {
        return false;
    }
    match name.split_once('/') {
        None => name.starts_with("att-"),
        Some((id, _)) => id.len() == ATTACHMENT_ID_LEN && id.bytes().all(|b| b.is_ascii_hexdigit()),
    }
}

pub(crate) fn attachment_path(dir: &std::path::Path, file_name: &str) -> std::path::PathBuf {
    file_name
        .split('/')
        .fold(dir.to_path_buf(), |path, part| path.join(part))
}

pub(super) fn save_images(images: &[ImageAttachment]) -> Result<Vec<SavedAttachment>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let dir = attachments_dir()?;
    let mut saved = Vec::new();
    for img in images {
        let ext = attachment_ext(&img.media_type, img.name.as_deref());
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(img.data_base64.as_bytes())
            .map_err(|e| anyhow!("bad attachment data: {e}"))?;
        let safe = safe_attachment_name(img.name.as_deref(), &ext);
        let id = uuid::Uuid::new_v4().simple().to_string()[..ATTACHMENT_ID_LEN].to_string();
        let folder = dir.join(&id);
        std::fs::create_dir(&folder)
            .map_err(|e| anyhow!("Could not create {}: {}", folder.display(), e))?;
        let path = folder.join(&safe);
        if let Err(e) = std::fs::write(&path, bytes) {
            let _ = std::fs::remove_dir(&folder);
            return Err(anyhow!("Could not write {}: {}", path.display(), e));
        }
        let file_name = format!("{id}/{safe}");
        let display_name = img
            .name
            .as_deref()
            .map(basename)
            .map(|n| n.chars().filter(|c| !c.is_control()).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| safe.clone());
        saved.push(SavedAttachment {
            file_name,
            path,
            display_name,
        });
    }
    Ok(saved)
}

pub(super) fn rebase_prepared_attachment_paths(input: &str) -> String {
    let Ok(current_dir) = attachments_dir() else {
        return input.to_string();
    };
    input
        .lines()
        .map(|line| {
            let Some((label, path)) = line.rsplit_once(" — ") else {
                return line.to_string();
            };
            let normalized = path.replace('\\', "/");
            let Some((_, file_name)) = normalized.rsplit_once("/chat-attachments/") else {
                return line.to_string();
            };
            if !stays_in_attachments_dir(file_name) {
                return line.to_string();
            }
            format!(
                "{label} — {}",
                attachment_path(&current_dir, file_name).display()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn replayed_attachments(parts: &[WirePart]) -> Result<Vec<SavedAttachment>> {
    let dir = attachments_dir()?;
    let mut saved = Vec::new();
    for part in parts.iter().filter(|part| part.kind == "image") {
        let Some(file_name) = part.text.clone() else {
            continue;
        };
        if !stays_in_attachments_dir(&file_name) {
            continue;
        }
        let path = attachment_path(&dir, &file_name);
        if !path.exists() {
            continue;
        }
        let display_name = match file_name.rsplit_once('/') {
            Some((_, name)) => name,
            None => file_name
                .split_once("__")
                .map_or(file_name.as_str(), |(_, name)| name),
        }
        .to_string();
        saved.push(SavedAttachment {
            file_name,
            path,
            display_name,
        });
    }
    Ok(saved)
}
