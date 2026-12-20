use std::collections::hash_map::DefaultHasher;
use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use system::error::{anyhow, Context as _, Result};
use system::paths::data_dir;

use store::{LocalProject, Store};

use crate::db::ProjectsDb;

const IGNORED: &[&str] = &[".DS_Store", "Thumbs.db"];

const MAX_ENTRIES: usize = 2000;

pub fn root() -> PathBuf {
    let root = data_dir().join("files");
    let legacy = data_dir().join("artifacts");
    if !root.exists() && legacy.is_dir() {
        let _ = std::fs::rename(&legacy, &root);
    }
    root
}

pub fn dir(project: &LocalProject) -> PathBuf {
    root().join(&project.slug)
}

fn path_exists(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("Could not inspect {}", path.display())),
    }
}

fn staging_path(root: &Path, id: i32) -> PathBuf {
    root.join(format!(".orx-artifact-move-{id}"))
}

fn unique_path(dir: &Path, name: &OsStr) -> Result<PathBuf> {
    let mut number = 2u32;
    loop {
        let mut candidate = OsString::from(name);
        candidate.push(format!("-{number}"));
        let path = dir.join(candidate);
        if !path_exists(&path)? {
            return Ok(path);
        }
        number += 1;
    }
}

fn merge_dir(source: &Path, target: &Path) -> Result<()> {
    std::fs::create_dir_all(target)
        .with_context(|| format!("Could not create {}", target.display()))?;
    for entry in
        std::fs::read_dir(source).with_context(|| format!("Could not read {}", source.display()))?
    {
        let entry = entry.with_context(|| format!("Could not read {}", source.display()))?;
        let from = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("Could not inspect {}", from.display()))?;
        let name = entry.file_name();
        let mut to = target.join(&name);
        if path_exists(&to)? {
            let metadata = std::fs::symlink_metadata(&to)
                .with_context(|| format!("Could not inspect {}", to.display()))?;
            if file_type.is_dir() && metadata.file_type().is_dir() {
                merge_dir(&from, &to)?;
                continue;
            }
            to = unique_path(target, &name)?;
        }
        std::fs::rename(&from, &to)
            .with_context(|| format!("Could not move {} to {}", from.display(), to.display()))?;
    }
    std::fs::remove_dir(source)
        .with_context(|| format!("Could not remove {}", source.display()))?;
    Ok(())
}

pub fn reconcile_slug_moves(store: &Store) -> Result<()> {
    let mut moves = ProjectsDb(store).project_artifact_moves()?;
    if moves.is_empty() {
        return Ok(());
    }
    let root = root();
    loop {
        if moves.is_empty() {
            return Ok(());
        }
        let mut progressed = false;
        let mut index = 0;
        while index < moves.len() {
            let id = moves[index].id;
            let old_slug = moves[index].old_slug.clone();
            let new_slug = moves[index].new_slug.clone();
            if old_slug == new_slug {
                ProjectsDb(store).delete_project_artifact_move(id)?;
                moves.remove(index);
                progressed = true;
                continue;
            }
            let old = root.join(&old_slug);
            let staged = staging_path(&root, id);
            let new = root.join(&new_slug);
            let old_present = moves
                .iter()
                .map(|item| path_exists(&root.join(&item.old_slug)))
                .collect::<Result<Vec<_>>>()?;
            let has_staged = path_exists(&staged)?;
            let has_old = old_present[index];
            if !has_staged && !has_old {
                ProjectsDb(store).delete_project_artifact_move(id)?;
                moves.remove(index);
                progressed = true;
                continue;
            }
            let blocked = moves.iter().enumerate().any(|(other_index, other)| {
                other_index != index && other.old_slug == new_slug && old_present[other_index]
            });
            if blocked {
                index += 1;
                continue;
            }
            let source = if has_staged { staged } else { old };
            if path_exists(&new)? {
                merge_dir(&source, &new)?;
            } else {
                std::fs::rename(&source, &new).with_context(|| {
                    format!("Could not move {} to {}", source.display(), new.display())
                })?;
            }
            ProjectsDb(store).delete_project_artifact_move(id)?;
            moves.remove(index);
            progressed = true;
        }
        if progressed {
            continue;
        }
        let mut to_stage = None;
        for item in &moves {
            let old = root.join(&item.old_slug);
            let staged = staging_path(&root, item.id);
            if path_exists(&old)? && !path_exists(&staged)? {
                to_stage = Some((old, staged));
                break;
            }
        }
        let Some((old, staged)) = to_stage else {
            return Err(anyhow!(
                "Could not move saved project files because their folders are in an unexpected state."
            ));
        };
        std::fs::rename(&old, &staged)
            .with_context(|| format!("Could not move {} to {}", old.display(), staged.display()))?;
    }
}

/// The artifacts dir as the UI sees it, for recognizing artifact paths in chat
/// links. Deliberately NOT canonicalized: the absolute path the agent inlines
/// into the transcript comes from the un-canonicalized `files_dir` (the
/// `{artifacts}` playbook token in `opencode.rs` and report-writing guidance),
/// so the surfaced string must match it byte-for-byte or the UI's prefix match
/// misses on symlinked data dirs (e.g. `/tmp` → `/private/tmp`).
pub(crate) fn display_dir(project: &LocalProject) -> String {
    dir(project).to_string_lossy().into_owned()
}

pub(crate) fn ensure_dir(project: &LocalProject) -> Result<PathBuf> {
    let dir = dir(project);
    std::fs::create_dir_all(&dir)
        .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

#[must_use]
pub enum Cleanup {
    Keep,
    PruneIfEmpty(PathBuf),
    DeleteAll(PathBuf),
}

impl Cleanup {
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

pub fn plan_cleanup(
    project: &LocalProject,
    delete_artifacts: bool,
    projects: &[LocalProject],
) -> Result<Cleanup> {
    plan_artifact_cleanup_at(
        &dir(project),
        delete_artifacts,
        projects.iter().map(|project| Path::new(&project.repo_path)),
    )
}

fn plan_artifact_cleanup_at<'a>(
    dir: &Path,
    delete_artifacts: bool,
    repositories: impl Iterator<Item = &'a Path>,
) -> Result<Cleanup> {
    let metadata = match std::fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Cleanup::Keep),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        if !delete_artifacts {
            return Ok(Cleanup::Keep);
        }
        return Err(anyhow!(
            "The artifacts folder is a symbolic link. Keep artifacts or remove it manually."
        ));
    }
    let canonical_dir = system::paths::canonicalize(dir)?;
    for repository in repositories {
        let repository = match system::paths::canonicalize(repository) {
            Ok(repository) => repository,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) if !delete_artifacts => continue,
            Err(error) => return Err(error.into()),
        };
        if repository.starts_with(&canonical_dir) {
            if !delete_artifacts {
                return Ok(Cleanup::Keep);
            }
            return Err(anyhow!("The artifacts folder contains a project source folder. Keep artifacts to preserve it."));
        }
    }
    Ok(if delete_artifacts {
        Cleanup::DeleteAll(dir.to_path_buf())
    } else {
        Cleanup::PruneIfEmpty(dir.to_path_buf())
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
    system::paths::canonicalize(path)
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

pub fn resolve(base: &Path, rel_path: &str) -> Result<PathBuf> {
    if !is_safe_rel_path(rel_path) {
        return Err(anyhow!("invalid file path: {rel_path}"));
    }
    let canonical_base = system::paths::canonicalize(base)
        .with_context(|| format!("Could not resolve {}", base.display()))?;
    let path = canonical_base.join(rel_path);
    let canonical = system::paths::canonicalize(&path)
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

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentation: Option<api::mime::FilePresentation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<ArtifactEntry>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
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

pub fn is_ignored(name: &str) -> bool {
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
        if md.is_dir() {
            let (children, hit) = collect_tree(canonical_base, &entry.path(), &rel, seen);
            truncated |= hit;
            out.push(ArtifactEntry {
                name,
                path: rel,
                is_dir: true,
                size: 0,
                modified_at: mtime_ms(&md),
                presentation: None,
                children,
            });
        } else if md.is_file() {
            let presentation = api::mime::presentation_for_path(&rel);
            out.push(ArtifactEntry {
                name,
                path: rel,
                is_dir: false,
                size: md.len(),
                modified_at: mtime_ms(&md),
                presentation: Some(presentation),
                children: Vec::new(),
            });
        }
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    (out, truncated)
}

pub fn list(project: &LocalProject) -> Result<ArtifactsListing> {
    let dir = ensure_dir(project)?;
    let canonical = system::paths::canonicalize(&dir)
        .map_err(|e| anyhow!("Could not resolve {}: {}", dir.display(), e))?;
    let mut seen = 0;
    let (entries, truncated) = collect_tree(&canonical, &canonical, "", &mut seen);
    Ok(ArtifactsListing {
        dir: dir.to_string_lossy().into_owned(),
        entries,
        truncated,
    })
}

pub fn version(size: u64, modified: SystemTime) -> String {
    let nanos = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    format!("{size}-{nanos}")
}

pub fn delete(project: &LocalProject, rel_path: &str) -> Result<()> {
    if !is_safe_rel_path(rel_path) {
        return Err(anyhow!("invalid file path: {rel_path}"));
    }
    let base = dir(project);
    let parent = match rel_path.rsplit_once('/') {
        Some((parent_rel, _)) => {
            resolve(&base, parent_rel).map_err(|error| anyhow!("{error:#}"))?
        }
        None => system::paths::canonicalize(&base)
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
    if let Ok(canonical) = system::paths::canonicalize(dir(project)) {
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
