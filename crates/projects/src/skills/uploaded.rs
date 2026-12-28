use crate::git::Repo;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use system::error::{anyhow, Result};

const MAX_FILES: usize = 500;
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const MAX_NAME_LEN: usize = 64;
const MAX_DESCRIPTION_LEN: usize = 2048;

#[derive(Clone, Debug)]
pub struct UserSkill {
    pub name: String,
    pub description: String,
    pub origin: Option<String>,
    pub plugin: Option<String>,
    pub bytes: u64,
    pub updated_at: i64,
}

fn root() -> PathBuf {
    let root = system::paths::data_dir().join("user-skills");
    migrate_project_scoped(&root);
    root
}

pub(crate) fn store_dir(root: &Path) -> PathBuf {
    root.join("global")
}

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
            let _ = fs::remove_dir(project.path());
        }
    }
    let _ = fs::remove_dir(&projects);
}

pub(crate) struct Frontmatter {
    pub(crate) name: String,
    pub(crate) description: String,
}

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
    if description.chars().count() > MAX_DESCRIPTION_LEN {
        description = description.chars().take(MAX_DESCRIPTION_LEN).collect();
    }
    Ok(Frontmatter { name, description })
}

fn is_comment(line: &str) -> bool {
    line.starts_with('#')
}

fn top_level_key(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(char::is_whitespace) || is_comment(line) {
        return None;
    }
    let (key, rest) = line.split_once(':')?;
    let key = key.trim();
    (!key.is_empty() && !key.contains(char::is_whitespace)).then_some((key, rest))
}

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

fn is_block_indicator(value: &str, indicator: char) -> bool {
    value.starts_with(indicator)
        && value[indicator.len_utf8()..]
            .chars()
            .all(|c| c == '-' || c == '+' || c.is_ascii_digit())
}

fn parse_scalar(v: &str) -> String {
    if v.starts_with('"') {
        if let Ok(s) = serde_json::from_str::<String>(v) {
            return s;
        }
        if v.len() >= 2 && v.ends_with('"') {
            return v[1..v.len() - 1].replace("\\\"", "\"");
        }
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    v.to_string()
}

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
pub enum SkillSelection {
    Auto,
    Personal,
    Project,
}

pub fn parse_selection(token: &str) -> Option<(&str, SkillSelection)> {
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

fn is_reserved(name: &str) -> bool {
    name == "plan"
        || name.starts_with("orx-")
        || crate::skills::bundled::find(name).is_some()
        || crate::skills::catalog::CATALOG
            .iter()
            .any(|s| s.name == name)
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
        if basename(&name) == "SKILL.md"
            && skill_md
                .as_deref()
                .is_none_or(|existing| depth(&name) < depth(existing))
        {
            skill_md = Some(name.clone());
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
            continue;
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

struct Mirrored {
    origin: String,
    harness: agents::Harness,
    plugin: bool,
    report: usize,
    dir: PathBuf,
    name: String,
    description: String,
}

fn available_mirrored(
    root: &Path,
    skills: Vec<Mirrored>,
    harness: Option<&agents::Harness>,
) -> Vec<Mirrored> {
    skills
        .into_iter()
        .filter(|skill| !root.join("excluded").join(&skill.name).exists())
        .filter(|skill| harness.is_none_or(|harness| skill.harness == *harness))
        .collect()
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SkillDiscovery {
    agent: String,
    origin: String,
    path: String,
    status: SkillRootStatus,
    accepted: usize,
    skipped: Vec<SkippedSkill>,
    #[serde(skip)]
    partial: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum SkillRootStatus {
    Scanned,
    Missing,
    Unreadable,
}

#[derive(Serialize, schemars::JsonSchema)]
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

fn discover_mirrored() -> (Vec<Mirrored>, Vec<SkillDiscovery>) {
    let mut out = Vec::new();
    let mut reports = Vec::new();
    for harness in agents::all() {
        let skills = harness.skills();
        let roots = skills
            .roots
            .into_iter()
            .map(|dir| (harness.spec().name.to_string(), dir, false))
            .chain(
                (skills.plugins)()
                    .into_iter()
                    .map(|(plugin, dir)| (plugin, dir, true)),
            );
        let mut seen = HashSet::new();
        for (origin, dir, plugin) in roots {
            if !plugin
                && !seen.insert(system::paths::canonicalize(&dir).unwrap_or_else(|_| dir.clone()))
            {
                continue;
            }
            let mut report = collect_mirrored(
                &dir,
                &origin,
                &harness.spec().id,
                plugin,
                reports.len(),
                &mut out,
            );
            report.agent = harness.spec().name.to_string();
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
    harness: &agents::Harness,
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
    let named_by_dir =
        agents::agent(harness).is_some_and(|agent| agent.spec().caps.skill_name_from_dir);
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
        let fallback = named_by_dir.then_some(dir_name.as_str());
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
            harness: harness.clone(),
            plugin,
            report: report_index,
            dir: path,
            name: fm.name,
            description: fm.description,
        });
    }
    report
}

pub fn list() -> (Vec<UserSkill>, Vec<SkillDiscovery>) {
    let (skills, reports) = discover_mirrored();
    catalog_in(&root(), &skills, reports)
}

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

pub fn list_for_harness(harness: Option<&agents::Harness>) -> Vec<UserSkill> {
    list_in(&root(), &native_skills(harness))
}

pub fn fingerprint(harness: &agents::Harness) -> Option<u64> {
    let roots = agents::agent(harness)
        .map(|agent| agent.skills().roots)
        .unwrap_or_default();
    fingerprint_in(&root(), harness, &roots)
}

fn fingerprint_in(root: &Path, harness: &agents::Harness, native_roots: &[PathBuf]) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let mut native = Vec::new();
    for dir in native_roots {
        let report = collect_mirrored(dir, &harness.to_string(), harness, false, 0, &mut native);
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

pub fn list_project_skills(repo: &Path, harness: Option<&agents::Harness>) -> Vec<UserSkill> {
    let Some(dir) = harness
        .and_then(agents::agent)
        .map(|agent| agent.spec().session_skills_dir)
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

fn native_skills(harness: Option<&agents::Harness>) -> Vec<Mirrored> {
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

pub fn content(
    name: &str,
    harness: Option<&agents::Harness>,
    project_repo: Option<&Path>,
) -> Option<String> {
    let (name, selection) = parse_selection(name)?;
    let project_file = harness
        .and_then(agents::agent)
        .map(|agent| agent.spec().session_skills_dir)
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
    strip_frontmatter(&content).map(str::to_string)
}

pub fn strip_frontmatter(content: &str) -> Option<&str> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let after_open = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))?;
    let end = after_open.find("\n---")?;
    Some(after_open[end + 4..].trim_start_matches(['\r', '\n']))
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
    system::paths::atomic_write_with_mode(&md_path, content.as_bytes(), None)?;
    read_uploaded_at(&dir)
}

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

const MANAGED_MANIFEST: &str = ".orx-user-skills";

pub fn write_into_session(worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    write_into_session_in(&root(), worktree, skills_dir_rel)
}

fn write_into_session_in(root: &Path, worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    let base = worktree.join(skills_dir_rel);
    let previous = recorded_skills(&base, MANAGED_MANIFEST)?.unwrap_or_default();
    let mut managed: Vec<String> = Vec::new();
    for (name, src) in source_dirs(root, &[]) {
        let src_tally = tally_all(&src);
        let dest = base.join(&name);
        let current = dest_matches_source(&src, src_tally, &dest);
        if dest.exists() && !previous.contains(&name) {
            continue;
        }
        if !current {
            if dest.exists() {
                let _ = fs::remove_dir_all(&dest);
            }
            if copy_dir_all(&src, &dest).is_err() {
                let _ = fs::remove_dir_all(&dest);
                continue;
            }
        }
        managed.push(name);
    }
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

fn previously_managed(base: &Path) -> Option<Vec<String>> {
    recorded_skills(base, MANAGED_MANIFEST).ok().flatten()
}

/// The names we wrote last turn, or `None` when there is no manifest to read.
/// The manifest sits in the agent-writable worktree, so a name from it is
/// untrusted: `join` on an absolute or `..` path escapes `base`, and these names
/// are handed to `remove_dir_all`.
pub(crate) fn recorded_skills(base: &Path, manifest: &str) -> Result<Option<Vec<String>>> {
    let manifest = base.join(manifest);
    let recorded = match fs::read_to_string(&manifest) {
        Ok(recorded) => recorded,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(anyhow!("Could not read {}: {error}", manifest.display())),
    };
    let mut names = Vec::new();
    for name in recorded.lines() {
        if is_valid_slug(name) {
            names.push(name.to_string());
        }
    }
    Ok(Some(names))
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

fn within_budget(dir: &Path) -> Option<Tally> {
    tally(dir, MAX_FILES as u64, MAX_TOTAL_BYTES)
}

pub fn instructions(
    name: &str,
    harness: Option<&agents::Harness>,
    worktree: Option<&Path>,
    project_repo: Option<&Path>,
) -> Option<String> {
    let (skill_name, selection) = parse_selection(name)?;
    let skills_dir = harness
        .and_then(agents::agent)
        .map(|agent| agent.spec().session_skills_dir);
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
                let unavailable = || {
                    Some(format!(
                        "Project skill `{name}` is unavailable in this chat's worktree. Do not read or apply a different source."
                    ))
                };
                if owned || !file.exists() {
                    return unavailable();
                }
                if personal_dir.is_some() && !matches_project {
                    let Some(path) = file
                        .strip_prefix(worktree)
                        .ok()
                        .and_then(|path| path.to_str())
                    else {
                        return unavailable();
                    };
                    match Repo::open(worktree).is_tracked(path) {
                        Ok(true) => {}
                        Ok(false) => return unavailable(),
                        Err(error) => {
                            return Some(format!(
                                "Could not check whether project skill `{name}` is tracked in `{}`: {error}. Do not read or apply a different source.",
                                worktree.display()
                            ))
                        }
                    }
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
                skill.dir == dir
                    && !skill.plugin
                    && agents::agent(&skill.harness)
                        .is_some_and(|agent| agent.spec().caps.skills_ignore_config_dir)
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    files: u64,
    pub(crate) bytes: u64,
    digest: u64,
}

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
