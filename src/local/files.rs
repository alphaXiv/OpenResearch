use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::error::{anyhow, Context as _, Result};
use crate::store::data_dir;

use super::model::LocalProject;

const IGNORED: &[&str] = &[".DS_Store", "Thumbs.db"];

const MAX_ENTRIES: usize = 2000;
const CHAT_ARTIFACTS_DIR: &str = "chats";

pub(super) fn files_root() -> PathBuf {
    let root = data_dir().join("files");
    let legacy = data_dir().join("artifacts");
    if !root.exists() && legacy.is_dir() {
        let _ = std::fs::rename(&legacy, &root);
    }
    root
}

pub fn files_dir(project: &LocalProject) -> PathBuf {
    files_root().join(&project.slug)
}

/// The artifacts dir as the UI sees it, for recognizing artifact paths in chat
/// links. Deliberately NOT canonicalized: the absolute path the agent inlines
/// into the transcript comes from the un-canonicalized `files_dir` (the
/// `{artifacts}` playbook token in `opencode.rs` and report-writing guidance),
/// so the surfaced string must match it byte-for-byte or the UI's prefix match
/// misses on symlinked data dirs (e.g. `/tmp` → `/private/tmp`).
pub fn files_dir_display(project: &LocalProject) -> String {
    files_dir(project).to_string_lossy().into_owned()
}

pub fn ensure_dir(project: &LocalProject) -> Result<PathBuf> {
    let dir = files_dir(project);
    std::fs::create_dir_all(&dir)
        .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

pub(super) fn chat_artifact_subdir(session_id: &str) -> String {
    format!("{CHAT_ARTIFACTS_DIR}/{session_id}")
}

pub(super) fn ensure_chat_artifacts(project: &LocalProject, session_id: &str) -> Result<String> {
    if !is_safe_rel_path(session_id) || session_id.contains(['/', ':']) {
        return Err(anyhow!("Invalid chat ID for the artifacts folder"));
    }
    let project_dir = ensure_dir(project)?;
    let subdir = chat_artifact_subdir(session_id);
    for dir in [
        project_dir.join(CHAT_ARTIFACTS_DIR),
        project_dir.join(&subdir),
    ] {
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if !dir.symlink_metadata()?.is_dir() {
                    return Err(anyhow!("Expected a directory at {}", dir.display()));
                }
            }
            Err(error) => {
                return Err(error).with_context(|| format!("Could not create {}", dir.display()));
            }
        }
    }
    Ok(subdir)
}

#[must_use]
pub enum ArtifactCleanup {
    Keep,
    PruneIfEmpty(PathBuf),
    DeleteAll(PathBuf),
}

impl ArtifactCleanup {
    pub fn apply(self) -> Result<()> {
        match self {
            Self::Keep => Ok(()),
            Self::PruneIfEmpty(dir) => {
                let _ = std::fs::remove_dir(dir);
                Ok(())
            }
            Self::DeleteAll(dir) => std::fs::remove_dir_all(&dir).map_err(|error| {
                anyhow!("Could not delete artifacts at {}: {error}", dir.display())
            }),
        }
    }
}

pub fn plan_project_artifact_cleanup(
    project: &LocalProject,
    delete_artifacts: bool,
    projects: &[LocalProject],
) -> Result<ArtifactCleanup> {
    plan_artifact_cleanup_at(
        &files_dir(project),
        delete_artifacts,
        projects.iter().map(|project| Path::new(&project.repo_path)),
    )
}

fn plan_artifact_cleanup_at<'a>(
    dir: &Path,
    delete_artifacts: bool,
    repositories: impl Iterator<Item = &'a Path>,
) -> Result<ArtifactCleanup> {
    let metadata = match std::fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ArtifactCleanup::Keep);
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        if !delete_artifacts {
            return Ok(ArtifactCleanup::Keep);
        }
        return Err(anyhow!(
            "The artifacts folder is a symbolic link. Keep artifacts or remove it manually."
        ));
    }
    let canonical_dir = crate::paths::canonicalize(dir)?;
    for repository in repositories {
        let repository = match crate::paths::canonicalize(repository) {
            Ok(repository) => repository,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) if !delete_artifacts => continue,
            Err(error) => return Err(error.into()),
        };
        if repository.starts_with(&canonical_dir) {
            if !delete_artifacts {
                return Ok(ArtifactCleanup::Keep);
            }
            return Err(anyhow!(
                "The artifacts folder contains a project source folder. Keep artifacts to preserve it."
            ));
        }
    }
    Ok(if delete_artifacts {
        ArtifactCleanup::DeleteAll(dir.to_path_buf())
    } else {
        ArtifactCleanup::PruneIfEmpty(dir.to_path_buf())
    })
}

pub fn is_safe_rel_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p
            .split('/')
            .any(|seg| seg == ".." || seg == "." || seg.is_empty())
}

fn resolves_inside(canonical_base: &Path, path: &Path) -> bool {
    crate::paths::canonicalize(path)
        .map(|c| c.starts_with(canonical_base))
        .unwrap_or(false)
}

fn followed_metadata(
    canonical_base: &Path,
    entry: &std::fs::DirEntry,
) -> Option<std::fs::Metadata> {
    let ft = entry.file_type().ok()?;
    if ft.is_symlink() {
        if !resolves_inside(canonical_base, &entry.path()) {
            return None;
        }
        std::fs::metadata(entry.path()).ok()
    } else {
        entry.metadata().ok()
    }
}

pub(crate) fn resolve_contained(base: &Path, rel_path: &str) -> Result<PathBuf> {
    if !is_safe_rel_path(rel_path) {
        return Err(anyhow!("invalid file path: {rel_path}"));
    }
    let canonical_base = crate::paths::canonicalize(base)
        .with_context(|| format!("Could not resolve {}", base.display()))?;
    let path = canonical_base.join(rel_path);
    let canonical = crate::paths::canonicalize(&path)
        .with_context(|| format!("Could not read {}", path.display()))?;
    if !canonical.starts_with(&canonical_base) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("path escapes the artifacts directory: {rel_path}"),
        )
        .into());
    }
    Ok(canonical)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FilePresentation {
    Image,
    Audio,
    Video,
    Pdf,
    Text,
    Unknown,
    Download,
}

impl FilePresentation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Pdf => "pdf",
            Self::Text => "text",
            Self::Unknown => "unknown",
            Self::Download => "download",
        }
    }
}

pub fn content_type_for_path(path: &str) -> &'static str {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "md" | "markdown" | "mdx" => "text/markdown; charset=utf-8",
        "apng" => "image/apng",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "ico" => "image/x-icon",
        "jfif" | "jpg" | "jpeg" => "image/jpeg",
        "jxl" => "image/jxl",
        "pbm" => "image/x-portable-bitmap",
        "pgm" => "image/x-portable-graymap",
        "png" => "image/png",
        "pnm" => "image/x-portable-anymap",
        "ppm" => "image/x-portable-pixmap",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "aac" => "audio/aac",
        "aif" | "aiff" => "audio/aiff",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "mid" | "midi" => "audio/midi",
        "mp3" => "audio/mpeg",
        "oga" | "ogg" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "weba" => "audio/webm",
        "3gp" => "video/3gpp",
        "avi" => "video/x-msvideo",
        "m4v" | "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "mpeg" | "mpg" => "video/mpeg",
        "ogv" => "video/ogg",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        "eps" | "ps" => "application/postscript",
        "7z" => "application/x-7z-compressed",
        "bz2" => "application/x-bzip2",
        "gz" | "tgz" => "application/gzip",
        "rar" => "application/vnd.rar",
        "tar" => "application/x-tar",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "eot" => "application/vnd.ms-fontobject",
        "otf" => "font/otf",
        "ttf" => "font/ttf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "json" | "jsonl" | "ipynb" => "application/json",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "txt" | "log" | "rst" | "bib" | "cfg" | "cmake" | "conf" | "dart" | "dockerignore"
        | "editorconfig" | "env" | "ex" | "exs" | "fs" | "fsx" | "gitattributes" | "gitignore"
        | "gitmodules" | "gql" | "graphql" | "gradle" | "hs" | "ini" | "jl" | "lock" | "lua"
        | "m" | "mm" | "nix" | "npmrc" | "properties" | "proto" | "qmd" | "r" | "rmd" | "swift"
        | "tex" => "text/plain; charset=utf-8",
        "htm" | "html" => "text/html; charset=utf-8",
        "xml" => "application/xml",
        "c" | "cc" | "cpp" | "cs" | "go" | "h" | "hpp" | "java" | "kt" | "php" | "pl" | "py"
        | "rb" | "rs" | "scala" | "sh" | "sql" | "toml" | "ts" | "tsx" | "vue" | "yaml" | "yml" => {
            "text/plain; charset=utf-8"
        }
        "css" => "text/css; charset=utf-8",
        "js" | "jsx" | "mjs" => "text/javascript; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn presentation_for_path(path: &str) -> FilePresentation {
    let content_type = content_type_for_path(path);
    if content_type.starts_with("image/") {
        FilePresentation::Image
    } else if content_type.starts_with("audio/") {
        FilePresentation::Audio
    } else if content_type.starts_with("video/") {
        FilePresentation::Video
    } else if content_type == "application/pdf" {
        FilePresentation::Pdf
    } else if content_type.starts_with("text/")
        || matches!(content_type, "application/json" | "application/xml")
        || matches!(
            path.rsplit('/')
                .next()
                .unwrap_or(path)
                .to_ascii_lowercase()
                .as_str(),
            "cargo.lock"
                | "dockerfile"
                | "gemfile"
                | "justfile"
                | "license"
                | "makefile"
                | "readme"
        )
        || path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with(".env"))
    {
        FilePresentation::Text
    } else if content_type != "application/octet-stream" {
        FilePresentation::Download
    } else {
        FilePresentation::Unknown
    }
}

pub fn content_disposition_for_path(path: &str) -> &'static str {
    if matches!(
        presentation_for_path(path),
        FilePresentation::Download | FilePresentation::Unknown
    ) || matches!(
        content_type_for_path(path),
        "application/xml" | "text/html; charset=utf-8"
    ) {
        "attachment"
    } else {
        "inline"
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentation: Option<FilePresentation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<ArtifactOrigin>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<ArtifactEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ArtifactOrigin {
    Chat { id: String },
    Run { id: String },
}

fn artifact_origin(path: &str) -> Option<ArtifactOrigin> {
    let (root, rest) = path.split_once('/')?;
    let id = rest.split('/').next()?.to_owned();
    match root {
        CHAT_ARTIFACTS_DIR => Some(ArtifactOrigin::Chat { id }),
        "runs" => Some(ArtifactOrigin::Run { id }),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactsListing {
    pub dir: String,
    pub entries: Vec<ArtifactEntry>,
    pub truncated: bool,
}

fn mtime_ms(md: &std::fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(super) fn is_ignored(name: &str) -> bool {
    name.starts_with('.') || IGNORED.contains(&name)
}

fn collect_tree(
    canonical_base: &Path,
    dir: &Path,
    rel_prefix: &str,
    seen: &mut usize,
) -> (Vec<ArtifactEntry>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (out, false);
    };
    for entry in entries.flatten() {
        if *seen >= MAX_ENTRIES {
            return (out, true);
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_ignored(&name) {
            continue;
        }
        let Some(md) = followed_metadata(canonical_base, &entry) else {
            continue;
        };
        *seen += 1;
        let rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let origin = artifact_origin(&rel);
        if md.is_dir() {
            let (children, hit) = collect_tree(canonical_base, &entry.path(), &rel, seen);
            truncated |= hit;
            if children.is_empty()
                && !hit
                && (rel == CHAT_ARTIFACTS_DIR || rel_prefix == CHAT_ARTIFACTS_DIR)
            {
                continue;
            }
            out.push(ArtifactEntry {
                name,
                path: rel,
                is_dir: true,
                size: 0,
                modified_at: mtime_ms(&md),
                presentation: None,
                origin,
                children,
            });
        } else if md.is_file() {
            let presentation = presentation_for_path(&rel);
            out.push(ArtifactEntry {
                name,
                path: rel,
                is_dir: false,
                size: md.len(),
                modified_at: mtime_ms(&md),
                presentation: Some(presentation),
                origin,
                children: Vec::new(),
            });
        }
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    (out, truncated)
}

pub fn list(project: &LocalProject) -> Result<ArtifactsListing> {
    let dir = ensure_dir(project)?;
    let canonical = crate::paths::canonicalize(&dir)
        .map_err(|e| anyhow!("Could not resolve {}: {}", dir.display(), e))?;
    let mut seen = 0;
    let (entries, truncated) = collect_tree(&canonical, &canonical, "", &mut seen);
    Ok(ArtifactsListing {
        dir: dir.to_string_lossy().into_owned(),
        entries,
        truncated,
    })
}

pub fn file_path(project: &LocalProject, rel_path: &str) -> Result<PathBuf> {
    resolve_contained(&files_dir(project), rel_path)
}

pub(crate) fn artifact_version(size: u64, modified: SystemTime) -> String {
    let nanos = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    format!("{size}-{nanos}")
}

pub fn delete_entry(project: &LocalProject, rel_path: &str) -> Result<()> {
    if !is_safe_rel_path(rel_path) {
        return Err(anyhow!("invalid file path: {rel_path}"));
    }
    let base = files_dir(project);
    let parent = match rel_path.rsplit_once('/') {
        Some((parent_rel, _)) => {
            resolve_contained(&base, parent_rel).map_err(|error| anyhow!("{error:#}"))?
        }
        None => crate::paths::canonicalize(&base)
            .map_err(|e| anyhow!("Could not resolve {}: {}", base.display(), e))?,
    };
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let path = parent.join(name);
    let md = std::fs::symlink_metadata(&path)
        .map_err(|e| anyhow!("Could not stat {}: {}", path.display(), e))?;
    if md.is_dir() {
        std::fs::remove_dir_all(&path)
    } else {
        std::fs::remove_file(&path)
    }
    .map_err(|e| anyhow!("Could not delete {}: {}", path.display(), e))
}

pub fn fingerprint(project: &LocalProject) -> u64 {
    let mut hasher = DefaultHasher::new();
    if let Ok(canonical) = crate::paths::canonicalize(files_dir(project)) {
        hash_dir(&canonical, &canonical, &mut hasher, &mut 0);
    }
    hasher.finish()
}

fn hash_dir(base: &Path, dir: &Path, hasher: &mut DefaultHasher, seen: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *seen >= MAX_ENTRIES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_ignored(&name) {
            continue;
        }
        let Some(md) = followed_metadata(base, &entry) else {
            continue;
        };
        *seen += 1;
        if let Ok(rel) = entry.path().strip_prefix(base) {
            rel.to_string_lossy().hash(hasher);
        }
        if md.is_dir() {
            hash_dir(base, &entry.path(), hasher, seen);
        } else {
            md.len().hash(hasher);
            md.modified().ok().hash(hasher);
        }
    }
}
