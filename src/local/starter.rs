//! Starter prompts for a project's empty chat: a brief of what the project
//! actually contains — paper, README, code, manifests — handed to a headless
//! harness child that writes four prompts about *this* project. Results are
//! cached per brief fingerprint so reopening the empty state doesn't pay for
//! another model call. A blank project is briefed from the researcher's
//! onboarding profile instead, and falls back to the UI's pre-written prompts.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::harness::{OneShot, OneShotQuality};
use super::model::LocalProject;

const PAPER_PDF: &str = "paper.pdf";
const ALPHAXIV_PROFILE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_LISTED_FILES: usize = 5000;
const MAX_WALK_DEPTH: usize = 4;
/// Paths shown to the model; shallow ones first so the layout reads at a glance.
const MAX_TREE_PATHS: usize = 120;
const MAX_ENTRYPOINTS: usize = 3;
const MAX_MANIFESTS: usize = 3;
const README_CHARS: usize = 4000;
const PAPER_CHARS: usize = 6000;
const ENTRYPOINT_CHARS: usize = 2500;
const MANIFEST_CHARS: usize = 1200;
const BACKGROUND_CHARS: usize = 2000;
const PAPER_FETCH_TIMEOUT: Duration = Duration::from_secs(12);
/// A cold CLI start plus one reasoning-model round trip over a long brief.
const GENERATION_TIMEOUT: Duration = Duration::from_secs(90);
/// A failed generation (harness missing, not signed in, garbage reply) is
/// remembered this long so re-entering the empty state fails fast.
const FAILURE_TTL: Duration = Duration::from_secs(60);
/// Model children running at once, across on-demand, warm, and pre-warm.
const MAX_CONCURRENT: usize = 2;
const STARTER_TITLE_CHARS: usize = 60;
const STARTER_PROMPT_CHARS: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterPrompt {
    pub title: String,
    pub prompt: String,
}

/// What the empty chat has to offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Starter {
    /// No brief, no selected OpenCode model, or a failed blank-project request:
    /// the UI shows its pre-written prompts.
    Blank,
    /// Written for this project (or, when blank, its researcher); `None` when
    /// the harness can't answer.
    Generated(Option<Vec<StarterPrompt>>),
}

const SETUP_FILES: &[&str] = &[
    "requirements.txt",
    "pyproject.toml",
    "environment.yml",
    "environment.yaml",
    "setup.py",
    "Makefile",
    "package.json",
    "Cargo.toml",
];

/// Launch-script name prefixes, strongest signal first.
const ENTRYPOINT_PREFIXES: &[&str] = &[
    "train",
    "main",
    "pretrain",
    "finetune",
    "fine_tune",
    "run",
    "experiment",
    "evaluate",
    "eval",
];

/// The chat harness that writes the prompts, and the model it runs on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Agent {
    pub profile: Option<String>,
    pub harness: String,
    pub model: Option<String>,
}

impl Agent {
    fn missing_opencode_model(&self) -> bool {
        self.harness == "opencode"
            && self
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
    }

    /// The model as far as the harness's one-shot cares: dropped for a
    /// harness that ignores it.
    pub(crate) fn effective_model(&self) -> Option<&str> {
        let honours =
            super::harness::chat_harness(&self.harness).is_some_and(|h| h.one_shot_honours_model());
        honours.then_some(self.model.as_deref()).flatten()
    }
}

/// Four prompts about this project, from the cache or a fresh model call.
/// `Generated(None)` when the harness can't answer (not installed, timed out,
/// replied with something that isn't four prompts). A blank project is briefed
/// from the researcher's profile and falls back to `Blank` instead.
pub async fn prompts(project: &LocalProject, agent: &Agent, locale: &str) -> Starter {
    let brief = tokio::task::spawn_blocking({
        let project = project.clone();
        move || {
            let files = list_files(Path::new(&project.repo_path));
            (!is_blank(project.paper_id.as_deref(), &files)).then(|| brief(&project, &files))
        }
    })
    .await;
    let brief = match brief {
        Ok(Some(brief)) => Ok(Some((brief, Kind::Project))),
        Ok(None) => Ok(blank_brief(&project.name, &researcher_profile().await)
            .map(|brief| (brief, Kind::Blank))),
        Err(error) => Err(error),
    };
    match brief {
        Ok(Some((brief, kind))) => {
            let prompts = generate(brief, kind, project.paper_id.as_deref(), agent, locale).await;
            match (kind, prompts) {
                (Kind::Blank, None) => Starter::Blank,
                (_, None) if agent.missing_opencode_model() => Starter::Blank,
                (_, prompts) => Starter::Generated(prompts),
            }
        }
        Ok(None) => Starter::Blank,
        Err(_) => Starter::Generated(None),
    }
}

/// Which instructions the model gets: read this project, or start from nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Project,
    Blank,
}

/// A project with no paper and no files: there is nothing for a model to
/// read, so its prompts can only be about the researcher.
fn is_blank(paper_id: Option<&str>, files: &[String]) -> bool {
    paper_id.is_none() && files.is_empty()
}

/// Generate for a project that does not exist yet, from what the new-project
/// form already knows: the name, and a paper id or an existing repository.
/// The brief is built exactly as it will be once the project is created, so
/// the cache entry is found by content the moment the empty chat opens.
pub fn prewarm(
    name: String,
    paper_id: Option<String>,
    path: Option<String>,
    locale: String,
    selection: Option<Agent>,
) {
    if paper_id.is_none() && path.is_none() {
        return;
    }
    tokio::spawn(async move {
        let agent = resolve_agent(selection).await?;
        let brief = tokio::task::spawn_blocking({
            let paper_id = paper_id.clone();
            move || match path {
                Some(path) => {
                    // Creation registers the enclosing repository, not the
                    // typed folder, so brief the same root.
                    let repo = super::git::repository_root(Path::new(&path)).ok()?;
                    let files = list_files(&repo);
                    if is_blank(paper_id.as_deref(), &files) {
                        return None;
                    }
                    Some(brief_parts(&name, None, paper_id.as_deref(), &repo, &files))
                }
                None => {
                    let files = Vec::from_iter(paper_id.is_some().then(|| PAPER_PDF.to_string()));
                    Some(brief_parts(
                        &name,
                        None,
                        paper_id.as_deref(),
                        Path::new(""),
                        &files,
                    ))
                }
            }
        })
        .await
        .ok()??;
        generate(brief, Kind::Project, paper_id.as_deref(), &agent, &locale).await
    });
}

/// Cache by content (brief, locale) so a pre-warmed entry serves the
/// project created after it. The paper text (a network fetch) is fixed for a
/// paper id, so it is fetched only on a miss and never decides staleness.
async fn generate(
    brief: String,
    kind: Kind,
    paper_id: Option<&str>,
    agent: &Agent,
    locale: &str,
) -> Option<Vec<StarterPrompt>> {
    let key = fingerprint(&brief, locale);
    // Serialize per brief: an in-flight pre-warm, the dev double-effect, and a
    // reopened empty state all wait on the first call's cache entry.
    let lock = brief_lock(&key);
    let _guard = lock.lock().await;
    match lock_map(cache()).get(&key) {
        Some(Cached::Prompts(prompts)) => return Some(prompts.clone()),
        // Only the agent that failed is held back; another may still answer.
        Some(Cached::Failed {
            at,
            harness,
            model,
            profile,
        }) if at.elapsed() < FAILURE_TTL
            && *harness == agent.harness
            && *profile == agent.profile
            && model.as_deref() == agent.effective_model() =>
        {
            return None;
        }
        _ => {}
    }
    if agent.missing_opencode_model() {
        return None;
    }
    let prompts = generate_uncached(brief, kind, paper_id, agent, locale).await;
    let mut cache = lock_map(cache());
    if cache.len() >= MAX_CACHED {
        cache.clear();
    }
    let entry = match &prompts {
        Some(prompts) => Cached::Prompts(prompts.clone()),
        None => Cached::Failed {
            at: Instant::now(),
            harness: agent.harness.clone(),
            profile: agent.profile.clone(),
            model: agent.effective_model().map(String::from),
        },
    };
    cache.insert(key, entry);
    prompts
}

async fn generate_uncached(
    mut brief: String,
    kind: Kind,
    paper_id: Option<&str>,
    agent: &Agent,
    locale: &str,
) -> Option<Vec<StarterPrompt>> {
    let harness = super::harness::chat_harness(&agent.harness)?;
    if let Some(paper_id) = paper_id {
        if let Some(text) = paper_text(paper_id).await {
            push(&mut brief, "Paper overview", &head(&text, PAPER_CHARS));
        }
    }
    let prompt = match kind {
        Kind::Project => generation_prompt(&brief, locale),
        Kind::Blank => blank_generation_prompt(&brief, locale),
    };
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    let _slot = SLOTS
        .get_or_init(|| tokio::sync::Semaphore::new(MAX_CONCURRENT))
        .acquire()
        .await
        .ok()?;
    let raw = harness
        .one_shot(OneShot {
            profile: agent.profile.as_deref(),
            system: SYSTEM_PROMPT,
            prompt: &prompt,
            quality: OneShotQuality::Standard,
            model: agent.effective_model(),
            timeout: GENERATION_TIMEOUT,
        })
        .await
        .ok()?;
    parse_prompts(&raw)
}

/// The chat agent and model last picked in the composer, if it can still chat.
pub(crate) fn preferred_agent() -> Option<Agent> {
    crate::store::Store::open()
        .and_then(|store| store.ui_state())
        .ok()
        .and_then(|state| state.preferred_agent)
        .map(|agent| Agent {
            profile: agent.profile,
            harness: agent.harness,
            model: agent.model,
        })
        .filter(|agent| super::harness::is_chat_harness(&agent.harness))
}

/// The user's preferred chat agent, else the first harness that is ready.
pub(crate) async fn resolve_agent(selection: Option<Agent>) -> Option<Agent> {
    if let Some(agent) = selection {
        return (super::harness::is_chat_harness(&agent.harness)
            && agent
                .model
                .as_deref()
                .is_some_and(super::harness::concrete_model))
        .then_some(agent);
    }
    let agent = tokio::task::spawn_blocking(preferred_agent)
        .await
        .ok()
        .flatten();
    if let Some(mut agent) = agent {
        if !super::harness::is_chat_harness(&agent.harness) {
            return None;
        }
        if agent
            .model
            .as_deref()
            .is_some_and(super::harness::concrete_model)
        {
            return Some(agent);
        }
        let info = super::harness::detect_harness(&agent.harness).await?;
        let mut entries = vec![serde_json::to_value(info).ok()?];
        entries.extend(crate::local::agent_profiles::entries(&entries).await.ok()?);
        agent.model = super::harness::selected_model(
            &serde_json::json!({"harnesses":entries}),
            &agent.harness,
            agent.profile.as_deref(),
            None,
        )
        .ok()?;
        return agent.model.is_some().then_some(agent);
    }
    super::harness::detect_harnesses()
        .await
        .into_iter()
        .find(|info| info.default_model.is_some())
        .map(|info| Agent {
            profile: None,
            harness: info.id,
            model: info.default_model,
        })
}

/// Generate in the background for a just-created project, so the first open
/// of its empty chat hits the cache. Fire-and-forget: any failure just leaves
/// the on-demand path to run.
pub fn warm(project: LocalProject, locale: String, selection: Option<Agent>) {
    tokio::spawn(async move {
        let agent = resolve_agent(selection).await?;
        Some(prompts(&project, &agent, &locale).await)
    });
}

/// Fingerprint → outcome. Small and rebuilt on restart; cleared wholesale
/// rather than evicted, since a hit is only ever the current brief anyway.
type Cache = Mutex<HashMap<String, Cached>>;
const MAX_CACHED: usize = 64;

enum Cached {
    Prompts(Vec<StarterPrompt>),
    Failed {
        at: Instant,
        harness: String,
        profile: Option<String>,
        model: Option<String>,
    },
}

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// These maps hold plain data with no invariant a panic could break.
fn lock_map<T>(map: &Mutex<T>) -> MutexGuard<'_, T> {
    map.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn brief_lock(key: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = lock_map(LOCKS.get_or_init(Default::default));
    if locks.len() >= MAX_CACHED {
        // Only an in-flight caller holds a second reference to its entry.
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    locks.entry(key.to_string()).or_default().clone()
}

/// The agent is left out on purpose: switching harness or model in the
/// composer keeps the prompts already on screen instead of regenerating them.
fn fingerprint(brief: &str, locale: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(locale.as_bytes());
    hasher.update(b"\0");
    hasher.update(brief.as_bytes());
    format!("{:x}", hasher.finalize())
}

pub(super) const SYSTEM_PROMPT: &str = "You help a researcher start work in an AI research \
workspace where a coding agent runs experiments for them. You reply with JSON only.";

/// Rules both prompt kinds share; the JSON shape is what `parse_prompts` reads.
fn output_rules(locale: &str) -> String {
    format!(
        "- Each prompt opens a new chat on its own: never refer to another prompt \
         or to earlier steps (no \"that baseline\", \"the question above\").\n\
         - Write each prompt as the user speaking to the agent, 1-3 sentences, \
         plain text, no markdown.\n\
         - Each title is at most five words.\n\
         - Write titles and prompts in the language with IETF tag \"{locale}\".\n\
         - Reply with a JSON array of exactly four objects with keys \"title\" and \
         \"prompt\", and nothing else.\n"
    )
}

fn generation_prompt(brief: &str, locale: &str) -> String {
    format!(
        "Below is a brief of a research project a user just opened. Write four \
         alternative first messages the user could send to their research agent, \
         each a different way to move from this exact starting point toward running \
         a first experiment.\n\n\
         Rules:\n\
         - Every prompt must be about THIS project: name its actual method, files, \
         datasets, models, hyperparameters, claims, or gaps from the brief. Generic \
         advice that would fit any project is wrong.\n\
         - The four prompts cover: (1) understand the specific starting point, \
         (2) find the open question or weakness worth testing, (3) get a runnable \
         baseline with a concrete run command, (4) launch a first experiment with \
         one concrete, cheap-to-test hypothesis.\n\
         {rules}\n\
         Project brief:\n{brief}",
        rules = output_rules(locale)
    )
}

fn blank_generation_prompt(brief: &str, locale: &str) -> String {
    format!(
        "A researcher just created an empty research project: no code, no data, no \
         paper yet. Below is what they told us about themselves. Write four \
         alternative first messages they could send to their research agent, each \
         a different way to go from nothing toward running a first experiment in \
         their field.\n\n\
         Rules:\n\
         - Tailor every prompt to this researcher: name concrete methods, datasets, \
         models, or open problems from their field, background, and papers. Generic \
         advice that would fit any researcher is wrong.\n\
         - The project is empty; never refer to existing files, code, or plans.\n\
         - The four prompts cover: (1) pin down a concrete, testable question, \
         (2) survey the closest related work and baselines, (3) set up a small \
         baseline that runs in minutes on one GPU, (4) launch a first cheap \
         experiment that builds its own small baseline to compare against.\n\
         {rules}\n\
         About the researcher:\n{brief}",
        rules = output_rules(locale)
    )
}

/// Model output → four prompts. Tolerates code fences and prose around the
/// array; rejects anything that isn't four usable entries.
fn parse_prompts(raw: &str) -> Option<Vec<StarterPrompt>> {
    let start = raw.find('[')?;
    let end = raw.rfind(']')?;
    if end <= start {
        return None;
    }
    let parsed: Vec<StarterPrompt> = serde_json::from_str(&raw[start..=end]).ok()?;
    let prompts: Vec<StarterPrompt> = parsed
        .into_iter()
        .map(|p| StarterPrompt {
            title: clip(
                &p.title.split_whitespace().collect::<Vec<_>>().join(" "),
                STARTER_TITLE_CHARS,
            ),
            prompt: clip(p.prompt.trim(), STARTER_PROMPT_CHARS),
        })
        .filter(|p| !p.title.is_empty() && !p.prompt.is_empty())
        .take(4)
        .collect();
    (prompts.len() == 4).then_some(prompts)
}

fn clip(text: &str, chars: usize) -> String {
    text.chars()
        .take(chars)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Everything local the model gets to read about the project, in a stable
/// order (the fingerprint depends on it).
fn brief(project: &LocalProject, files: &[String]) -> String {
    brief_parts(
        &project.name,
        project.run_command.as_deref(),
        project.paper_id.as_deref(),
        Path::new(&project.repo_path),
        files,
    )
}

fn brief_parts(
    name: &str,
    run_command: Option<&str>,
    paper_id: Option<&str>,
    repo: &Path,
    files: &[String],
) -> String {
    let mut out = String::new();
    push(&mut out, "Project name", name);
    if let Some(command) = run_command.filter(|c| !c.trim().is_empty()) {
        push(&mut out, "Run command", command);
    }
    if let Some(paper_id) = paper_id {
        push(&mut out, "Starting paper (arXiv or alphaXiv id)", paper_id);
    }
    if files.iter().any(|f| f == PAPER_PDF) {
        push(
            &mut out,
            "Note",
            "paper.pdf is checked into the project root.",
        );
    }
    if let Some(readme) = files
        .iter()
        .find(|f| f.to_ascii_lowercase().starts_with("readme"))
    {
        if let Some(text) = read_head(&repo.join(readme)) {
            push(&mut out, readme, &head(&text, README_CHARS));
        }
    }
    let manifests: Vec<&str> = SETUP_FILES
        .iter()
        .copied()
        .filter(|name| files.iter().any(|f| f == name))
        .take(MAX_MANIFESTS)
        .collect();
    for manifest in manifests {
        if let Some(text) = read_head(&repo.join(manifest)) {
            push(&mut out, manifest, &head(&text, MANIFEST_CHARS));
        }
    }
    for entrypoint in entrypoints(files) {
        if let Some(text) = read_head(&repo.join(&entrypoint)) {
            push(&mut out, &entrypoint, &head(&text, ENTRYPOINT_CHARS));
        }
    }
    if files.is_empty() {
        push(&mut out, "Files", "(the project folder is empty)");
    } else {
        let mut tree: Vec<&String> = files.iter().collect();
        tree.sort_by_key(|f| (f.matches('/').count(), f.as_str()));
        let listing = tree
            .iter()
            .take(MAX_TREE_PATHS)
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let label = if files.len() > MAX_TREE_PATHS {
            format!("Files ({} of {} shown)", MAX_TREE_PATHS, files.len())
        } else {
            format!("Files ({})", files.len())
        };
        push(&mut out, &label, &listing);
    }
    out
}

/// The researcher's alphaXiv profile when they linked one that says something,
/// else the profile saved from an earlier onboarding.
#[expect(
    clippy::disallowed_methods,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
async fn researcher_profile() -> crate::telemetry::ResearchProfile {
    if crate::alphaxiv::signed_in() {
        let fetched = tokio::time::timeout(
            ALPHAXIV_PROFILE_TIMEOUT,
            crate::alphaxiv::research_profile(),
        )
        .await;
        if let Ok(Ok(profile)) = fetched {
            if !profile.research_areas.is_empty() || profile.background.is_some() {
                return profile;
            }
        }
    }
    tokio::task::spawn_blocking(crate::telemetry::load_profile)
        .await
        .unwrap_or_default()
}

/// A blank project's brief: its name and the researcher's profile,
/// or `None` when the profile says nothing to tailor to.
fn blank_brief(name: &str, profile: &crate::telemetry::ResearchProfile) -> Option<String> {
    let areas: Vec<&str> = profile
        .research_areas
        .iter()
        .map(String::as_str)
        .filter(|area| *area != "Other")
        .chain(profile.other_area.as_deref())
        .collect();
    if areas.is_empty() && profile.background.is_none() && profile.papers.is_empty() {
        return None;
    }
    let mut out = String::new();
    push(&mut out, "Project name", name);
    if !areas.is_empty() {
        push(&mut out, "Research areas", &areas.join(", "));
    }
    if let Some(background) = &profile.background {
        push(&mut out, "Background", &head(background, BACKGROUND_CHARS));
    }
    if !profile.papers.is_empty() {
        let papers = profile
            .papers
            .iter()
            .map(|paper| match &paper.title {
                Some(title) => format!("{title} (arXiv {})", paper.paper_id),
                None => format!("arXiv {}", paper.paper_id),
            })
            .collect::<Vec<_>>()
            .join("\n");
        push(&mut out, "Their papers", &papers);
    }
    Some(out)
}

fn push(out: &mut String, label: &str, body: &str) {
    out.push_str("## ");
    out.push_str(label);
    out.push('\n');
    out.push_str(body.trim_end());
    out.push_str("\n\n");
}

fn head(text: &str, chars: usize) -> String {
    let mut out: String = text.chars().take(chars).collect();
    if text.chars().nth(chars).is_some() {
        out.push_str("\n[…truncated]");
    }
    out
}

/// alphaXiv's generated overview of the paper, else the opening of its full
/// text. Best-effort and bounded: the brief stands without it. Remembered per
/// paper id — the text is static and the fetch is the slow part of a miss.
async fn paper_text(paper_id: &str) -> Option<String> {
    static TEXTS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let texts = TEXTS.get_or_init(Default::default);
    if let Some(text) = lock_map(texts).get(paper_id) {
        return Some(text.clone());
    }
    let fetch = async {
        for kind in ["overview", "abs"] {
            if let Ok(Some(text)) = crate::client::fetch_paper_markdown(kind, paper_id).await {
                if !text.trim().is_empty() {
                    return Some(text);
                }
            }
        }
        None
    };
    let text = tokio::time::timeout(PAPER_FETCH_TIMEOUT, fetch)
        .await
        .ok()
        .flatten()?;
    lock_map(texts).insert(paper_id.to_string(), text.clone());
    Some(text)
}

/// Tracked and untracked files honoring gitignore, or a shallow walk for a
/// folder git cannot list.
fn list_files(repo: &Path) -> Vec<String> {
    let mut files = match super::git::list_worktree_files(repo) {
        Ok(files) if !files.is_empty() => files,
        _ => walk(repo),
    };
    files.sort();
    files.dedup();
    // Keep the shallow paths when capping: README, manifests, and launch
    // scripts live near the root, and deep trees sort ahead of them by name.
    files.sort_by_key(|f| f.matches('/').count());
    files.truncate(MAX_LISTED_FILES);
    files
}

fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if out.len() >= MAX_LISTED_FILES {
                return out;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "__pycache__" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                if depth + 1 < MAX_WALK_DEPTH {
                    pending.push((path, depth + 1));
                }
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

/// Shallowest first, then by how strongly the name suggests a launch script
/// (`train.py` over `eval_*.py`), so the first entry is the natural start.
fn entrypoints(files: &[String]) -> Vec<String> {
    let mut found: Vec<(usize, usize, &String)> = files
        .iter()
        .filter_map(|file| {
            let name = file.rsplit('/').next().unwrap_or(file);
            let stem = name.strip_suffix(".py")?;
            let rank = ENTRYPOINT_PREFIXES.iter().position(|prefix| {
                stem == *prefix
                    || stem
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with(['_', '-']))
            })?;
            let depth = file.matches('/').count();
            (depth <= 2).then_some((depth, rank, file))
        })
        .collect();
    found.sort();
    found
        .into_iter()
        .take(MAX_ENTRYPOINTS)
        .map(|(_, _, file)| file.clone())
        .collect()
}

fn read_head(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn project(root: &Path) -> LocalProject {
        LocalProject {
            id: "p1".into(),
            name: "demo".into(),
            slug: "demo".into(),
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: root.to_string_lossy().into_owned(),
            run_command: Some("python train.py --steps 10".into()),
            paper_id: None,
            icon: None,
            proposal: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn temp_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("orx-starter-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    #[tokio::test]
    async fn missing_opencode_model_uses_static_prompts_without_caching_failure() {
        let root = temp_root();
        write(&root, "README.md", "A project with content");
        let project = project(&root);
        let key = fingerprint(&brief(&project, &list_files(&root)), "en");
        for model in [None, Some("  ".to_string())] {
            let agent = Agent {
                profile: None,
                harness: "opencode".into(),
                model,
            };
            assert_eq!(prompts(&project, &agent, "en").await, Starter::Blank);
            assert!(!lock_map(cache()).contains_key(&key));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn successful_starters_are_reused_across_models_and_missing_selection() {
        let brief = uuid::Uuid::new_v4().to_string();
        let key = fingerprint(&brief, "en");
        let cached = vec![StarterPrompt {
            title: "Explore".into(),
            prompt: "Explore this project".into(),
        }];
        lock_map(cache()).insert(key.clone(), Cached::Prompts(cached.clone()));
        for model in [Some("provider/a".into()), Some("provider/b".into()), None] {
            let agent = Agent {
                profile: None,
                harness: "opencode".into(),
                model,
            };
            assert_eq!(
                generate(brief.clone(), Kind::Project, None, &agent, "en").await,
                Some(cached.clone())
            );
        }
        lock_map(cache()).remove(&key);
    }

    #[tokio::test]
    async fn supplied_selection_keeps_custom_models_and_requires_a_known_choice() {
        let agent = Agent {
            profile: None,
            harness: "opencode".into(),
            model: Some("custom/private-model".into()),
        };
        assert_eq!(
            resolve_agent(Some(agent.clone())).await,
            Some(agent.clone())
        );
        let missing = Agent {
            model: None,
            ..agent
        };
        assert_eq!(resolve_agent(Some(missing)).await, None);
    }

    #[test]
    fn brief_reads_readme_manifests_entrypoints_and_tree() {
        let root = temp_root();
        write(&root, "README.md", "# Tiny Transformer\n\nA small model.\n");
        write(&root, "requirements.txt", "torch>=2.0\n");
        write(&root, "train.py", "import torch\nprint('hi')\n");
        write(&root, "src/model.py", "");
        let project = project(&root);
        let brief = brief(&project, &list_files(&root));

        assert!(brief.contains("## Project name\ndemo"));
        assert!(brief.contains("## Run command\npython train.py --steps 10"));
        assert!(brief.contains("## README.md\n# Tiny Transformer"));
        assert!(brief.contains("## requirements.txt\ntorch>=2.0"));
        assert!(brief.contains("## train.py\nimport torch"));
        assert!(brief.contains("## Files (4)\nREADME.md\nrequirements.txt\ntrain.py\nsrc/model.py"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn brief_of_an_empty_folder_says_so() {
        let root = temp_root();
        let mut project = project(&root);
        project.run_command = None;
        let brief = brief(&project, &list_files(&root));
        assert!(brief.contains("(the project folder is empty)"));
        assert!(!brief.contains("Run command"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn blank_means_no_paper_and_no_files() {
        assert!(is_blank(None, &[]));
        assert!(!is_blank(None, &["train.py".to_string()]));
        assert!(!is_blank(Some("2401.12345"), &[]));
    }

    #[test]
    fn blank_brief_reads_the_profile() {
        use crate::telemetry::{ProfilePaper, ResearchProfile};
        assert_eq!(blank_brief("idea", &ResearchProfile::default()), None);
        let only_other = ResearchProfile {
            research_areas: vec!["Other".into()],
            ..ResearchProfile::default()
        };
        assert_eq!(blank_brief("idea", &only_other), None);
        let profile = ResearchProfile {
            research_areas: vec!["AI/ML".into(), "Other".into()],
            other_area: Some("Protein design".into()),
            background: Some("PhD student".into()),
            papers: vec![ProfilePaper {
                paper_id: "2401.12345".into(),
                title: Some("Fold it".into()),
                unknown: Default::default(),
            }],
        };
        assert_eq!(
            blank_brief("idea", &profile).unwrap(),
            "## Project name\nidea\n\n## Research areas\nAI/ML, Protein design\n\n\
             ## Background\nPhD student\n\n## Their papers\nFold it (arXiv 2401.12345)\n\n"
        );
    }

    #[test]
    fn head_marks_truncation() {
        assert_eq!(head("abc", 5), "abc");
        assert_eq!(head("abcdef", 3), "abc\n[…truncated]");
    }

    #[test]
    fn walk_skips_hidden_and_dependency_folders_and_caps_depth() {
        let root = temp_root();
        write(&root, ".git/config", "");
        write(&root, "node_modules/x/index.js", "");
        write(&root, "main.py", "");
        write(&root, "a/b/c/deep.py", "");
        write(&root, "a/b/c/d/too_deep.py", "");
        let mut files = walk(&root);
        files.sort();
        assert_eq!(files, vec!["a/b/c/deep.py", "main.py"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn entrypoints_prefer_shallow_training_scripts() {
        let files: Vec<String> = [
            "archive/eval_countdown.py",
            "es/train.py",
            "main.py",
            "evaluate.py",
            "src/deep/nested/train.py",
            "trainer_notes.py",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            entrypoints(&files),
            vec!["main.py", "evaluate.py", "es/train.py"]
        );
    }

    #[test]
    fn parse_prompts_tolerates_fences_and_rejects_short_lists() {
        let raw = "Here you go:\n```json\n[\n {\"title\": \"Read  the\\tpaper\", \"prompt\": \" Summarize SWA. \"},\n {\"title\": \"b\", \"prompt\": \"2\"},\n {\"title\": \"c\", \"prompt\": \"3\"},\n {\"title\": \"d\", \"prompt\": \"4\"},\n {\"title\": \"e\", \"prompt\": \"5\"}\n]\n```";
        let prompts = parse_prompts(raw).unwrap();
        assert_eq!(prompts.len(), 4);
        assert_eq!(prompts[0].title, "Read the paper");
        assert_eq!(prompts[0].prompt, "Summarize SWA.");
        let long = format!(
            "[{{\"title\": \"{}\", \"prompt\": \"{}\"}}, {{\"title\": \"b\", \"prompt\": \"2\"}}, {{\"title\": \"c\", \"prompt\": \"3\"}}, {{\"title\": \"d\", \"prompt\": \"4\"}}]",
            "t".repeat(100),
            "p".repeat(1000)
        );
        let clipped = parse_prompts(&long).unwrap();
        assert_eq!(clipped[0].title.chars().count(), STARTER_TITLE_CHARS);
        assert_eq!(clipped[0].prompt.chars().count(), STARTER_PROMPT_CHARS);
        assert_eq!(
            parse_prompts("[{\"title\": \"a\", \"prompt\": \"1\"}]"),
            None
        );
        assert_eq!(parse_prompts("no json here"), None);
        let blank_title = "[{\"title\": \"\", \"prompt\": \"1\"}, {\"title\": \"b\", \"prompt\": \"2\"}, {\"title\": \"c\", \"prompt\": \"3\"}, {\"title\": \"d\", \"prompt\": \"4\"}]";
        assert_eq!(parse_prompts(blank_title), None);
    }

    #[test]
    fn prewarm_brief_matches_the_created_project() {
        // A paper project without a repository: just the PDF.
        let root = temp_root();
        let mut project = project(&root);
        project.name = "Fresh idea".into();
        project.run_command = None;
        write(&root, "paper.pdf", "%PDF");
        project.paper_id = Some("2401.12345".into());
        let created = brief(&project, &list_files(&root));
        let ahead = brief_parts(
            "Fresh idea",
            None,
            Some("2401.12345"),
            Path::new(""),
            &["paper.pdf".to_string()],
        );
        assert_eq!(created, ahead);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn fingerprint_changes_with_brief_and_locale() {
        let base = fingerprint("brief", "en");
        assert_ne!(base, fingerprint("brief2", "en"));
        assert_ne!(base, fingerprint("brief", "fa"));
        assert_eq!(base, fingerprint("brief", "en"));
    }
}
