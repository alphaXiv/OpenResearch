use base64::Engine as _;
use serde::{Deserialize, Serialize};

use system::error::{anyhow, Result};

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub file_name: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UploadedAttachment {
    pub file_name: String,
    pub display_name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegacyImageAttachment {
    pub media_type: String,
    pub data_base64: String,
    #[serde(default)]
    pub name: Option<String>,
}

pub struct SavedAttachment {
    pub file_name: String,
    pub path: std::path::PathBuf,
    pub display_name: String,
}

pub struct StagedUpload {
    pub folder: std::path::PathBuf,
    pub staging_path: std::path::PathBuf,
    pub final_path: std::path::PathBuf,
    pub file_name: String,
    pub display_name: String,
}

pub use crate::db::CHAT_ATTACHMENTS_DIR as ATTACHMENTS_DIR;

pub fn attachments_dir() -> Result<std::path::PathBuf> {
    let dir = system::paths::data_dir().join(ATTACHMENTS_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

pub fn attachment_ext(media_type: &str, original: Option<&str>) -> String {
    let from_name = original
        .map(basename)
        .and_then(|base| base.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| {
            ext.len() <= 16 && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
        });
    let canonical = match media_type {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "application/pdf" => Some("pdf"),
        "video/mp4" => Some("mp4"),
        "video/webm" => Some("webm"),
        "video/quicktime" => Some("mov"),
        "audio/mpeg" => Some("mp3"),
        "audio/wav" | "audio/x-wav" => Some("wav"),
        "audio/ogg" => Some("ogg"),
        "audio/mp4" => Some("m4a"),
        _ => None,
    };
    if matches!(
        media_type,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "application/pdf"
    ) {
        return canonical.unwrap_or_default().into();
    }
    from_name.unwrap_or_else(|| canonical.unwrap_or_default().into())
}

pub fn without_attachment_tokens(text: &str) -> std::borrow::Cow<'_, str> {
    static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\[(?:Image|Video|Audio|PDF|File) #\d+\] ?").unwrap()
    });
    TOKEN.replace_all(text, "")
}

pub fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

pub fn is_picture_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "gif" | "webp")
}

fn clean_display_name(original: Option<&str>, fallback: &str) -> String {
    original
        .map(basename)
        .map(|n| n.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// Sanitize an original file name into the `<name>[.<ext>]` form embedded in the
/// server-minted attachment file name — ASCII alnum / `-` / `_` only (the set
/// the attachment route allows), no dots in the stem so the result can never
/// contain a `..` traversal sequence.
pub fn safe_attachment_name(original: Option<&str>, ext: &str) -> String {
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

pub fn new_attachment_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..ATTACHMENT_ID_LEN].to_string()
}

pub fn prepare_upload(media_type: &str, original: Option<&str>) -> Result<StagedUpload> {
    let dir = attachments_dir()?;
    let ext = attachment_ext(media_type, original);
    let safe = safe_attachment_name(original, &ext);
    let id = new_attachment_id();
    let folder = dir.join(&id);
    let staging_path = dir.join(format!(".upload-{id}.tmp"));
    let final_path = folder.join(&safe);
    let file_name = format!("{id}/{safe}");
    let display_name = clean_display_name(original, &safe);
    Ok(StagedUpload {
        folder,
        staging_path,
        final_path,
        file_name,
        display_name,
    })
}

pub fn resolve_attachments(refs: &[AttachmentRef]) -> Result<Vec<SavedAttachment>> {
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    let dir = attachments_dir()?;
    let mut saved = Vec::with_capacity(refs.len());
    for item in refs {
        if !is_attachment_name(&item.file_name) {
            return Err(anyhow!("invalid attachment reference: {}", item.file_name));
        }
        let path = attachment_path(&dir, &item.file_name);
        if !path.is_file() {
            return Err(anyhow!(
                "attachment is no longer on disk: {}",
                item.file_name
            ));
        }
        let leaf = basename(&item.file_name);
        let display_name = clean_display_name(item.display_name.as_deref(), leaf);
        saved.push(SavedAttachment {
            file_name: item.file_name.clone(),
            path,
            display_name,
        });
    }
    Ok(saved)
}

pub fn save_legacy_images(images: &[LegacyImageAttachment]) -> Result<Vec<AttachmentRef>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let mut refs = Vec::with_capacity(images.len());
    for img in images {
        let target = prepare_upload(&img.media_type, img.name.as_deref())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(img.data_base64.as_bytes())
            .map_err(|e| anyhow!("bad attachment data: {e}"))?;
        std::fs::create_dir(&target.folder)
            .map_err(|e| anyhow!("Could not create {}: {}", target.folder.display(), e))?;
        if let Err(e) = std::fs::write(&target.final_path, bytes) {
            let _ = std::fs::remove_dir(&target.folder);
            return Err(anyhow!(
                "Could not write {}: {}",
                target.final_path.display(),
                e
            ));
        }
        refs.push(AttachmentRef {
            file_name: target.file_name,
            display_name: Some(target.display_name),
        });
    }
    Ok(refs)
}
