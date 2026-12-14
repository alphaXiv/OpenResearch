use std::fs;
use std::path::{Path, PathBuf};

use crate::local::user_skills::{
    basename, copy_dir_all, depth, dir_size, migrate_project_scoped, mtime_ms, store_dir, tally_all,
};
use system::error::{anyhow, Result};

pub const SESSION_DIR_REL: &str = ".orx/latex-templates";

const MANAGED_MANIFEST: &str = ".orx-latex-templates";

const MAX_FILES: usize = 200;
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const MAX_NAME_LEN: usize = 48;

#[derive(Clone, Debug, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatexTemplate {
    pub name: String,
    pub entry: String,
    pub support_files: Vec<String>,
    pub bytes: u64,
    pub updated_at: i64,
}

fn root() -> PathBuf {
    let root = system::data_dir::data_dir().join("latex-templates");
    migrate_project_scoped(&root);
    root
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(MAX_NAME_LEN);
    out.trim_matches('-').to_string()
}

fn name_from_filename(filename: &str) -> Result<String> {
    let base = basename(filename);
    let stem = base.rsplit_once('.').map(|(s, _)| s).unwrap_or(base);
    let name = slug(stem);
    if name.is_empty() {
        return Err(anyhow!(
            "could not derive a template name from `{filename}` — rename it to something like `neurips-2024.zip`"
        ));
    }
    Ok(name)
}

fn extension(path: &str) -> String {
    basename(path)
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_junk(path: &str) -> bool {
    path.starts_with("__MACOSX/") || basename(path) == ".DS_Store"
}

fn pick_entry(files: &[(String, Vec<u8>)]) -> Option<String> {
    files
        .iter()
        .filter(|(name, _)| extension(name) == "tex")
        .min_by_key(|(name, body)| {
            let declares = !String::from_utf8_lossy(body).contains("\\documentclass");
            (declares, depth(name), name.clone())
        })
        .map(|(name, _)| name.clone())
}

pub fn save_upload(filename: &str, bytes: &[u8]) -> Result<LatexTemplate> {
    save_upload_in(&root(), filename, bytes)
}

fn save_upload_in(root: &Path, filename: &str, bytes: &[u8]) -> Result<LatexTemplate> {
    let name = name_from_filename(filename)?;
    let files = match extension(filename).as_str() {
        "zip" => read_zip(bytes)?,
        "tex" => {
            if bytes.len() as u64 > MAX_TOTAL_BYTES {
                return Err(anyhow!("template is too large"));
            }
            std::str::from_utf8(bytes)
                .map_err(|_| anyhow!("a .tex template must be UTF-8 text"))?;
            vec![(format!("{name}.tex"), bytes.to_vec())]
        }
        other => {
            return Err(anyhow!(
                "unsupported template file `.{other}` — upload a .tex or a .zip"
            ))
        }
    };
    write_template(root, &name, files)
}

fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    use std::io::{Cursor, Read};

    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| anyhow!("not a valid .zip archive: {e}"))?;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| anyhow!("reading zip entry: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .enclosed_name()
            .ok_or_else(|| anyhow!("zip contains an unsafe path"))?
            .to_string_lossy()
            .replace('\\', "/");
        if is_junk(&name) {
            continue;
        }
        if files.len() >= MAX_FILES {
            return Err(anyhow!("zip has too many files (max {MAX_FILES})"));
        }
        // Bound the read to the remaining budget so a deflate-bombed entry
        // (whose declared size can't be trusted) can't balloon `buf`.
        let mut buf = Vec::new();
        let room = MAX_TOTAL_BYTES.saturating_sub(total);
        (&mut entry)
            .take(room + 1)
            .read_to_end(&mut buf)
            .map_err(|e| anyhow!("reading zip entry {name}: {e}"))?;
        total = total.saturating_add(buf.len() as u64);
        if total > MAX_TOTAL_BYTES {
            return Err(anyhow!("zip is too large once extracted"));
        }
        files.push((name, buf));
    }
    if files.is_empty() {
        return Err(anyhow!("the .zip is empty"));
    }
    let prefix = common_directory(&files);
    let mut rebased = Vec::new();
    for (name, buf) in files {
        let rel = name.strip_prefix(&prefix).unwrap_or(&name);
        if rel.is_empty()
            || rel
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(anyhow!("zip contains an unsafe path: {name}"));
        }
        rebased.push((rel.to_string(), buf));
    }
    Ok(rebased)
}

fn common_directory(files: &[(String, Vec<u8>)]) -> String {
    let mut shared: Option<Vec<&str>> = None;
    for (name, _) in files {
        let dirs: Vec<&str> = name
            .rsplit_once('/')
            .map(|(dir, _)| dir.split('/').collect())
            .unwrap_or_default();
        shared = Some(match shared {
            None => dirs,
            Some(current) => current
                .iter()
                .zip(dirs.iter())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| *a)
                .collect(),
        });
    }
    match shared {
        Some(dirs) if !dirs.is_empty() => format!("{}/", dirs.join("/")),
        _ => String::new(),
    }
}

fn write_template(root: &Path, name: &str, files: Vec<(String, Vec<u8>)>) -> Result<LatexTemplate> {
    if pick_entry(&files).is_none() {
        return Err(anyhow!("a template must contain at least one .tex file"));
    }
    let dir = store_dir(root).join(name);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| anyhow!("could not replace template: {e}"))?;
    }
    for (rel, buf) in &files {
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| anyhow!("could not create {}: {e}", parent.display()))?;
        }
        fs::write(&dest, buf).map_err(|e| anyhow!("could not write {}: {e}", dest.display()))?;
    }
    read_template_at(&dir)
}

fn read_template_at(dir: &Path) -> Result<LatexTemplate> {
    let name = dir
        .file_name()
        .ok_or_else(|| anyhow!("template has no name"))?
        .to_string_lossy()
        .into_owned();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect(dir, dir, &mut files)?;
    let entry = pick_entry(&files).ok_or_else(|| anyhow!("template has no .tex"))?;
    let mut support_files: Vec<String> = files
        .iter()
        .map(|(rel, _)| rel.clone())
        .filter(|rel| *rel != entry)
        .collect();
    support_files.sort();
    Ok(LatexTemplate {
        updated_at: mtime_ms(&dir.join(&entry)),
        bytes: dir_size(dir),
        name,
        entry,
        support_files,
    })
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|e| anyhow!("could not read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| anyhow!("could not read dir entry: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect(base, &path, out)?;
            continue;
        }
        let Ok(rel) = path.strip_prefix(base) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let body = if extension(&rel) == "tex" {
            fs::read(&path).unwrap_or_default()
        } else {
            Vec::new()
        };
        out.push((rel, body));
    }
    Ok(())
}

pub fn list() -> Vec<LatexTemplate> {
    list_in(&root())
}

fn list_in(root: &Path) -> Vec<LatexTemplate> {
    let Ok(entries) = fs::read_dir(store_dir(root)) else {
        return Vec::new();
    };
    let mut out: Vec<LatexTemplate> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| read_template_at(&e.path()).ok())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn delete(name: &str) -> Result<()> {
    delete_in(&root(), name)
}

fn delete_in(root: &Path, name: &str) -> Result<()> {
    // `Path::join("")` returns the parent, so an empty name would delete the
    // whole store directory — every template the user has uploaded.
    if name.is_empty() || name != slug(name) {
        return Err(anyhow!("unknown template `{name}`"));
    }
    let dir = store_dir(root).join(name);
    if !dir.is_dir() {
        return Err(anyhow!("unknown template `{name}`"));
    }
    fs::remove_dir_all(&dir).map_err(|e| anyhow!("could not delete template: {e}"))?;
    Ok(())
}

pub fn write_into_session(worktree: &Path) -> Result<()> {
    write_into_session_in(&root(), worktree)
}

fn write_into_session_in(root: &Path, worktree: &Path) -> Result<()> {
    let base = worktree.join(SESSION_DIR_REL);
    let mut managed: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(store_dir(root)) {
        for entry in entries.flatten() {
            let src = entry.path();
            if !src.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let dest = base.join(&name);
            if tally_all(&dest) != tally_all(&src) {
                if dest.exists() {
                    let _ = fs::remove_dir_all(&dest);
                }
                if copy_dir_all(&src, &dest).is_err() {
                    let _ = fs::remove_dir_all(&dest);
                    continue;
                }
            }
            if !managed.contains(&name) {
                managed.push(name);
            }
        }
    }
    if let Ok(prev) = fs::read_to_string(base.join(MANAGED_MANIFEST)) {
        // The manifest sits in the agent-writable worktree, so a name from it is
        // untrusted: `join` on an absolute or `..` path escapes `base`.
        for name in prev.lines().filter(|n| !n.is_empty() && *n == slug(n)) {
            if !managed.iter().any(|m| m == name) {
                let _ = fs::remove_dir_all(base.join(name));
            }
        }
    }
    if base.exists() {
        let _ = fs::write(base.join(MANAGED_MANIFEST), managed.join("\n"));
    }
    Ok(())
}
