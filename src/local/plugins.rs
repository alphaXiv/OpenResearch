//! Unified OpenResearch plugin bundles (`data_dir()/plugins/`).
//!
//! A plugin packages agent capabilities (`skills/`, `rules/`, `.mcp.json`,
//! `templates/`) together with sandboxed dashboard UI extensions (`viewers/`)
//! behind a single `plugin.json` manifest and an atomic enable/disable switch.
//!
//! Four manifest locations are recognized so existing OpenResearch, Codex,
//! Claude Code, and Antigravity plugin folders or repositories install with
//! zero edits:
//! 1. `.openresearch-plugin/plugin.json`
//! 2. `plugin.json`
//! 3. `.codex-plugin/plugin.json`
//! 4. `.claude-plugin/plugin.json`

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{anyhow, Context as _, Result};

const MAX_FILES: usize = 600;
const MAX_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
const MAX_ID_LEN: usize = 64;

const TOGGLE_NOTES_MANIFEST: &str = include_str!("../../plugins/toggle-notes/plugin.json");
const TOGGLE_NOTES_RULE: &str = include_str!("../../plugins/toggle-notes/rules/AGENTS.md");
const TOGGLE_NOTES_SKILL: &str =
    include_str!("../../plugins/toggle-notes/skills/toggle-notes/SKILL.md");
const TOGGLE_NOTES_VIEWER: &str =
    include_str!("../../plugins/toggle-notes/viewers/toggle-notes.html");

struct BundledFile {
    rel_path: &'static str,
    content: &'static str,
}

struct BundledPlugin {
    id: &'static str,
    files: &'static [BundledFile],
}

const BUNDLED_PLUGINS: &[BundledPlugin] = &[BundledPlugin {
    id: "toggle-notes",
    files: &[
        BundledFile {
            rel_path: "plugin.json",
            content: TOGGLE_NOTES_MANIFEST,
        },
        BundledFile {
            rel_path: "rules/AGENTS.md",
            content: TOGGLE_NOTES_RULE,
        },
        BundledFile {
            rel_path: "skills/toggle-notes/SKILL.md",
            content: TOGGLE_NOTES_SKILL,
        },
        BundledFile {
            rel_path: "viewers/toggle-notes.html",
            content: TOGGLE_NOTES_VIEWER,
        },
    ],
}];

const MANIFEST_CANDIDATES: &[&str] = &[
    ".openresearch-plugin/plugin.json",
    "plugin.json",
    ".codex-plugin/plugin.json",
    ".claude-plugin/plugin.json",
];

const SESSION_SKILLS_MANIFEST: &str = ".orx-plugin-skills";
const SESSION_TEMPLATES_MANIFEST: &str = ".orx-plugin-templates";
const SOURCE_META_FILE: &str = ".orx-plugin-source.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewer {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    #[serde(skip_serializing)]
    pub entry: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub description: String,
    pub enabled: bool,
    pub builtin: bool,
    pub source: String,
    pub skills: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub rules_count: usize,
    pub templates: Vec<String>,
    pub suggested_prompts: Vec<String>,
    pub viewers: Vec<PluginViewer>,
    pub bytes: u64,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
pub struct PluginMcpServer {
    pub key: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct PluginSkill {
    pub plugin_id: String,
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawInterface {
    display_name: Option<String>,
    short_description: Option<String>,
    default_prompt: Option<Value>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawViewer {
    id: Option<String>,
    name: Option<String>,
    #[serde(default)]
    extensions: Vec<String>,
    entry: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawManifest {
    name: Option<String>,
    display_name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    skills: Option<Value>,
    rules: Option<Value>,
    templates: Option<Value>,
    mcp_servers: Option<Value>,
    #[serde(default)]
    suggested_prompts: Vec<String>,
    #[serde(default)]
    viewers: Vec<RawViewer>,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    interface: Option<RawInterface>,
}

#[derive(Serialize, Deserialize, Default)]
struct SourceMeta {
    source: String,
}

fn root() -> PathBuf {
    let dir = crate::store::data_dir().join("plugins");
    ensure_bundled_in(&dir);
    dir
}

fn builtin_dir(root: &Path) -> PathBuf {
    root.join("builtin")
}

fn installed_dir(root: &Path) -> PathBuf {
    root.join("installed")
}

fn disabled_file(root: &Path) -> PathBuf {
    root.join("disabled.json")
}

fn ensure_bundled_in(root: &Path) {
    let base = builtin_dir(root);
    for plugin in BUNDLED_PLUGINS {
        let plugin_root = base.join(plugin.id);
        for file in plugin.files {
            let target = plugin_root.join(file.rel_path);
            let unchanged = fs::read_to_string(&target)
                .map(|existing| existing == file.content)
                .unwrap_or(false);
            if unchanged {
                continue;
            }
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = super::git::atomic_write(&target, file.content.as_bytes());
        }
    }
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(MAX_ID_LEN);
    out.trim_matches('-').to_string()
}

/// Strip `//` and `/* ... */` comments plus trailing commas outside string
/// literals so JSONC manifests (used by Antigravity and handwritten configs)
/// parse cleanly with `serde_json`.
fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if in_str {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            if ch == '\\' && i + 1 < bytes.len() {
                i += 1;
                let next = input[i..].chars().next().unwrap();
                out.push(next);
                i += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_str = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    // Remove trailing commas before `}` or `]` outside strings.
    let cleaned_bytes = out.as_bytes();
    let mut final_out = String::with_capacity(out.len());
    let mut j = 0;
    let mut str_mode = false;
    while j < cleaned_bytes.len() {
        let ch = out[j..].chars().next().unwrap();
        if str_mode {
            final_out.push(ch);
            if ch == '\\' && j + 1 < cleaned_bytes.len() {
                j += 1;
                let next = out[j..].chars().next().unwrap();
                final_out.push(next);
                j += next.len_utf8();
                continue;
            }
            if ch == '"' {
                str_mode = false;
            }
            j += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            str_mode = true;
            final_out.push(ch);
            j += 1;
            continue;
        }
        if ch == ',' {
            let mut k = j + 1;
            while k < cleaned_bytes.len() && cleaned_bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < cleaned_bytes.len() && matches!(cleaned_bytes[k], b'}' | b']') {
                j += 1;
                continue;
            }
        }
        final_out.push(ch);
        j += ch.len_utf8();
    }
    final_out
}

fn read_disabled_set(root: &Path) -> BTreeSet<String> {
    let Ok(raw) = fs::read_to_string(disabled_file(root)) else {
        return BTreeSet::new();
    };
    serde_json::from_str::<Vec<String>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn write_disabled_set(root: &Path, disabled: &BTreeSet<String>) -> Result<()> {
    fs::create_dir_all(root).with_context(|| format!("Could not create {}", root.display()))?;
    let list: Vec<&String> = disabled.iter().collect();
    let encoded = serde_json::to_vec_pretty(&list)?;
    super::git::atomic_write(&disabled_file(root), &encoded)
}

fn read_manifest(dir: &Path) -> Result<(RawManifest, PathBuf)> {
    for rel in MANIFEST_CANDIDATES {
        let path = dir.join(rel);
        if path.is_file() {
            let text = fs::read_to_string(&path)
                .with_context(|| format!("Could not read {}", path.display()))?;
            let cleaned = strip_jsonc(&text);
            let manifest: RawManifest = serde_json::from_str(&cleaned)
                .with_context(|| format!("Invalid plugin manifest at {}", path.display()))?;
            return Ok((manifest, path));
        }
    }
    Err(anyhow!(
        "No plugin manifest found in {} (expected plugin.json, .openresearch-plugin/plugin.json, .codex-plugin/plugin.json, or .claude-plugin/plugin.json)",
        dir.display()
    ))
}

fn is_safe_rel(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn resolve_inside(base: &Path, rel: &str) -> Option<PathBuf> {
    let trimmed = rel.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        return Some(base.to_path_buf());
    }
    if !is_safe_rel(trimmed) {
        return None;
    }
    let root_canon = base.canonicalize().ok()?;
    let target_canon = base.join(trimmed).canonicalize().ok()?;
    target_canon
        .starts_with(&root_canon)
        .then_some(target_canon)
}

fn path_list(spec: Option<&Value>, default_dir: &str) -> Vec<String> {
    match spec {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => vec![default_dir.to_string()],
        _ => Vec::new(),
    }
}

fn parse_skill_frontmatter(content: &str, fallback_name: &str) -> Option<(String, String)> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let after = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))?;
    let end = after.find("\n---")?;
    let block = &after[..end];
    let mut name = None;
    let mut desc = None;
    for line in block.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("name:") {
            let v = rest.trim().trim_matches(['"', '\'']);
            if !v.is_empty() {
                name = Some(v.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("description:") {
            let raw = rest.trim();
            let v = serde_json::from_str::<String>(raw)
                .unwrap_or_else(|_| raw.trim_matches(['"', '\'']).to_string());
            if !v.is_empty() {
                desc = Some(v);
            }
        }
    }
    let final_name = slugify(name.as_deref().unwrap_or(fallback_name));
    if !is_valid_id(&final_name) || final_name == "orx" || final_name.starts_with("orx-") {
        return None;
    }
    Some((
        final_name,
        desc.unwrap_or_else(|| "Plugin skill".to_string()),
    ))
}

fn collect_plugin_skills(plugin_id: &str, dir: &Path, manifest: &RawManifest) -> Vec<PluginSkill> {
    let mut skills = Vec::new();
    let mut seen = BTreeSet::new();
    for spec in path_list(manifest.skills.as_ref(), "skills") {
        let Some(resolved) = resolve_inside(dir, &spec) else {
            continue;
        };
        if resolved.join("SKILL.md").is_file() {
            let fallback = resolved
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Ok(text) = fs::read_to_string(resolved.join("SKILL.md")) {
                if let Some((name, description)) = parse_skill_frontmatter(&text, &fallback) {
                    if seen.insert(name.clone()) {
                        skills.push(PluginSkill {
                            plugin_id: plugin_id.to_string(),
                            name,
                            description,
                            dir: resolved,
                        });
                    }
                }
            }
            continue;
        }
        let Ok(entries) = fs::read_dir(&resolved) else {
            continue;
        };
        for entry in entries.flatten() {
            let sub = entry.path();
            if !sub.is_dir() || !sub.join("SKILL.md").is_file() {
                continue;
            }
            let fallback = entry.file_name().to_string_lossy().into_owned();
            if let Ok(text) = fs::read_to_string(sub.join("SKILL.md")) {
                if let Some((name, description)) = parse_skill_frontmatter(&text, &fallback) {
                    if seen.insert(name.clone()) {
                        skills.push(PluginSkill {
                            plugin_id: plugin_id.to_string(),
                            name,
                            description,
                            dir: sub,
                        });
                    }
                }
            }
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn collect_plugin_rules(dir: &Path, manifest: &RawManifest) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for spec in path_list(manifest.rules.as_ref(), "rules") {
        let Some(resolved) = resolve_inside(dir, &spec) else {
            continue;
        };
        if resolved.is_file() {
            files.push(resolved);
            continue;
        }
        let Ok(entries) = fs::read_dir(&resolved) else {
            continue;
        };
        let mut local: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            })
            .collect();
        local.sort();
        files.extend(local);
    }
    files
}

fn collect_plugin_templates(dir: &Path, manifest: &RawManifest) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for spec in path_list(manifest.templates.as_ref(), "templates") {
        let Some(resolved) = resolve_inside(dir, &spec) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(&resolved) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = slugify(&entry.file_name().to_string_lossy());
                if is_valid_id(&name) {
                    out.push((name, path));
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
            {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let name = slugify(&stem);
                if is_valid_id(&name) {
                    out.push((name, path));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn sanitize_mcp_part(raw: &str) -> String {
    let mut s = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            s.push(ch);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    s.trim_matches('_').to_string()
}

fn parse_mcp_object(plugin_id: &str, map: &serde_json::Map<String, Value>) -> Vec<PluginMcpServer> {
    let table = map
        .get("mcpServers")
        .and_then(Value::as_object)
        .unwrap_or(map);
    let mut out = Vec::new();
    for (raw_name, cfg) in table {
        let Some(obj) = cfg.as_object() else { continue };
        if obj.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let command = obj
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(command) = command else { continue };
        let args = obj
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut env = BTreeMap::new();
        if let Some(env_obj) = obj.get("env").and_then(Value::as_object) {
            for (k, v) in env_obj {
                if let Some(val) = v.as_str() {
                    env.insert(k.clone(), val.to_string());
                }
            }
        }
        let clean_name = sanitize_mcp_part(raw_name);
        if clean_name.is_empty() {
            continue;
        }
        let key = format!("{}__{}", sanitize_mcp_part(plugin_id), clean_name);
        out.push(PluginMcpServer {
            key,
            command: command.to_string(),
            args,
            env,
        });
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

fn collect_plugin_mcp(plugin_id: &str, dir: &Path, manifest: &RawManifest) -> Vec<PluginMcpServer> {
    match &manifest.mcp_servers {
        Some(Value::Object(map)) => return parse_mcp_object(plugin_id, map),
        Some(Value::String(rel)) => {
            if let Some(path) = resolve_inside(dir, rel) {
                if let Ok(text) = fs::read_to_string(path) {
                    if let Ok(Value::Object(map)) = serde_json::from_str(&strip_jsonc(&text)) {
                        return parse_mcp_object(plugin_id, &map);
                    }
                }
            }
            return Vec::new();
        }
        _ => {}
    }
    for candidate in [".mcp.json", "mcp_config.json"] {
        if let Some(path) = resolve_inside(dir, candidate) {
            if path.is_file() {
                if let Ok(text) = fs::read_to_string(path) {
                    if let Ok(Value::Object(map)) = serde_json::from_str(&strip_jsonc(&text)) {
                        return parse_mcp_object(plugin_id, &map);
                    }
                }
            }
        }
    }
    Vec::new()
}

fn normalize_extension(ext: &str) -> Option<String> {
    let trimmed = ext.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    let with_dot = if trimmed.starts_with('.') {
        trimmed
    } else {
        format!(".{trimmed}")
    };
    (with_dot.len() > 1
        && with_dot.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-' || b == b'_'
        }))
    .then_some(with_dot)
}

fn collect_plugin_viewers(dir: &Path, manifest: &RawManifest) -> Vec<PluginViewer> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in &manifest.viewers {
        let Some(entry) = raw.entry.as_deref() else {
            continue;
        };
        let Some(resolved) = resolve_inside(dir, entry) else {
            continue;
        };
        if !resolved.is_file() {
            continue;
        }
        let fallback_id = Path::new(entry)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "viewer".to_string());
        let id = slugify(raw.id.as_deref().unwrap_or(&fallback_id));
        if !is_valid_id(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let extensions: Vec<String> = raw
            .extensions
            .iter()
            .filter_map(|e| normalize_extension(e))
            .collect();
        if extensions.is_empty() {
            continue;
        }
        let name = raw
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_string();
        out.push(PluginViewer {
            id,
            name,
            extensions,
            entry: entry.to_string(),
        });
    }
    out
}

fn dir_tally(dir: &Path) -> (usize, u64, i64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut newest = 0i64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name() == SOURCE_META_FILE {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
                if let Ok(modified) = meta.modified() {
                    if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                        newest = newest.max(dur.as_millis() as i64);
                    }
                }
            }
        }
    }
    (files, bytes, newest)
}

struct LoadedPlugin {
    summary: PluginSummary,
    dir: PathBuf,
    skills: Vec<PluginSkill>,
    rules: Vec<PathBuf>,
    templates: Vec<(String, PathBuf)>,
    mcp: Vec<PluginMcpServer>,
}

fn load_plugin_at(
    id: &str,
    dir: &Path,
    builtin: bool,
    disabled_set: &BTreeSet<String>,
) -> Result<LoadedPlugin> {
    let (manifest, _) = read_manifest(dir)?;
    let name = manifest
        .name
        .as_deref()
        .map(slugify)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| id.to_string());
    let display_name = manifest
        .display_name
        .clone()
        .or_else(|| manifest.interface.as_ref()?.display_name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| name.clone());
    let description = manifest
        .description
        .clone()
        .or_else(|| manifest.interface.as_ref()?.short_description.clone())
        .unwrap_or_default();

    let mut prompts: Vec<String> = manifest
        .suggested_prompts
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(3)
        .collect();
    if prompts.is_empty() {
        if let Some(default_prompt) = manifest
            .interface
            .as_ref()
            .and_then(|i| i.default_prompt.as_ref())
        {
            match default_prompt {
                Value::String(s) if !s.trim().is_empty() => prompts.push(s.trim().to_string()),
                Value::Array(arr) => {
                    prompts.extend(
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .take(3)
                            .map(str::to_string),
                    );
                }
                _ => {}
            }
        }
    }

    let enabled = if disabled_set.contains(id) {
        false
    } else if disabled_set.contains(&format!("+{id}")) {
        true
    } else {
        !manifest.disabled
    };

    let source = if builtin {
        "builtin".to_string()
    } else {
        fs::read_to_string(dir.join(SOURCE_META_FILE))
            .ok()
            .and_then(|s| serde_json::from_str::<SourceMeta>(&s).ok())
            .map(|m| m.source)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "local".to_string())
    };

    let skills = collect_plugin_skills(id, dir, &manifest);
    let rules = collect_plugin_rules(dir, &manifest);
    let templates = collect_plugin_templates(dir, &manifest);
    let mcp = collect_plugin_mcp(id, dir, &manifest);
    let viewers = collect_plugin_viewers(dir, &manifest);
    let (_, bytes, updated_at) = dir_tally(dir);

    let summary = PluginSummary {
        id: id.to_string(),
        name,
        display_name,
        version: manifest.version.filter(|v| !v.trim().is_empty()),
        description,
        enabled,
        builtin,
        source,
        skills: skills.iter().map(|s| s.name.clone()).collect(),
        mcp_servers: mcp.iter().map(|m| m.key.clone()).collect(),
        rules_count: rules.len(),
        templates: templates.iter().map(|(t, _)| t.clone()).collect(),
        suggested_prompts: prompts,
        viewers,
        bytes,
        updated_at,
    };

    Ok(LoadedPlugin {
        summary,
        dir: dir.to_path_buf(),
        skills,
        rules,
        templates,
        mcp,
    })
}

fn load_all_in(root: &Path) -> Vec<LoadedPlugin> {
    let disabled_set = read_disabled_set(root);
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    for bundled in BUNDLED_PLUGINS {
        let dir = builtin_dir(root).join(bundled.id);
        if let Ok(loaded) = load_plugin_at(bundled.id, &dir, true, &disabled_set) {
            seen.insert(bundled.id.to_string());
            out.push(loaded);
        }
    }

    if let Ok(entries) = fs::read_dir(installed_dir(root)) {
        let mut dirs: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let id = e.file_name().to_string_lossy().into_owned();
                is_valid_id(&id).then_some((id, e.path()))
            })
            .collect();
        dirs.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, dir) in dirs {
            if seen.contains(&id) {
                continue;
            }
            if let Ok(loaded) = load_plugin_at(&id, &dir, false, &disabled_set) {
                seen.insert(id);
                out.push(loaded);
            }
        }
    }
    out
}

pub fn list() -> Vec<PluginSummary> {
    load_all_in(&root())
        .into_iter()
        .map(|p| p.summary)
        .collect()
}

pub fn set_enabled(id: &str, enabled: bool) -> Result<PluginSummary> {
    set_enabled_in(&root(), id, enabled)
}

fn set_enabled_in(root: &Path, id: &str, enabled: bool) -> Result<PluginSummary> {
    if !is_valid_id(id) {
        return Err(anyhow!("Invalid plugin id: {id}"));
    }
    let all = load_all_in(root);
    if !all.iter().any(|p| p.summary.id == id) {
        return Err(anyhow!("Plugin `{id}` was not found"));
    }
    let mut disabled = read_disabled_set(root);
    if enabled {
        disabled.remove(id);
        disabled.insert(format!("+{id}"));
    } else {
        disabled.remove(&format!("+{id}"));
        disabled.insert(id.to_string());
    }
    write_disabled_set(root, &disabled)?;
    load_all_in(root)
        .into_iter()
        .find(|p| p.summary.id == id)
        .map(|p| p.summary)
        .ok_or_else(|| anyhow!("Plugin `{id}` was not found"))
}

pub fn remove(id: &str) -> Result<()> {
    remove_in(&root(), id)
}

fn remove_in(root: &Path, id: &str) -> Result<()> {
    if !is_valid_id(id) {
        return Err(anyhow!("Invalid plugin id: {id}"));
    }
    if BUNDLED_PLUGINS.iter().any(|b| b.id == id) {
        return Err(anyhow!(
            "Built-in plugin `{id}` ships with OpenResearch; disable it instead of removing it."
        ));
    }
    let target = installed_dir(root).join(id);
    if !target.exists() {
        return Err(anyhow!("Plugin `{id}` was not found"));
    }
    fs::remove_dir_all(&target)
        .with_context(|| format!("Could not remove plugin at {}", target.display()))?;
    let mut disabled = read_disabled_set(root);
    disabled.remove(id);
    disabled.remove(&format!("+{id}"));
    let _ = write_disabled_set(root, &disabled);
    Ok(())
}

pub fn viewer_html(plugin_id: &str, viewer_id: &str) -> Result<Option<(PluginViewer, String)>> {
    viewer_html_in(&root(), plugin_id, viewer_id)
}

fn viewer_html_in(
    root: &Path,
    plugin_id: &str,
    viewer_id: &str,
) -> Result<Option<(PluginViewer, String)>> {
    if !is_valid_id(plugin_id) || !is_valid_id(viewer_id) {
        return Ok(None);
    }
    let Some(plugin) = load_all_in(root)
        .into_iter()
        .find(|p| p.summary.id == plugin_id && p.summary.enabled)
    else {
        return Ok(None);
    };
    let Some(viewer) = plugin
        .summary
        .viewers
        .into_iter()
        .find(|v| v.id == viewer_id)
    else {
        return Ok(None);
    };
    let Some(entry_path) = resolve_inside(&plugin.dir, &viewer.entry) else {
        return Ok(None);
    };
    let html = fs::read_to_string(&entry_path)
        .with_context(|| format!("Could not read viewer {}", entry_path.display()))?;
    Ok(Some((viewer, html)))
}

fn should_skip_entry(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "target" | "__MACOSX" | ".DS_Store" | SOURCE_META_FILE
    )
}

fn copy_plugin_tree(src: &Path, dst: &Path) -> Result<(usize, u64)> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
    while let Some((cur_src, cur_dst)) = stack.pop() {
        fs::create_dir_all(&cur_dst)
            .with_context(|| format!("Could not create {}", cur_dst.display()))?;
        for entry in fs::read_dir(&cur_src)
            .with_context(|| format!("Could not read {}", cur_src.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if should_skip_entry(&name) {
                continue;
            }
            let meta = entry.metadata()?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let target = cur_dst.join(&name);
            if meta.is_dir() {
                stack.push((entry.path(), target));
            } else if meta.is_file() {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
                if files > MAX_FILES || bytes > MAX_TOTAL_BYTES {
                    return Err(anyhow!(
                        "Plugin exceeds the maximum size limit ({MAX_FILES} files / 25 MiB)"
                    ));
                }
                fs::copy(entry.path(), &target)
                    .with_context(|| format!("Could not copy {}", entry.path().display()))?;
            }
        }
    }
    Ok((files, bytes))
}

fn commit_staged_plugin(
    root: &Path,
    staged: &Path,
    fallback_name: &str,
    source_label: &str,
) -> Result<(PluginSummary, bool)> {
    let (manifest, _) = read_manifest(staged)?;
    let id = manifest
        .name
        .as_deref()
        .map(slugify)
        .filter(|s| is_valid_id(s))
        .unwrap_or_else(|| slugify(fallback_name));
    if !is_valid_id(&id) {
        return Err(anyhow!(
            "Could not derive a valid plugin id from `{fallback_name}`; set `\"name\": \"my-plugin\"` in plugin.json"
        ));
    }
    if BUNDLED_PLUGINS.iter().any(|b| b.id == id) {
        return Err(anyhow!(
            "Plugin id `{id}` is reserved by a built-in OpenResearch plugin"
        ));
    }
    let meta = SourceMeta {
        source: source_label.to_string(),
    };
    fs::write(staged.join(SOURCE_META_FILE), serde_json::to_vec(&meta)?)?;

    let dest_parent = installed_dir(root);
    fs::create_dir_all(&dest_parent)?;
    let dest = dest_parent.join(&id);
    let replaced = dest.exists();
    if replaced {
        fs::remove_dir_all(&dest)
            .with_context(|| format!("Could not replace existing plugin at {}", dest.display()))?;
    }
    if fs::rename(staged, &dest).is_err() {
        copy_plugin_tree(staged, &dest)?;
    }

    let mut disabled = read_disabled_set(root);
    disabled.remove(&id);
    disabled.insert(format!("+{id}"));
    write_disabled_set(root, &disabled)?;

    let loaded = load_plugin_at(&id, &dest, false, &disabled)?;
    Ok((loaded.summary, replaced))
}

pub fn install_zip(filename: &str, bytes: &[u8]) -> Result<(PluginSummary, bool)> {
    install_zip_in(&root(), filename, bytes)
}

fn install_zip_in(root: &Path, filename: &str, bytes: &[u8]) -> Result<(PluginSummary, bool)> {
    if bytes.len() as u64 > MAX_TOTAL_BYTES {
        return Err(anyhow!("Plugin archive is larger than 25 MiB"));
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .with_context(|| format!("Could not read ZIP archive `{filename}`"))?;
    let mut extracted: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut total_bytes = 0u64;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx)?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().replace('\\', "/");
        if raw_name.starts_with("__MACOSX/")
            || raw_name.ends_with("/.DS_Store")
            || raw_name == ".DS_Store"
        {
            continue;
        }
        if !is_safe_rel(&raw_name) {
            return Err(anyhow!("Unsafe path `{raw_name}` in plugin archive"));
        }
        let rel = PathBuf::from(&raw_name);
        if rel
            .components()
            .any(|c| matches!(c, Component::Normal(n) if should_skip_entry(&n.to_string_lossy())))
        {
            continue;
        }
        if extracted.len() >= MAX_FILES {
            return Err(anyhow!("Plugin archive has more than {MAX_FILES} files"));
        }
        let mut buf = Vec::new();
        entry
            .by_ref()
            .take(MAX_TOTAL_BYTES - total_bytes + 1)
            .read_to_end(&mut buf)?;
        total_bytes = total_bytes.saturating_add(buf.len() as u64);
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(anyhow!("Extracted plugin archive exceeds 25 MiB"));
        }
        extracted.push((rel, buf));
    }
    if extracted.is_empty() {
        return Err(anyhow!("Plugin archive `{filename}` is empty"));
    }

    // Strip a single top-level wrapper folder when the archive came from `git archive` / GitHub ZIP.
    let has_root_manifest = extracted
        .iter()
        .any(|(p, _)| MANIFEST_CANDIDATES.iter().any(|m| p == Path::new(m)));
    if !has_root_manifest {
        let first_segments: BTreeSet<_> = extracted
            .iter()
            .filter_map(|(p, _)| p.components().next())
            .collect();
        if first_segments.len() == 1 {
            extracted = extracted
                .into_iter()
                .filter_map(|(p, b)| {
                    let mut comps = p.components();
                    comps.next()?;
                    let rest: PathBuf = comps.collect();
                    (!rest.as_os_str().is_empty()).then_some((rest, b))
                })
                .collect();
        }
    }

    let staging = super::git::TemporaryDirectory::new("orx-plugin-zip")?;
    for (rel, body) in extracted {
        let target = staging.path().join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, body)?;
    }

    let stem = Path::new(filename)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "plugin".to_string());
    commit_staged_plugin(root, staging.path(), &stem, filename)
}

fn parse_git_source(source: &str) -> Option<(String, Option<String>, String)> {
    let trimmed = source.trim();
    let (repo_part, subdir) = match trimmed.split_once('#') {
        Some((r, s)) if !s.trim().is_empty() => {
            (r.trim(), Some(s.trim().trim_matches('/').to_string()))
        }
        _ => (trimmed, None),
    };
    if repo_part.starts_with("https://") || repo_part.starts_with("git@") {
        let tail = repo_part
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .rsplit('/')
            .next()
            .unwrap_or("plugin")
            .to_string();
        return Some((repo_part.to_string(), subdir, tail));
    }
    let mut slash = repo_part.split('/');
    let owner = slash.next()?;
    let repo = slash.next()?;
    if slash.next().is_none()
        && !owner.is_empty()
        && !repo.is_empty()
        && !owner.starts_with('.')
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Some((
            format!("https://github.com/{owner}/{repo}.git"),
            subdir,
            repo.to_string(),
        ));
    }
    None
}

pub fn install_source(source: &str) -> Result<(PluginSummary, bool)> {
    install_source_in(&root(), source)
}

fn install_source_in(root: &Path, source: &str) -> Result<(PluginSummary, bool)> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err(anyhow!(
            "Provide a local plugin folder, a .zip archive, or a GitHub owner/repo"
        ));
    }
    let local_path = Path::new(trimmed);
    if local_path.exists() {
        if local_path.is_file()
            && local_path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            let bytes = fs::read(local_path)
                .with_context(|| format!("Could not read {}", local_path.display()))?;
            let filename = local_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "plugin.zip".to_string());
            return install_zip_in(root, &filename, &bytes);
        }
        if local_path.is_dir() {
            let staging = super::git::TemporaryDirectory::new("orx-plugin-dir")?;
            copy_plugin_tree(local_path, staging.path())?;
            let fallback = local_path
                .canonicalize()
                .ok()
                .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "plugin".to_string());
            return commit_staged_plugin(root, staging.path(), &fallback, trimmed);
        }
    }

    if let Some((git_url, subdir, fallback_name)) = parse_git_source(trimmed) {
        let clone_dir = super::git::TemporaryDirectory::new("orx-plugin-git")?;
        let repo_dir = clone_dir.path().join("repo");
        let output = crate::process::command("git")
            .args([
                "clone",
                "--depth",
                "1",
                &git_url,
                &repo_dir.to_string_lossy(),
            ])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .with_context(|| format!("Could not run git clone for {git_url}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!(
                "Could not clone plugin from {git_url}: {}",
                stderr.trim()
            ));
        }
        let chosen = if let Some(sub) = &subdir {
            resolve_inside(&repo_dir, sub)
                .ok_or_else(|| anyhow!("Plugin subdirectory `{sub}` was not found in {git_url}"))?
        } else {
            repo_dir
        };
        let staging = super::git::TemporaryDirectory::new("orx-plugin-git-stage")?;
        copy_plugin_tree(&chosen, staging.path())?;
        let name_hint = subdir
            .as_deref()
            .and_then(|s| s.rsplit('/').next())
            .unwrap_or(&fallback_name);
        return commit_staged_plugin(root, staging.path(), name_hint, trimmed);
    }

    Err(anyhow!(
        "Plugin source `{trimmed}` was not found locally and is not a GitHub owner/repo or HTTPS git URL"
    ))
}

// --- Cross-agent session & harness hooks --------------------------------------

pub fn enabled_rules_markdown() -> String {
    enabled_rules_markdown_in(&root())
}

fn enabled_rules_markdown_in(root: &Path) -> String {
    let mut sections = Vec::new();
    for plugin in load_all_in(root) {
        if !plugin.summary.enabled {
            continue;
        }
        for rule_path in plugin.rules {
            if let Ok(text) = fs::read_to_string(&rule_path) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    sections.push(trimmed.to_string());
                }
            }
        }
    }
    if sections.is_empty() {
        String::new()
    } else {
        format!(
            "\n## Enabled plugin instructions\n\n{}\n",
            sections.join("\n\n")
        )
    }
}

pub fn enabled_mcp_servers() -> Vec<PluginMcpServer> {
    enabled_mcp_servers_in(&root())
}

fn enabled_mcp_servers_in(root: &Path) -> Vec<PluginMcpServer> {
    load_all_in(root)
        .into_iter()
        .filter(|p| p.summary.enabled)
        .flat_map(|p| p.mcp)
        .collect()
}

pub fn enabled_skills() -> Vec<PluginSkill> {
    load_all_in(&root())
        .into_iter()
        .filter(|p| p.summary.enabled)
        .flat_map(|p| p.skills)
        .collect()
}

pub fn skill_content(name: &str) -> Option<String> {
    let (clean, _) = super::user_skills::parse_selection(name)?;
    let skill = enabled_skills().into_iter().find(|s| s.name == clean)?;
    let content = fs::read_to_string(skill.dir.join("SKILL.md")).ok()?;
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    let after = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))?;
    let end = after.find("\n---")?;
    Some(
        after[end + 4..]
            .trim_start_matches(['\r', '\n'])
            .to_string(),
    )
}

pub fn skill_instructions(name: &str) -> Option<String> {
    let body = skill_content(name)?;
    let (clean, _) = super::user_skills::parse_selection(name)?;
    let skill = enabled_skills().into_iter().find(|s| s.name == clean)?;
    Some(format!(
        "<skill name=\"{}\" dir=\"{}\">\n{}\n</skill>",
        skill.name,
        skill.dir.display(),
        body.trim_end()
    ))
}

fn previously_managed(base: &Path, manifest_name: &str) -> BTreeSet<String> {
    fs::read_to_string(base.join(manifest_name))
        .ok()
        .map(|text| {
            text.lines()
                .filter(|line| is_valid_id(line))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn write_skills_into_session(worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    write_skills_into_session_in(&root(), worktree, skills_dir_rel)
}

fn write_skills_into_session_in(root: &Path, worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    let base = worktree.join(skills_dir_rel);
    fs::create_dir_all(&base)?;
    let previous = previously_managed(&base, SESSION_SKILLS_MANIFEST);
    let mut managed = Vec::new();

    for plugin in load_all_in(root) {
        if !plugin.summary.enabled {
            continue;
        }
        for skill in plugin.skills {
            let dest = base.join(&skill.name);
            if dest.exists() && !previous.contains(&skill.name) {
                continue; // Project-owned or user-uploaded skill wins.
            }
            if dest.exists() {
                let _ = fs::remove_dir_all(&dest);
            }
            if copy_plugin_tree(&skill.dir, &dest).is_ok() {
                managed.push(skill.name);
            } else {
                let _ = fs::remove_dir_all(&dest);
            }
        }
    }

    for old in &previous {
        if !managed.contains(old) {
            let _ = fs::remove_dir_all(base.join(old));
        }
    }
    let _ = fs::write(base.join(SESSION_SKILLS_MANIFEST), managed.join("\n"));
    Ok(())
}

pub fn write_templates_into_session(worktree: &Path) -> Result<()> {
    write_templates_into_session_in(&root(), worktree)
}

fn write_templates_into_session_in(root: &Path, worktree: &Path) -> Result<()> {
    let base = worktree.join(".orx").join("latex-templates");
    let previous = previously_managed(&base, SESSION_TEMPLATES_MANIFEST);
    let mut managed = Vec::new();

    let templates: Vec<(String, PathBuf)> = load_all_in(root)
        .into_iter()
        .filter(|p| p.summary.enabled)
        .flat_map(|p| p.templates)
        .collect();

    if templates.is_empty() && previous.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(&base)?;

    for (name, src) in templates {
        let dest = base.join(&name);
        if dest.exists() && !previous.contains(&name) {
            continue;
        }
        if dest.exists() {
            let _ = fs::remove_dir_all(&dest);
        }
        let copied = if src.is_dir() {
            copy_plugin_tree(&src, &dest).is_ok()
        } else {
            fs::create_dir_all(&dest)
                .and_then(|_| fs::copy(&src, dest.join(format!("{name}.tex"))).map(|_| ()))
                .is_ok()
        };
        if copied {
            managed.push(name);
        } else {
            let _ = fs::remove_dir_all(&dest);
        }
    }

    for old in &previous {
        if !managed.contains(old) {
            let _ = fs::remove_dir_all(base.join(old));
        }
    }
    if base.exists() {
        let _ = fs::write(base.join(SESSION_TEMPLATES_MANIFEST), managed.join("\n"));
    }
    Ok(())
}

pub fn plugin_json(p: &PluginSummary) -> Value {
    serde_json::to_value(p).unwrap_or_else(|_| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_plugins_root() -> super::super::git::TemporaryDirectory {
        let dir = super::super::git::TemporaryDirectory::new("orx-plugins-test").unwrap();
        ensure_bundled_in(dir.path());
        dir
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            for (name, body) in files {
                w.start_file::<_, ()>(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                w.write_all(body).unwrap();
            }
            w.finish().unwrap();
        }
        buf
    }

    #[test]
    fn bundled_toggle_notes_plugin_loads_with_skill_rule_and_viewer() {
        let root = temp_plugins_root();
        let all = load_all_in(root.path());
        let toggle = all
            .iter()
            .find(|p| p.summary.id == "toggle-notes")
            .expect("bundled toggle-notes");
        assert!(toggle.summary.enabled);
        assert!(toggle.summary.builtin);
        assert_eq!(toggle.summary.skills, vec!["toggle-notes"]);
        assert_eq!(toggle.summary.rules_count, 1);
        assert_eq!(toggle.summary.viewers.len(), 1);
        assert!(toggle.summary.viewers[0]
            .extensions
            .contains(&".notes.md".to_string()));

        let (_, html) = viewer_html_in(root.path(), "toggle-notes", "outliner")
            .unwrap()
            .expect("viewer html");
        assert!(html.contains("orx:viewer-ready"));
        assert!(enabled_rules_markdown_in(root.path()).contains("toggle-notes"));

        // Toggling off disables its rules and viewer immediately.
        let disabled = set_enabled_in(root.path(), "toggle-notes", false).unwrap();
        assert!(!disabled.enabled);
        assert!(enabled_rules_markdown_in(root.path()).is_empty());
        assert!(viewer_html_in(root.path(), "toggle-notes", "outliner")
            .unwrap()
            .is_none());
        assert!(remove_in(root.path(), "toggle-notes").is_err());
    }

    #[test]
    fn installs_codex_and_jsonc_plugins_and_injects_session_assets() {
        let root = temp_plugins_root();
        let archive = zip_of(&[
            (
                "robotics-pack-main/.codex-plugin/plugin.json",
                br#"{
                  // JSONC comment + Codex interface metadata
                  "name": "robotics-pack",
                  "version": "0.2.0",
                  "skills": "skills",
                  "mcpServers": ".mcp.json",
                  "interface": {
                    "displayName": "Robotics Pack",
                    "shortDescription": "URDF & rollout tools",
                  },
                  "viewers": [
                    { "id": "urdf", "name": "URDF Viewer", "extensions": ["urdf", ".xacro"], "entry": "viewers/urdf.html" },
                  ],
                }"#,
            ),
            (
                "robotics-pack-main/skills/urdf-check/SKILL.md",
                b"---\nname: urdf-check\ndescription: \"Audit URDF joints\"\n---\n\nCheck limits.\n",
            ),
            (
                "robotics-pack-main/rules/safety.md",
                b"Always check joint torque limits before rollout.",
            ),
            (
                "robotics-pack-main/.mcp.json",
                br#"{"mcpServers":{"sim":{"command":"uvx","args":["sim-mcp"],"env":{"SIM_MODE":"headless"}}}}"#,
            ),
            (
                "robotics-pack-main/templates/icra.tex",
                b"\\documentclass{article}\n",
            ),
            ("robotics-pack-main/viewers/urdf.html", b"<!doctype html><html></html>"),
        ]);

        let (summary, replaced) =
            install_zip_in(root.path(), "robotics-pack.zip", &archive).unwrap();
        assert!(!replaced);
        assert_eq!(summary.id, "robotics-pack");
        assert_eq!(summary.display_name, "Robotics Pack");
        assert_eq!(summary.description, "URDF & rollout tools");
        assert_eq!(summary.skills, vec!["urdf-check"]);
        assert_eq!(summary.mcp_servers, vec!["robotics-pack__sim"]);
        assert_eq!(summary.templates, vec!["icra"]);
        assert_eq!(summary.viewers[0].extensions, vec![".urdf", ".xacro"]);

        let mcp = enabled_mcp_servers_in(root.path());
        assert_eq!(mcp.len(), 1);
        assert_eq!(mcp[0].command, "uvx");
        assert_eq!(mcp[0].args, vec!["sim-mcp"]);
        assert_eq!(
            mcp[0].env.get("SIM_MODE").map(String::as_str),
            Some("headless")
        );

        // Session injection writes and prunes cleanly when toggled off.
        let worktree = super::super::git::TemporaryDirectory::new("orx-plugin-wt").unwrap();
        write_skills_into_session_in(root.path(), worktree.path(), ".agents/skills").unwrap();
        write_templates_into_session_in(root.path(), worktree.path()).unwrap();
        assert!(worktree
            .path()
            .join(".agents/skills/urdf-check/SKILL.md")
            .is_file());
        assert!(worktree
            .path()
            .join(".orx/latex-templates/icra/icra.tex")
            .is_file());

        set_enabled_in(root.path(), "robotics-pack", false).unwrap();
        write_skills_into_session_in(root.path(), worktree.path(), ".agents/skills").unwrap();
        write_templates_into_session_in(root.path(), worktree.path()).unwrap();
        assert!(!worktree.path().join(".agents/skills/urdf-check").exists());
        assert!(!worktree.path().join(".orx/latex-templates/icra").exists());

        remove_in(root.path(), "robotics-pack").unwrap();
        assert!(!load_all_in(root.path())
            .iter()
            .any(|p| p.summary.id == "robotics-pack"));
    }
}
