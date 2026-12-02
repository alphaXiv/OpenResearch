//! The skills the agent gets in every session — the dashboard's Customize tab.
//!
//! Unlike the built-in `orx-*` modules in [`super::agent_skills`] (embedded in
//! the binary), these come from the user, from two sources that share one flat
//! list:
//!
//! * **Uploaded** — `data_dir()/user-skills/global/<name>/`, added from the
//!   Customize tab.
//! * **Mirrored** — the skills dirs of the coding agents installed on this
//!   machine (`~/.claude/skills`, `~/.agents/skills`, …) plus the skills their
//!   installed plugins ship, read live so a skill the user edits in Claude Code
//!   or Codex is the one the next session runs. An upload of the same name
//!   shadows the mirror.
//!
//! Both sources appear in the composer menu. Only explicit uploads are written
//! into sessions; discovered skills remain owned by their native harness.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{anyhow, Result};
use crate::local::agent_skills::SkillSet;
use crate::local::harness::registry;

/// Reject pathological archives: a skill is a handful of small text files, not
/// a tarball. Caps guard the extract path against zip bombs (the composer also
/// caps the upload size client-side).
const MAX_FILES: usize = 500;
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const MAX_NAME_LEN: usize = 64;
const MAX_DESCRIPTION_LEN: usize = 2048;

/// One skill available to every session, as served to the UI.
#[derive(Clone, Debug)]
pub struct UserSkill {
    pub name: String,
    pub description: String,
    /// The coding agent or plugin this skill is mirrored from — `None` when
    /// uploaded here. A mirrored skill is read-only: it is managed where it
    /// lives.
    pub origin: Option<String>,
    pub plugin: Option<String>,
    /// Total size of the skill folder on disk.
    pub bytes: u64,
    /// `SKILL.md` mtime in epoch millis (0 if unavailable).
    pub updated_at: i64,
}

// --- storage layout -----------------------------------------------------------

/// Every entry path resolves the store through here, which is also where the
/// retired per-project layout gets folded in: after the first run that costs one
/// `is_dir`, and no other choke point covers the CLI and the dashboard alike.
fn root() -> PathBuf {
    let root = crate::store::data_dir().join("user-skills");
    migrate_project_scoped(&root);
    root
}

/// Uploaded skills all live in one directory — the store had a per-project scope
/// before, kept here as the on-disk name so existing installs need no move.
pub(crate) fn store_dir(root: &Path) -> PathBuf {
    root.join("global")
}

/// Lift what the retired per-project scope held into the single store. Anything
/// that can't move — a name the global store already uses, or a rename that
/// failed — stays exactly where it is, because it is the user's only copy; the
/// old tree is removed only once emptied, so a later run retries. Shared with
/// [`super::latex_templates`], whose store has the same shape.
pub(crate) fn migrate_project_scoped(root: &Path) {
    let projects = root.join("projects");
    if !projects.is_dir() {
        return;
    }
    let dest_base = store_dir(root);
    if let Ok(entries) = fs::read_dir(&projects) {
        for project in entries.flatten() {
            if project.file_name() == ".DS_Store" {
                let _ = fs::remove_file(project.path());
                continue;
            }
            let Ok(items) = fs::read_dir(project.path()) else {
                continue;
            };
            for item in items.flatten() {
                // Junk keeps a dir non-empty, which would keep the retired tree
                // — and this walk — alive on every call forever.
                if item.file_name() == ".DS_Store" {
                    let _ = fs::remove_file(item.path());
                    continue;
                }
                let dest = dest_base.join(item.file_name());
                if dest.exists() || !item.path().is_dir() {
                    continue;
                }
                if fs::create_dir_all(&dest_base).is_ok() {
                    let _ = fs::rename(item.path(), &dest);
                }
            }
            // Non-recursive: succeeds only when everything moved out.
            let _ = fs::remove_dir(project.path());
        }
    }
    let _ = fs::remove_dir(&projects);
}

// --- frontmatter --------------------------------------------------------------

pub(crate) struct Frontmatter {
    pub(crate) name: String,
    pub(crate) description: String,
}

/// Parse the `name:`/`description:` from a `SKILL.md` YAML frontmatter block.
/// Covers the shapes skills are actually written in: a plain or quoted scalar,
/// a folded/literal block (`>-`, `|`), and a value continued on the following
/// indented lines. A skill whose frontmatter we can't read is a skill the user
/// never sees, so this errs towards reading it.
pub(crate) fn parse_frontmatter(content: &str) -> Result<Frontmatter> {
    parse_frontmatter_with_name(content, None)
}

fn parse_frontmatter_with_name(content: &str, fallback_name: Option<&str>) -> Result<Frontmatter> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let after_open = content
        .strip_prefix("---")
        .and_then(|r| r.strip_prefix('\n').or_else(|| r.strip_prefix("\r\n")))
        .ok_or_else(|| anyhow!("SKILL.md must open with a `---` frontmatter block"))?;
    let end = after_open
        .find("\n---")
        .ok_or_else(|| anyhow!("SKILL.md frontmatter is not closed with `---`"))?;
    let block = &after_open[..end];

    let mut name = None;
    let mut description = None;
    let lines: Vec<&str> = block.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let Some((key, rest)) = top_level_key(lines[i]) else {
            i += 1;
            continue;
        };
        i += 1;
        if key != "name" && key != "description" {
            continue;
        }
        // Everything indented under the key (blank lines included) belongs to
        // its value; a line back at column 0 starts the next key, and a comment
        // there ends the value rather than joining it.
        let mut continuation: Vec<&str> = Vec::new();
        while i < lines.len() && top_level_key(lines[i]).is_none() && !is_comment(lines[i]) {
            continuation.push(lines[i].trim());
            i += 1;
        }
        let value = parse_scalar(&join_value(rest.trim(), &continuation));
        if key == "name" {
            name = Some(value);
        } else {
            description = Some(value);
        }
    }

    let name = name
        .or_else(|| fallback_name.map(str::to_owned))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("SKILL.md frontmatter is missing a `name:` field"))?;
    let mut description = description
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("SKILL.md frontmatter is missing a `description:` field"))?;
    // Truncated rather than rejected: the cap bounds what we hold and show, and
    // a long description in a skill the user already installed elsewhere is no
    // reason to make that skill disappear.
    if description.chars().count() > MAX_DESCRIPTION_LEN {
        description = description.chars().take(MAX_DESCRIPTION_LEN).collect();
    }
    Ok(Frontmatter { name, description })
}

/// A comment at column 0. An indented `#` is content inside a block scalar.
fn is_comment(line: &str) -> bool {
    line.starts_with('#')
}

/// `("name", "the rest")` for a mapping key at column 0. Indented lines (a
/// value's continuation, or a nested mapping's own keys) return `None`.
fn top_level_key(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(char::is_whitespace) || is_comment(line) {
        return None;
    }
    let (key, rest) = line.split_once(':')?;
    let key = key.trim();
    (!key.is_empty() && !key.contains(char::is_whitespace)).then_some((key, rest))
}

/// One value from its first line plus the indented lines under it. A `|` block
/// keeps its line breaks; everything else folds onto one line, which is how a
/// wrapped description was meant to read.
fn join_value(first: &str, continuation: &[&str]) -> String {
    if is_block_indicator(first, '|') {
        return continuation.join("\n").trim().to_string();
    }
    let folded = if is_block_indicator(first, '>') {
        ""
    } else {
        first
    };
    std::iter::once(folded)
        .chain(continuation.iter().copied())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A `|`/`>` block header, with only YAML's chomping and indent modifiers after
/// it — so a value that merely starts with the character (`>50 tests run.`) is
/// still read as text.
fn is_block_indicator(value: &str, indicator: char) -> bool {
    value.starts_with(indicator)
        && value[indicator.len_utf8()..]
            .chars()
            .all(|c| c == '-' || c == '+' || c.is_ascii_digit())
}

/// Decode a YAML scalar: JSON/double-quoted, single-quoted, or bare.
fn parse_scalar(v: &str) -> String {
    if v.starts_with('"') {
        if let Ok(s) = serde_json::from_str::<String>(v) {
            return s;
        }
        // A YAML double-quoted scalar JSON rejects (a stray escape, say) still
        // reads fine once unwrapped — better that than dropping the skill.
        if v.len() >= 2 && v.ends_with('"') {
            return v[1..v.len() - 1].replace("\\\"", "\"");
        }
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    v.to_string()
}

// --- name validation ----------------------------------------------------------

/// Slug rule shared with the built-in skills: `^[a-z0-9]+(-[a-z0-9]+)*$`. This
/// is also what the harnesses require of a skill `name`.
pub(crate) fn is_valid_slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name.split('-').all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkillSelection {
    Auto,
    Personal,
    Project,
}

pub(crate) fn parse_selection(token: &str) -> Option<(&str, SkillSelection)> {
    let (name, source) = if let Some(name) = token.strip_suffix('^') {
        (name, SkillSelection::Personal)
    } else if let Some(name) = token.strip_suffix('~') {
        (name, SkillSelection::Project)
    } else {
        match token.rsplit_once('@') {
            Some((name, "personal" | "u")) => (name, SkillSelection::Personal),
            Some((name, "project" | "p")) => (name, SkillSelection::Project),
            Some(_) => return None,
            None => (token, SkillSelection::Auto),
        }
    };
    is_valid_slug(name).then_some((name, source))
}

/// Names owned by the built-ins: the `orx-` namespace, any bundled agent skill
/// (bare or prefixed), and the composer's slash-skill catalog. Rejected so an
/// upload can never shadow or be shadowed by a built-in.
fn is_reserved(name: &str) -> bool {
    name == "plan"
        || name.starts_with("orx-")
        || crate::local::agent_skills::find(name, SkillSet::Full).is_some()
        || crate::local::agent_skills::find(name, SkillSet::Local).is_some()
        || crate::local::skills::CATALOG.iter().any(|s| s.name == name)
}

fn validate_name(name: &str) -> Result<()> {
    if !is_valid_slug(name) {
        return Err(anyhow!(
            "skill name `{name}` must be lowercase letters, digits, and single hyphens"
        ));
    }
    if is_reserved(name) {
        return Err(anyhow!("`{name}` is reserved by a built-in skill"));
    }
    Ok(())
}

// --- save ---------------------------------------------------------------------

pub fn save_upload(filename: &str, bytes: &[u8]) -> Result<UserSkill> {
    let extension = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "zip" => save_zip(bytes),
        "md" | "markdown" => save_skill_md(bytes),
        _ => Err(anyhow!("provide a SKILL.md file or a skill ZIP")),
    }
}

/// Save a single-file `SKILL.md` upload. The name comes from its frontmatter.
pub fn save_skill_md(content: &[u8]) -> Result<UserSkill> {
    save_skill_md_in(&root(), content)
}

fn save_skill_md_in(root: &Path, content: &[u8]) -> Result<UserSkill> {
    let text = std::str::from_utf8(content).map_err(|_| anyhow!("SKILL.md must be UTF-8 text"))?;
    let fm = parse_frontmatter(text)?;
    validate_name(&fm.name)?;
    write_skill(
        root,
        &fm.name,
        vec![("SKILL.md".to_string(), content.to_vec())],
    )
}

/// Save a `.zip` of a skill folder. Locates the `SKILL.md` (root or a single
/// wrapping dir), rebases every sibling file beneath it, and writes the folder
/// verbatim. Rejects unsafe paths, oversized archives, and a missing/ambiguous
/// `SKILL.md`.
pub fn save_zip(bytes: &[u8]) -> Result<UserSkill> {
    save_zip_in(&root(), bytes)
}

fn save_zip_in(root: &Path, bytes: &[u8]) -> Result<UserSkill> {
    use std::io::{Cursor, Read};

    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| anyhow!("not a valid .zip archive: {e}"))?;

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut skill_md: Option<String> = None;
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| anyhow!("reading zip entry: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        // `enclosed_name` returns None for absolute paths and `..` escapes.
        let name = entry
            .enclosed_name()
            .ok_or_else(|| anyhow!("zip contains an unsafe path"))?
            .to_string_lossy()
            .replace('\\', "/");
        if name.starts_with("__MACOSX/") || basename(&name) == ".DS_Store" {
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
        if basename(&name) == "SKILL.md" {
            // Prefer the shallowest SKILL.md if several appear.
            if skill_md
                .as_deref()
                .is_none_or(|existing| depth(&name) < depth(existing))
            {
                skill_md = Some(name.clone());
            }
        }
        files.push((name, buf));
    }

    let skill_md = skill_md.ok_or_else(|| anyhow!("the .zip must contain a SKILL.md"))?;
    let prefix = match skill_md.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/"),
        None => String::new(),
    };

    let md = files
        .iter()
        .find(|(n, _)| *n == skill_md)
        .map(|(_, b)| b.clone())
        .unwrap_or_default();
    let text = std::str::from_utf8(&md).map_err(|_| anyhow!("SKILL.md must be UTF-8 text"))?;
    let fm = parse_frontmatter(text)?;
    validate_name(&fm.name)?;

    let mut rebased: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, buf) in files {
        let Some(rel) = name.strip_prefix(&prefix) else {
            continue; // a stray file outside the skill folder — ignore
        };
        if rel.is_empty()
            || rel
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(anyhow!("zip contains an unsafe path: {name}"));
        }
        rebased.push((rel.to_string(), buf));
    }

    write_skill(root, &fm.name, rebased)
}

fn write_skill(root: &Path, name: &str, files: Vec<(String, Vec<u8>)>) -> Result<UserSkill> {
    if !files.iter().any(|(rel, _)| rel == "SKILL.md") {
        return Err(anyhow!("skill folder must contain a SKILL.md at its root"));
    }
    let dir = store_dir(root).join(name);
    // A re-upload fully replaces the prior version — no stale sibling files.
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| anyhow!("could not replace skill: {e}"))?;
    }
    for (rel, buf) in &files {
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| anyhow!("could not create {}: {e}", parent.display()))?;
        }
        fs::write(&dest, buf).map_err(|e| anyhow!("could not write {}: {e}", dest.display()))?;
    }
    read_uploaded_at(&dir)
}

// --- mirrored coding-agent skills ---------------------------------------------

/// A skill folder belonging to an installed coding agent — its own, or one from
/// a plugin it has installed — discovered for the picker without copying it.
struct Mirrored {
    /// Display name of the agent or plugin it came from, for the UI badge.
    origin: String,
    /// The harness that can resolve this native skill.
    harness: String,
    plugin: bool,
    report: usize,
    dir: PathBuf,
    name: String,
    description: String,
}

fn available_mirrored(root: &Path, skills: Vec<Mirrored>, harness: Option<&str>) -> Vec<Mirrored> {
    skills
        .into_iter()
        .filter(|skill| !root.join("excluded").join(&skill.name).exists())
        .filter(|skill| harness.is_none_or(|harness| skill.harness == harness))
        .collect()
}

#[derive(Serialize)]
pub struct SkillDiscovery {
    agent: String,
    origin: String,
    path: String,
    status: SkillRootStatus,
    accepted: usize,
    skipped: Vec<SkippedSkill>,
    /// A skill in the root couldn't be read, so what was found is not the whole catalog.
    #[serde(skip)]
    partial: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum SkillRootStatus {
    Scanned,
    Missing,
    Unreadable,
}

#[derive(Serialize)]
struct SkippedSkill {
    path: String,
    reason: String,
}

impl SkillDiscovery {
    fn skip(&mut self, path: &Path, reason: impl Into<String>) {
        self.skipped.push(SkippedSkill {
            path: path.to_string_lossy().into_owned(),
            reason: reason.into(),
        });
    }
}

/// Every mirrorable skill across the harnesses on this machine: each one's own
/// global skills dir, plus the skills that come with its installed plugins.
/// Sorted by name (then origin) so the first of a duplicated name always wins.
fn discover_mirrored() -> (Vec<Mirrored>, Vec<SkillDiscovery>) {
    let mut out = Vec::new();
    let mut reports = Vec::new();
    for harness in registry() {
        if harness.session_skills_dir().is_none() {
            continue;
        }
        let roots = harness
            .native_skill_roots()
            .into_iter()
            .map(|dir| (harness.name().to_string(), dir, false))
            .chain(
                harness
                    .plugin_skills_dirs()
                    .into_iter()
                    .map(|(plugin, dir)| (plugin, dir, true)),
            );
        let mut seen = HashSet::new();
        for (origin, dir, plugin) in roots {
            if !plugin
                && !seen.insert(crate::paths::canonicalize(&dir).unwrap_or_else(|_| dir.clone()))
            {
                continue;
            }
            let mut report =
                collect_mirrored(&dir, &origin, harness.id(), plugin, reports.len(), &mut out);
            report.agent = harness.name().to_string();
            reports.push(report);
        }
    }
    out.sort_by(|a, b| {
        (a.name.as_str(), a.origin.as_str()).cmp(&(b.name.as_str(), b.origin.as_str()))
    });
    (out, reports)
}

fn collect_mirrored(
    dir: &Path,
    origin: &str,
    harness: &str,
    plugin: bool,
    report_index: usize,
    out: &mut Vec<Mirrored>,
) -> SkillDiscovery {
    let mut report = SkillDiscovery {
        agent: origin.to_string(),
        origin: origin.to_string(),
        path: dir.to_string_lossy().into_owned(),
        status: SkillRootStatus::Scanned,
        accepted: 0,
        skipped: Vec::new(),
        partial: false,
    };
    // A plugin can name one skill folder instead of a folder of skills.
    let only = (plugin && dir.join("SKILL.md").is_file()).then_some(dir);
    let entries = match fs::read_dir(only.and_then(Path::parent).unwrap_or(dir)) {
        Ok(entries) => entries,
        Err(error) => {
            report.status = if error.kind() == std::io::ErrorKind::NotFound {
                SkillRootStatus::Missing
            } else {
                SkillRootStatus::Unreadable
            };
            return report;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.partial = true;
                report.skip(dir, format!("unreadable entry ({:?})", error.kind()));
                continue;
            }
        };
        let path = entry.path();
        if only.is_some_and(|only| path != only) {
            continue;
        }
        match path.metadata() {
            Ok(metadata) if !metadata.is_dir() => continue,
            Ok(_) => {}
            Err(error) => {
                report.partial |= error.kind() != std::io::ErrorKind::NotFound;
                report.skip(&path, format!("unreadable entry ({:?})", error.kind()));
                continue;
            }
        }
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        if dir_name == "orx" || dir_name.starts_with("orx-") {
            report.skip(&path, "reserved name");
            continue;
        }
        let content = match fs::read_to_string(path.join("SKILL.md")) {
            Ok(content) => content,
            Err(error) => {
                let reason = if error.kind() == std::io::ErrorKind::NotFound {
                    "no SKILL.md".to_string()
                } else {
                    report.partial = true;
                    format!("unreadable SKILL.md ({:?})", error.kind())
                };
                report.skip(&path, reason);
                continue;
            }
        };
        let fallback = (harness == "antigravity").then_some(dir_name.as_str());
        let fm = match parse_frontmatter_with_name(&content, fallback) {
            Ok(fm) => fm,
            Err(error) => {
                report.skip(&path, format!("malformed metadata: {error}"));
                continue;
            }
        };
        if !is_valid_slug(&fm.name) {
            report.skip(&path, "invalid name");
            continue;
        }
        if is_reserved(&fm.name) {
            report.skip(&path, "reserved name");
            continue;
        }
        out.push(Mirrored {
            origin: origin.to_string(),
            harness: harness.to_string(),
            plugin,
            report: report_index,
            dir: path,
            name: fm.name,
            description: fm.description,
        });
    }
    report
}

/// Uploads and native skills, one per name (uploads win), with discovery reports.
pub fn list() -> (Vec<UserSkill>, Vec<SkillDiscovery>) {
    let (skills, reports) = discover_mirrored();
    catalog_in(&root(), &skills, reports)
}

// --- list / find / delete -----------------------------------------------------

/// Read an uploaded skill folder. Its **directory name** is the id, not the
/// frontmatter `name` that created it: everything else — `/name` invocation,
/// delete, the copy into a session — resolves through the directory, and a
/// hand-edited `name:` must not detach the two.
fn read_uploaded_at(dir: &Path) -> Result<UserSkill> {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| is_valid_slug(n))
        .ok_or_else(|| anyhow!("`{}` is not a skill folder", dir.display()))?;
    let tally = within_budget(dir)
        .ok_or_else(|| anyhow!("`{}` is larger than a skill folder may be", dir.display()))?;
    let md_path = dir.join("SKILL.md");
    let content = fs::read_to_string(&md_path)
        .map_err(|e| anyhow!("could not read {}: {e}", md_path.display()))?;
    let fm = parse_frontmatter(&content)?;
    Ok(UserSkill {
        name,
        description: fm.description,
        origin: None,
        plugin: None,
        bytes: tally.bytes,
        updated_at: mtime_ms(&md_path),
    })
}

/// Uploaded skills, name-sorted. Unreadable/malformed folders are skipped rather
/// than failing the whole listing.
fn list_uploaded_in(root: &Path) -> Vec<UserSkill> {
    let Ok(entries) = fs::read_dir(store_dir(root)) else {
        return Vec::new();
    };
    let mut out: Vec<UserSkill> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| read_uploaded_at(&e.path()).ok())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn list_for_harness(harness: Option<&str>) -> Vec<UserSkill> {
    list_in(&root(), &native_skills(harness))
}

/// The catalog a harness loads at startup: uploads plus its own native skills dirs, by
/// name and description. `None` when any of it can't be read, which is not a change.
pub fn fingerprint(harness: &str) -> Option<u64> {
    let roots = super::harness::chat_harness(harness)
        .map(|agent| agent.native_skill_roots())
        .unwrap_or_default();
    fingerprint_in(&root(), harness, &roots)
}

fn fingerprint_in(root: &Path, harness: &str, native_roots: &[PathBuf]) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let mut native = Vec::new();
    for dir in native_roots {
        let report = collect_mirrored(dir, harness, harness, false, 0, &mut native);
        if report.status == SkillRootStatus::Unreadable || report.partial {
            return None;
        }
    }
    native.sort_by(|a, b| (&a.name, &a.dir).cmp(&(&b.name, &b.dir)));
    let uploads = match fs::read_dir(store_dir(root)) {
        Ok(_) => list_uploaded_in(root),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return None,
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for skill in uploads {
        (skill.name, skill.description).hash(&mut hasher);
    }
    for skill in native {
        (skill.name, skill.description).hash(&mut hasher);
    }
    Some(hasher.finish())
}

/// Whether an agent started with skill catalog `started` should respawn for `current`.
pub fn changed(started: Option<u64>, current: Option<u64>) -> bool {
    current.is_some() && current != started
}

pub fn list_project_skills(repo: &Path, harness: Option<&str>) -> Vec<UserSkill> {
    let Some(dir) = harness
        .and_then(super::harness::chat_harness)
        .and_then(|agent| agent.session_skills_dir())
    else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(repo.join(dir)) else {
        return Vec::new();
    };
    let mut skills: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| read_project_at(&entry.path()).ok())
        .filter(|skill| !is_reserved(&skill.name))
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn read_project_at(dir: &Path) -> Result<UserSkill> {
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| is_valid_slug(name))
        .ok_or_else(|| anyhow!("invalid project skill name"))?;
    let md_path = dir.join("SKILL.md");
    let content = fs::read_to_string(&md_path)?;
    let fm = parse_frontmatter(&content)?;
    Ok(UserSkill {
        name,
        description: fm.description,
        origin: None,
        plugin: None,
        bytes: content.len() as u64,
        updated_at: mtime_ms(&md_path),
    })
}

fn native_skills(harness: Option<&str>) -> Vec<Mirrored> {
    let Some(harness) = harness else {
        return Vec::new();
    };
    available_mirrored(&root(), discover_mirrored().0, Some(harness))
}

pub fn list_uploaded() -> Vec<UserSkill> {
    list_uploaded_in(&root())
}

fn list_in(root: &Path, mirrored: &[Mirrored]) -> Vec<UserSkill> {
    catalog_in(root, mirrored, Vec::new()).0
}

fn catalog_in(
    root: &Path,
    mirrored: &[Mirrored],
    mut reports: Vec<SkillDiscovery>,
) -> (Vec<UserSkill>, Vec<SkillDiscovery>) {
    let mut out = list_uploaded_in(root);
    for m in mirrored {
        let reason = if root.join("excluded").join(&m.name).exists() {
            Some("excluded".to_string())
        } else {
            out.iter().find(|s| s.name == m.name).map(|winner| {
                format!(
                    "shadowed in Customize by {} with the same name",
                    winner.origin.as_deref().unwrap_or("an upload")
                )
            })
        };
        if let Some(report) = reports.get_mut(m.report) {
            if let Some(reason) = &reason {
                report.skip(&m.dir, reason);
            } else {
                report.accepted += 1;
            }
        }
        if reason.is_some() {
            continue;
        }
        let tally = tally_all(&m.dir);
        out.push(UserSkill {
            name: m.name.clone(),
            description: m.description.clone(),
            origin: Some(m.origin.clone()),
            plugin: m.plugin.then(|| m.origin.clone()),
            bytes: tally.bytes,
            updated_at: mtime_ms(&m.dir.join("SKILL.md")),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    for report in &mut reports {
        report.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    }
    (out, reports)
}

/// The folder each `/name` resolves to, uploads shadowing mirrored skills — the
/// same one-per-name resolution [`list_in`] shows.
fn source_dirs(root: &Path, mirrored: &[Mirrored]) -> Vec<(String, PathBuf)> {
    let mut out: Vec<_> = list_uploaded_in(root)
        .into_iter()
        .map(|skill| {
            let dir = store_dir(root).join(&skill.name);
            (skill.name, dir)
        })
        .collect();
    for skill in mirrored {
        if !out.iter().any(|(name, ..)| *name == skill.name) {
            out.push((skill.name.clone(), skill.dir.clone()));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The Markdown body of a skill's `SKILL.md`, for the composer hover preview.
pub fn content(name: &str, harness: Option<&str>, project_repo: Option<&Path>) -> Option<String> {
    let (name, selection) = parse_selection(name)?;
    let project_file = harness
        .and_then(super::harness::chat_harness)
        .and_then(|agent| agent.session_skills_dir())
        .and_then(|dir| project_repo.map(|repo| repo.join(dir).join(name).join("SKILL.md")));
    content_selected_in(
        &root(),
        &native_skills(harness),
        name,
        selection,
        project_file.as_deref(),
    )
}

fn content_selected_in(
    root: &Path,
    mirrored: &[Mirrored],
    name: &str,
    selection: SkillSelection,
    project_file: Option<&Path>,
) -> Option<String> {
    let file = if selection == SkillSelection::Project {
        project_file?.to_path_buf()
    } else {
        let (_, dir) = source_dirs(root, mirrored)
            .into_iter()
            .find(|(n, ..)| n == name)?;
        dir.join("SKILL.md")
    };
    let content = fs::read_to_string(file).ok()?;
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    let after_open = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))?;
    let end = after_open.find("\n---")?;
    Some(
        after_open[end + 4..]
            .trim_start_matches(['\r', '\n'])
            .to_string(),
    )
}

pub fn read_markdown(name: &str) -> Result<Option<String>> {
    read_markdown_in(&root(), name)
}

fn read_markdown_in(root: &Path, name: &str) -> Result<Option<String>> {
    if !is_valid_slug(name) {
        return Err(anyhow!("invalid skill name"));
    }
    let dir = store_dir(root).join(name);
    if !dir.is_dir() {
        return Ok(None);
    }
    let path = dir.join("SKILL.md");
    let content =
        fs::read_to_string(&path).map_err(|e| anyhow!("could not read {}: {e}", path.display()))?;
    Ok(Some(content))
}

pub fn update_markdown(name: &str, content: &str) -> Result<UserSkill> {
    update_markdown_in(&root(), name, content)
}

fn update_markdown_in(root: &Path, name: &str, content: &str) -> Result<UserSkill> {
    if !is_valid_slug(name) {
        return Err(anyhow!("invalid skill name"));
    }
    let dir = store_dir(root).join(name);
    if !dir.is_dir() {
        return Err(anyhow!("skill `{name}` not found"));
    }
    let md_path = dir.join("SKILL.md");
    let previous = fs::metadata(&md_path).map(|meta| meta.len()).unwrap_or(0);
    let tally = tally_all(&dir);
    if tally.files > MAX_FILES as u64 {
        return Err(anyhow!("the skill folder has too many files"));
    }
    let next_bytes = tally
        .bytes
        .saturating_sub(previous)
        .saturating_add(content.len() as u64);
    if next_bytes > MAX_TOTAL_BYTES {
        return Err(anyhow!(
            "the edited SKILL.md would make the skill folder larger than a skill folder may be"
        ));
    }
    let fm = parse_frontmatter(content)?;
    if fm.name != name {
        return Err(anyhow!(
            "the `name:` in SKILL.md must stay `{name}`; duplicate the skill to rename it"
        ));
    }
    // Replace the file atomically so a failed write leaves the saved version intact.
    super::git::atomic_write(&md_path, content.as_bytes())?;
    read_uploaded_at(&dir)
}

/// Remove uploads, or exclude discovered skills without touching their source.
pub fn delete(name: &str) -> Result<()> {
    let root = root();
    if !is_valid_slug(name) {
        return Err(anyhow!("invalid skill name"));
    }
    if store_dir(&root).join(name).exists() {
        return delete_in(&root, name);
    }
    if !available_mirrored(&root, discover_mirrored().0, None)
        .iter()
        .any(|skill| skill.name == name)
    {
        return Err(anyhow!("skill `{name}` not found"));
    }
    let excluded = root.join("excluded");
    fs::create_dir_all(&excluded)?;
    fs::write(excluded.join(name), b"")?;
    Ok(())
}

fn delete_in(root: &Path, name: &str) -> Result<()> {
    if !is_valid_slug(name) {
        return Err(anyhow!("invalid skill name"));
    }
    let dir = store_dir(root).join(name);
    if !dir.exists() {
        return Err(anyhow!("skill `{name}` not found"));
    }
    fs::remove_dir_all(&dir).map_err(|e| anyhow!("could not delete skill: {e}"))
}

// --- session wiring -----------------------------------------------------------

/// A manifest of the skill dirs [`write_into_session`] wrote last turn. It is
/// the record of what we own: only a dir named here may be replaced or pruned,
/// which keeps us off the built-in `orx-*` skills and off any `.claude/skills`
/// the project itself commits. It lives inside the (git-excluded) session skills
/// dir as a dotfile, so the harness never treats it as a skill — and the agent
/// can write to it, so every name read back out is re-validated.
const MANAGED_MANIFEST: &str = ".orx-user-skills";

/// Copy explicitly uploaded skill folders into the session worktree's native skills
/// dir, beside the built-in `orx-*` skills. Called fresh each turn from
/// `ensure_playbook`: a folder whose source changed is replaced, one that no
/// longer applies is pruned, and one we don't own is left alone — so a session's
/// skills track their sources with no drift and no collateral damage.
pub fn write_into_session(worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    write_into_session_in(&root(), worktree, skills_dir_rel)
}

fn write_into_session_in(root: &Path, worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    let base = worktree.join(skills_dir_rel);
    let previous = previously_managed(&base).unwrap_or_default();
    let mut managed: Vec<String> = Vec::new();
    for (name, src) in source_dirs(root, &[]) {
        let src_tally = tally_all(&src);
        let dest = base.join(&name);
        let current = dest_matches_source(&src, src_tally, &dest);
        if dest.exists() && !previous.contains(&name) {
            continue; // the project ships a skill by this name — it wins, untouched
        }
        if !current {
            if dest.exists() {
                let _ = fs::remove_dir_all(&dest);
            }
            // Replace, don't merge: a re-upload with fewer files, or an upload
            // shadowing a mirrored skill, must not keep stale siblings. A copy
            // that fails skips this turn rather than failing the session.
            if copy_dir_all(&src, &dest).is_err() {
                let _ = fs::remove_dir_all(&dest);
                continue;
            }
        }
        managed.push(name);
    }
    // Prune what we wrote before and no longer applies — never a path we didn't.
    for name in &previous {
        if !managed.contains(name) {
            let _ = fs::remove_dir_all(base.join(name));
        }
    }
    if base.exists() {
        let _ = fs::write(base.join(MANAGED_MANIFEST), managed.join("\n"));
    }
    Ok(())
}

/// The names we wrote last turn, or `None` when there is no manifest to read.
/// The manifest sits in the agent-writable worktree, so a name from it is
/// untrusted: `join` on an absolute or `..` path escapes `base`, and these names
/// are handed to `remove_dir_all`.
fn previously_managed(base: &Path) -> Option<Vec<String>> {
    let manifest = fs::read_to_string(base.join(MANAGED_MANIFEST)).ok()?;
    Some(
        manifest
            .lines()
            .filter(|name| is_valid_slug(name))
            .map(str::to_string)
            .collect(),
    )
}

/// Whether `dest` already holds this skill, so the turn can skip a full re-copy.
/// Timestamps are no witness — macOS's `fs::copy` carries the source's mtime
/// across and Linux's doesn't. Compare contents so supporting-file edits refresh.
fn dest_matches_source(src: &Path, src_tally: Tally, dest: &Path) -> bool {
    if !dest.is_dir() || tally_all(dest) != src_tally {
        return false;
    }
    let (Ok(from), Ok(to)) = (fs::read_dir(src), fs::read_dir(dest)) else {
        return false;
    };
    let entries = |dir: fs::ReadDir, source: bool| -> Option<Vec<fs::DirEntry>> {
        let mut entries = dir.collect::<std::io::Result<Vec<_>>>().ok()?;
        if source {
            entries.retain(|entry| entry.file_type().is_ok_and(|kind| !kind.is_symlink()));
        }
        entries.sort_by_key(std::fs::DirEntry::file_name);
        Some(entries)
    };
    let (Some(from), Some(to)) = (entries(from, true), entries(to, false)) else {
        return false;
    };
    from.len() == to.len()
        && from.iter().zip(to.iter()).all(|(a, b)| {
            if a.file_name() != b.file_name() {
                return false;
            }
            match (a.file_type(), b.file_type()) {
                (Ok(x), Ok(y)) if x.is_dir() && y.is_dir() => {
                    dest_matches_source(&a.path(), tally_all(&a.path()), &b.path())
                }
                (Ok(x), Ok(y)) if x.is_file() && y.is_file() => {
                    matches!((fs::read(a.path()), fs::read(b.path())), (Ok(x), Ok(y)) if x == y)
                }
                _ => false,
            }
        })
}

/// The tally of a folder we're about to mirror, or `None` when it blows the same
/// budget an upload has to fit — not something to copy into every session, every
/// turn.
fn within_budget(dir: &Path) -> Option<Tally> {
    tally(dir, MAX_FILES as u64, MAX_TOTAL_BYTES)
}

/// Reference the selected skill without injecting its body.
pub fn instructions(
    name: &str,
    harness: Option<&str>,
    worktree: Option<&Path>,
    project_repo: Option<&Path>,
) -> Option<String> {
    let (skill_name, selection) = parse_selection(name)?;
    let skills_dir = harness
        .and_then(super::harness::chat_harness)
        .and_then(|agent| agent.session_skills_dir());
    let session_file = skills_dir.and_then(|dir| {
        worktree.map(|worktree| worktree.join(dir).join(skill_name).join("SKILL.md"))
    });
    let project_file = skills_dir
        .and_then(|dir| project_repo.map(|repo| repo.join(dir).join(skill_name).join("SKILL.md")));
    instructions_selected_in(
        &root(),
        &native_skills(harness),
        skill_name,
        selection,
        session_file.as_deref(),
        project_file.as_deref(),
    )
}

fn instructions_selected_in(
    root: &Path,
    mirrored: &[Mirrored],
    name: &str,
    selection: SkillSelection,
    session_file: Option<&Path>,
    project_file: Option<&Path>,
) -> Option<String> {
    if selection == SkillSelection::Project {
        let file = match session_file {
            Some(file) => {
                let base = file.parent()?.parent()?;
                let owned = previously_managed(base)
                    .is_some_and(|names| names.iter().any(|managed| managed == name));
                let worktree = base.parent()?.parent()?;
                let tracked = file
                    .strip_prefix(worktree)
                    .ok()
                    .and_then(|path| path.to_str())
                    .is_some_and(|path| super::git::is_tracked(worktree, path));
                let matches_project = project_file.is_some_and(|project| {
                    fs::read(file)
                        .ok()
                        .zip(fs::read(project).ok())
                        .is_some_and(|(session, source)| session == source)
                });
                let personal_dir = source_dirs(root, mirrored)
                    .into_iter()
                    .find(|(skill_name, _)| skill_name == name)
                    .map(|(_, dir)| dir);
                if owned
                    || !file.exists()
                    || (personal_dir.is_some() && !tracked && !matches_project)
                {
                    return Some(format!(
                        "Project skill `{name}` is unavailable in this chat's worktree. Do not read or apply a different source."
                    ));
                }
                file
            }
            None => project_file.filter(|path| path.exists())?,
        };
        return Some(format!(
            "Use the project `{name}` skill at `{}`. Read that SKILL.md and follow it.",
            file.display()
        ));
    }
    source_dirs(root, mirrored)
        .into_iter()
        .find(|(n, ..)| n == name)
        .and_then(|(name, dir)| {
            if selection == SkillSelection::Personal {
                return Some(format!(
                    "Use the personal `{name}` skill at `{}`. Read that SKILL.md and follow it.",
                    dir.join("SKILL.md").display()
                ));
            }
            if let Some(project_file) = project_file.filter(|path| path.exists()) {
                return Some(format!(
                    "Source collision for `{name}`: a personal and a project skill at `{}` share this name. Stop and report the collision; do not read or apply either skill.",
                    project_file.display()
                ));
            }
            if dir == store_dir(root).join(&name) {
                let source_file = dir.join("SKILL.md");
                let selected = if let Some(session_file) = session_file {
                    let target = session_file.parent()?;
                    let base = target.parent()?;
                    let owned = previously_managed(base)
                        .is_some_and(|names| names.contains(&name));
                    let current = dest_matches_source(&dir, tally_all(&dir), target);
                    if target.exists() && !owned && !current {
                        return Some(format!(
                            "Source collision for `{name}`: an upload and a project skill at `{}` share this name. Stop and report the collision; do not read or apply either skill.",
                            session_file.display()
                        ));
                    }
                    if owned && current {
                        session_file
                    } else {
                        source_file.as_path()
                    }
                } else {
                    source_file.as_path()
                };
                return Some(format!(
                    "Use the uploaded `{name}` skill at `{}`. Read that SKILL.md and follow it.",
                    selected.display()
                ));
            }
            // Cursor's skill loader can ignore CURSOR_CONFIG_DIR even when its config respects it.
            if mirrored.iter().any(|skill| {
                skill.dir == dir && skill.harness == "cursor" && !skill.plugin
            }) {
                return Some(format!(
                    "Use the `{name}` skill at `{}`. Read that SKILL.md and follow it.",
                    dir.join("SKILL.md").display()
                ));
            }
            let native_name = mirrored
                .iter()
                .find(|skill| skill.dir == dir && skill.plugin)
                .map(|skill| format!("{}:{name}", skill.origin))
                .unwrap_or(name);
            Some(format!("Use the `{native_name}` skill."))
        })
}

// --- fs helpers ---------------------------------------------------------------

/// Copy a skill folder. Symlinks are skipped rather than followed: a mirrored
/// folder is often a symlinked checkout, and a link pointing back up its own
/// tree would never terminate.
pub(crate) fn copy_dir_all(src: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest).map_err(|e| anyhow!("could not create {}: {e}", dest.display()))?;
    for entry in fs::read_dir(src).map_err(|e| anyhow!("could not read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| anyhow!("could not read dir entry: {e}"))?;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let from = entry.path();
        let to = dest.join(entry.file_name());
        if kind.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| anyhow!("could not copy {}: {e}", from.display()))?;
        }
    }
    Ok(())
}

/// What a folder holds, cheaply enough to compute every turn: how many files,
/// how many bytes, and a digest folded over every (relative path, size) pair so
/// that a rename or a move inside the folder shows up even when the totals
/// don't. Summed, not sequenced, because `read_dir` order isn't stable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    files: u64,
    pub(crate) bytes: u64,
    digest: u64,
}

/// Walk `dir`, giving up (`None`) as soon as either cap is passed. Iterative and
/// symlink-skipping for the same reason as [`copy_dir_all`] — this walks
/// directories orx doesn't own.
pub(crate) fn tally(dir: &Path, max_files: u64, max_bytes: u64) -> Option<Tally> {
    use std::hash::{Hash, Hasher};

    let mut out = Tally::default();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            let len = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            out.files += 1;
            out.bytes += len;
            if out.files > max_files || out.bytes > max_bytes {
                return None;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            path.strip_prefix(dir).unwrap_or(&path).hash(&mut hasher);
            len.hash(&mut hasher);
            out.digest = out.digest.wrapping_add(hasher.finish());
        }
    }
    Some(out)
}

/// [`tally`] with no budget to blow, so it always answers.
pub(crate) fn tally_all(dir: &Path) -> Tally {
    tally(dir, u64::MAX, u64::MAX).unwrap_or_default()
}

pub(crate) fn dir_size(dir: &Path) -> u64 {
    tally_all(dir).bytes
}

pub(crate) fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        // Packaged skills use epoch + 1 second as a reproducible timestamp.
        .filter(|d| d.as_secs() > 1)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(crate) fn depth(path: &str) -> usize {
    path.matches('/').count()
}
