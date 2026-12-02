//! opencode bootstrap for `orx up` — binary discovery, per-session config +
//! playbook written into the session's worktree, spawn + health check, and the
//! shared `AgentHost` handle the axum server holds (`Arc<AgentHost>` in state).
//!
//! One opencode serve child **per chat session**, cwd = that session's private
//! worktree (see `git::ensure_session_worktree`) so parallel agents never share
//! a checkout. Env is inherited (that's where ANTHROPIC_API_KEY /
//! OPENROUTER_API_KEY live — opencode auto-detects providers from env).
//! Each server is kept (`crate::keep`): a restart hands it to the next `orx up`, which adopts it;
//! a quit stops it.

#![expect(
    clippy::await_holding_invalid_type,
    reason = "tokio guards held across awaits, not yet reworked (ORX-872)"
)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::keep::KeptHandle;

use crate::error::{anyhow, Context, Result};
use crate::local::git;
use crate::local::harness::PermissionMode;
use crate::local::model::LocalProject;
use crate::local::native_store::{self, NativeStore};
use crate::store;

#[path = "opencode_runtime.rs"]
mod runtime;
pub(crate) use runtime::{
    prepare_database, resolve_binary, resolve_binary_at, start_server, user_binary, AgentEndpoint,
    ResolvedBinary, ServerChild,
};

/// The harness id kept servers are recorded under.
const HARNESS: &str = "opencode";

/// Playbook path inside the session worktree; opencode re-reads it every turn,
/// so rewriting the file retargets a running server without a restart.
pub(crate) const PLAYBOOK_REL: &str = ".openresearch/agent/autoresearch-local.md";

/// Image and path details the playbook sends the agent to, written beside it.
const CHAT_FORMAT_REL: &str = ".openresearch/agent/chat-format.md";
pub(super) const CHAT_FORMAT: &str = include_str!("../../agent-playbook/chat-format.md");

const HEALTH_TIMEOUT: Duration = Duration::from_secs(30);
const COMPACTION_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a kept server may take to answer the server adopting it.
const ADOPT_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct ResolvedRuntime {
    pub binary: ResolvedBinary,
    pub database: PathBuf,
    pub store: NativeStore,
}

/// Every `opencode` install, in preference order. The native installer writes
/// `~/.opencode/bin`, which a stale npm-style `opencode` shim earlier on PATH
/// otherwise hides.
pub(crate) fn opencode_candidates() -> Vec<PathBuf> {
    let own = crate::config::home_dir().map(|home| home.join(".opencode").join("bin"));
    // Resolved and de-duplicated: the native install is both on PATH and in its
    // drop directory, and probing that one binary twice costs a 15s timeout.
    crate::local::harness::unique_bins(
        crate::local::shell_env::installs("opencode", own)
            .into_iter()
            .map(|path| crate::paths::canonicalize(&path).unwrap_or(path))
            .collect(),
    )
}

/// The OpenCode inbox id a steer goes in as, so a stop or a reconnect can find it in the transcript.
pub(crate) fn steer_inbox_id(steer_id: &str) -> String {
    format!("msg_{}", steer_id.trim_start_matches("q_").replace('-', ""))
}

pub(crate) fn not_found() -> crate::error::Error {
    anyhow!(
        "opencode not found (checked PATH and ~/.opencode/bin/opencode). \
         Install OpenCode from OpenResearch's coding agent settings."
    )
}

/// orx's own copy, else `opencode` on PATH, else the installer's default drop location.
pub fn find_opencode() -> Result<PathBuf> {
    crate::local::harness::managed::installed("opencode")
        .map(|(bin, _)| bin)
        .or_else(|| opencode_candidates().into_iter().next())
        .ok_or_else(not_found)
}

/// Ask the OS for a free loopback port (bind :0, read it back, release).
pub(crate) fn free_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| anyhow!("Could not pick a free port: {e}"))?;
    Ok(listener.local_addr()?.port())
}

/// Where the spawned server's stdout/stderr land (startup diagnostics).
pub fn agent_log_path() -> PathBuf {
    store::data_dir().join("agent-opencode.log")
}

/// Chat-server config; native questions are answered through the dashboard.
/// With orx's MCP server present, native sub-agents are off: delegation goes
/// through orx, which can reach any model.
fn opencode_config_json(
    model: Option<&str>,
    instructions: &str,
    mcp: Option<&crate::local::chat::delegation::McpServer>,
) -> Result<String> {
    let mut cfg = json!({
        "$schema": "https://opencode.ai/config.json",
        "permission": {
            "edit": "allow",
            "bash": "allow",
            "webfetch": "allow",
            "websearch": "allow",
            "read": "allow",
            "glob": "allow",
            "grep": "allow",
            "task": "allow",
            "skill": "allow",
            "lsp": "allow",
            "doom_loop": "allow",
            "external_directory": "allow",
        },
        "instructions": [instructions],
        // A name of orx's own keeps a user's `alphaxiv` server from merging into this one.
        "mcp":{"orx_alphaxiv":{"type":"local", "command":[crate::paths::spawnable_exe()?, "alphaxiv-mcp"], "timeout":300000}},
    });
    if let Some(model) = model {
        cfg["model"] = json!(model);
    }
    cfg["permission"]["orx_alphaxiv_*"] = json!("allow");
    for tool in crate::commands::alphaxiv_mcp::WRITE_TOOLS {
        cfg["permission"][format!("orx_alphaxiv_{tool}")] = json!("ask");
    }
    if let Some(server) = mcp {
        // Side chats and delegates share this file with their parent's
        // worktree, so it names the env vars and each chat's serve child
        // supplies its own values (OpenCode substitutes `{env:…}`).
        let environment: serde_json::Map<String, Value> = server
            .env
            .iter()
            .map(|(name, _)| (name.to_string(), json!(format!("{{env:{name}}}"))))
            .collect();
        cfg["mcp"]["orx"] = json!({
            "type": "local",
            "command": [server.command.as_str(), server.args[0]],
            "environment": environment,
            "enabled": true,
            "timeout": crate::local::chat::delegation::TOOL_TIMEOUT_SECONDS * 1000,
        });
        cfg["permission"]["task"] = json!("deny");
    }
    Ok(serde_json::to_string_pretty(&cfg)?)
}

/// The research playbook: durable project context and skill routing for `orx up`.
/// The playbook template — a literal, GitHub-readable markdown file. Rendered
/// by [`playbook_md`]: the leading HTML comment is stripped and `{token}`
/// placeholders are substituted (project facts, state, skills, and the compute default).
const SYSTEM_PROMPT: &str = include_str!("../../SYSTEM_PROMPT.md");

#[derive(Default)]
pub(super) struct ProjectState {
    experiments: usize,
    runs: usize,
    active_runs: usize,
    compute: Option<super::ComputeTarget>,
    pub(super) instructions: String,
}

impl ProjectState {
    fn load(project_id: &str) -> Result<Self> {
        let store = store::Store::open()?;
        let experiments = store.list_experiments_by_project(project_id)?.len();
        let runs = store.list_runs_by_project(project_id)?;
        let active_runs = runs
            .iter()
            .filter(|run| matches!(run.status.as_str(), "starting" | "running"))
            .count();
        Ok(Self {
            experiments,
            runs: runs.len(),
            active_runs,
            compute: super::compute_default(&store, project_id)?,
            instructions: super::chat::instructions::read(&super::chat::instructions::path())?
                .content,
        })
    }
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

fn project_state_md(project: &LocalProject, state: &ProjectState) -> String {
    if project.is_scratch() {
        return "This chat has **no project** yet: OpenResearch keeps its repository in a \
                temporary folder of its own, and deleting the chat deletes it. When the work \
                is worth keeping, or the user asks to make it a project, run \
                `orx project create --name \"<name>\"` (add `--path <folder>` for a folder \
                other than `~/OpenResearch/<name>`). The user reviews the name and folder in \
                the chat and creates it; the repository then moves there with your commits, \
                and this chat continues in that project with its worktree as it was."
            .to_string();
    }
    let has_run_command = project
        .run_command
        .as_deref()
        .is_some_and(|command| !command.trim().is_empty());
    let run_command = if has_run_command {
        "The fixed run command is configured."
    } else {
        "No fixed run command is configured."
    };

    if state.experiments == 0 && state.runs == 0 {
        let fresh_run_command = if has_run_command {
            "the fixed run command is configured."
        } else {
            "no fixed run command is configured."
        };
        return format!(
            "This is a fresh project: **0 experiments and 0 runs**. The experiment tree is empty \
             and {fresh_run_command}"
        );
    }

    let active = if state.active_runs == 0 {
        "no active runs".to_string()
    } else {
        format!("{} active", plural(state.active_runs, "run", "runs"))
    };
    format!(
        "This project currently has **{}** and **{}** ({active}). {run_command} This is an \
         orientation snapshot; use `orx` when you need live details.",
        plural(state.experiments, "experiment", "experiments"),
        plural(state.runs, "run", "runs"),
    )
}

pub(super) fn playbook_md(project: &LocalProject, state: &ProjectState) -> String {
    let id = &project.id;
    let name = &project.name;
    let publication_line = if project.github_enabled() {
        "- GitHub publication: enabled for experiment visibility; never used for compute transport"
    } else {
        "- GitHub publication: disabled"
    };
    let artifacts = super::files::files_dir(project)
        .to_string_lossy()
        .into_owned();
    let paper_line = project.paper_id.as_deref().map_or(String::new(), |p| {
        let source = if crate::client::is_arxiv_id(crate::client::versionless_id(p)) {
            format!("arXiv {p} (https://arxiv.org/abs/{p})")
        } else {
            format!("{p} ({})", crate::commands::paper::alphaxiv_paper_url(p))
        };
        format!(
            "- Paper: {source} — the paper this project starts from; `orx paper {p}` fetches \
             its report\n"
        )
    });
    // Read fresh on every playbook rewrite, which reaches a live agent only on its
    // next respawn or thread start. `exp run` resolves the default at launch, and
    // the agent is told to omit `--backend`, so a stale prompt still launches there.
    let compute_default = state
        .compute
        .as_ref()
        .map_or(("local".to_string(), None), |target| target.value.clone());
    let compute_default_source = match &state.compute {
        Some(target) if target.project => "this project's default",
        Some(_) => "the machine's default, which this project follows",
        None => "the default `local` backend",
    };
    let (compute_backend, compute_flavor) = &compute_default;
    let flavor_part = compute_flavor
        .as_ref()
        .map_or(String::new(), |flavor| format!(" (`--flavor {flavor}`)"));
    let compute_bullet = format!(
        "- Compute: default target **{compute_backend}**{flavor_part} — \
         {compute_default_source}; load **`orx-compute`** and read `orx compute instructions show` before configuring or launching"
    );
    let folder_line = if project.is_scratch() {
        String::new()
    } else {
        format!(
            "- Project folder: `{}`, the user's own checkout; you work in your worktree\n",
            project.repo_path
        )
    };
    let project_state = project_state_md(project, state);
    let template = SYSTEM_PROMPT
        .split_once("-->\n\n")
        .map(|(_, rest)| rest)
        .unwrap_or(SYSTEM_PROMPT);
    let playbook = template
        .replace("{name}", name)
        .replace("{id}", id)
        .replace("{folder_line}", &folder_line)
        .replace("{publication_line}", publication_line)
        .replace("{paper_line}", &paper_line)
        .replace("{compute_bullet}", &compute_bullet)
        .replace("{artifacts}", &artifacts)
        .replace("{project_state}", &project_state)
        .replace("{chat_format}", CHAT_FORMAT_REL);
    let instructions = state.instructions.trim();
    if instructions.is_empty() {
        return playbook;
    }
    format!(
        "{}\n\n## Your user's OpenResearch instructions\n\n\
         They apply to every OpenResearch project. To change them, write the whole new file and run \
         `orx instructions propose <file>` so the user can approve it; never edit the file yourself.\n\n\
         {instructions}\n",
        playbook.trim_end()
    )
}

/// Keep the files we drop into the checkout out of `git status` / accidental
/// commits via the local-only `.git/info/exclude` (never touches tracked
/// files or the repo's own `.gitignore`). Takes the **hub clone** path — its
/// `.git/info/exclude` is shared by every session worktree (a worktree's own
/// `.git` is just a pointer file). Best-effort.
fn exclude_agent_files(hub: &Path) {
    let Ok(git_dir) = git::common_git_dir(hub) else {
        return;
    };
    let path = git_dir.join("info").join("exclude");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let missing: Vec<&str> = [
        "opencode.json",
        ".openresearch/",
        ".claude/skills/",
        ".opencode/skills/",
        ".agents/skills/",
        ".agents/hooks.json",
        ".cursor/skills/",
        ".orx/latex-templates/",
    ]
    .into_iter()
    .filter(|entry| !existing.lines().any(|l| l.trim() == *entry))
    .collect();
    if missing.is_empty() {
        return;
    }
    let mut block = String::new();
    if !existing.is_empty() && !existing.ends_with('\n') {
        block.push('\n');
    }
    for entry in missing {
        block.push_str(entry);
        block.push('\n');
    }
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, block.as_bytes()));
}

/// Ensure the project's hub clone and this session's private worktree exist,
/// and write the autoresearch playbook into the worktree. Every harness
/// adapter injects this same file (opencode via config `instructions`, Claude
/// Code via `--append-system-prompt`, Codex via `developerInstructions` —
/// legacy exec: first-turn context; Cursor: first-turn pointer at this file). Returns
/// `(workdir, playbook)` — the worktree the harness runs in and the playbook
/// path inside it.
///
/// `session_skills_dir` is the harness's worktree-relative native-skills dir
/// (`.claude/skills`, `.opencode/skills`, `.agents/skills`, `.cursor/skills`); when `Some`, the
/// modular `orx` skills are written there too, fresh alongside the playbook, so
/// the session's own agent auto-loads them with zero drift.
pub fn ensure_playbook(
    project: &LocalProject,
    session_id: &str,
    session_skills_dir: Option<&str>,
) -> Result<(PathBuf, PathBuf)> {
    let workdir = git::ensure_session_worktree(&crate::store::Store::open()?, project, session_id)?;
    let playbook = workdir.join(PLAYBOOK_REL);
    if let Some(parent) = playbook.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
    }
    let project_state = ProjectState::load(&project.id)?;
    std::fs::write(&playbook, playbook_md(project, &project_state))
        .map_err(|e| anyhow!("Could not write {}: {}", playbook.display(), e))?;
    let chat_format = workdir.join(CHAT_FORMAT_REL);
    std::fs::write(&chat_format, CHAT_FORMAT)
        .map_err(|e| anyhow!("Could not write {}: {}", chat_format.display(), e))?;
    // Modular skills, written fresh beside the playbook (same freshness
    // semantics) so this session's agent discovers them natively.
    if let Some(dir) = session_skills_dir {
        super::agent_skills::ensure_session_skills(&workdir, dir)?;
        // Explicit uploads land beside the built-ins; discovered skills stay native.
        super::user_skills::write_into_session(&workdir, dir)?;
    }
    // LaTeX templates the agent copies from, written fresh for the same reason —
    // and independent of the skills dir, since no harness owns them.
    super::latex_templates::write_into_session(&workdir)?;
    // One shared exclude covers every worktree.
    exclude_agent_files(Path::new(&project.repo_path));
    // The playbook points the agent at the artifacts dir — make sure it exists.
    let _ = super::files::ensure_dir(project);
    Ok((workdir, playbook))
}

/// Write the opencode config + the playbook into the session's worktree
/// (self-healing via `ensure_session_worktree` if the cache was wiped).
/// Returns the worktree path plus, when the repo tracks its own
/// `opencode.json` (which we must never clobber — the agent commits and
/// pushes from this worktree), the path of our config to pass via
/// `OPENCODE_CONFIG` instead.
fn write_agent_files(
    project: &LocalProject,
    model: Option<&str>,
    session_id: &str,
    up_port: Option<u16>,
) -> Result<(PathBuf, Option<PathBuf>)> {
    // Source of truth for the session-skills dir is the harness trait.
    use crate::local::harness::Harness;
    let skills_dir = crate::local::harness::opencode::OpenCode.session_skills_dir();
    let (repo, playbook) = ensure_playbook(project, session_id, skills_dir)?;
    let mcp = up_port
        .map(|port| crate::local::chat::delegation::mcp_server(session_id, port))
        .transpose()?;
    let config_override = if git::is_tracked(&repo, "opencode.json") {
        // Out-of-root config: absolute instructions path (no root to anchor it).
        let path = repo
            .join(".openresearch")
            .join("agent")
            .join("opencode.json");
        std::fs::write(
            &path,
            opencode_config_json(model, &playbook.to_string_lossy(), mcp.as_ref())?,
        )
        .map_err(|e| anyhow!("Could not write {}: {}", path.display(), e))?;
        Some(path)
    } else {
        std::fs::write(
            repo.join("opencode.json"),
            opencode_config_json(model, PLAYBOOK_REL, mcp.as_ref())?,
        )
        .map_err(|e| anyhow!("Could not write opencode.json: {e}"))?;
        None
    };
    Ok((repo, config_override))
}

/// Wire status of one serve child for `GET /api/agent/status`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// What a kept server's `owner.json` records: everything [`AgentHost::ensure`] compares to
/// reuse it, and what reaching it takes. The owner directory is owner-only.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resident {
    project_id: String,
    model: Option<String>,
    /// A digest of the `OPENCODE_CONFIG_CONTENT` it started with, which carries provider keys
    /// and endpoints.
    config: Option<String>,
    native_store: NativeStore,
    alphaxiv_signed_in: bool,
    /// [`crate::local::user_skills::fingerprint`] of the catalog the server loaded.
    #[serde(default)]
    skills: Option<u64>,
    binary: ResolvedBinary,
    database: PathBuf,
    base_url: String,
    legacy_v2_api: bool,
    password: String,
}

impl Resident {
    fn endpoint(&self) -> Result<AgentEndpoint> {
        Ok(AgentEndpoint {
            base_url: self.base_url.clone(),
            client: runtime::server_client(&self.password)?,
            legacy_v2_api: self.legacy_v2_api,
        })
    }

    fn owner(&self, session_id: &str) -> Result<Value> {
        Ok(crate::keep::Owner::Agent {
            harness: HARNESS.into(),
            session_id: session_id.into(),
            state: serde_json::to_value(self)?,
        }
        .to_value())
    }
}

struct AgentChild {
    keeper: KeptHandle,
    session_id: String,
    resident: Resident,
    endpoint: AgentEndpoint,
    database: native_store::opencode_database::DatabaseLease,
    /// Held from adoption until the turn it resumes starts, so no update replaces OpenCode
    /// under that turn in between.
    resuming: Option<tokio::sync::RwLockReadGuard<'static, ()>>,
    last_used: std::time::Instant,
}

impl AgentChild {
    fn status(&self) -> AgentStatus {
        AgentStatus {
            running: true,
            port: self.endpoint.port().ok(),
            project_id: Some(self.resident.project_id.clone()),
            session_id: Some(self.session_id.clone()),
            model: self.resident.model.clone(),
        }
    }

    fn alive(&self) -> bool {
        self.keeper.try_wait().is_none()
    }

    async fn stop(&self) -> Result<()> {
        runtime::stop_kept(&self.keeper).await
    }
}

/// Whether any session on the server is working, by OpenCode's own account.
async fn sessions_at_work(endpoint: &AgentEndpoint) -> std::result::Result<bool, ()> {
    let active: Value = endpoint
        .client
        .get(format!("{}/api/session/active", endpoint.base_url))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    let sessions = active["data"].as_object().ok_or(())?;
    Ok(!sessions.is_empty())
}

/// Spawn `opencode serve` in the session's worktree and wait for it to come
/// up healthy.
#[expect(clippy::too_many_arguments)]
async fn spawn_agent(
    project: &LocalProject,
    model: Option<&str>,
    session_id: &str,
    up_port: Option<u16>,
    native_store: NativeStore,
    binary: ResolvedBinary,
    database: native_store::opencode_database::DatabaseLease,
    skills: Option<u64>,
) -> Result<AgentChild> {
    // The clone/worktree setup inside can hit the network; keep it off the
    // async workers.
    let (repo, config_override) = {
        let (project, model) = (project.clone(), model.map(str::to_string));
        let session = session_id.to_string();
        tokio::task::spawn_blocking(move || {
            write_agent_files(&project, model.as_deref(), &session, up_port)
        })
        .await
        .map_err(|e| anyhow!("agent file task failed: {e}"))??
    };
    // Best-effort: the playbook is the real guide; the shim just lets
    // opencode's skill tool surface `orx skill` too.
    if let Err(err) = crate::commands::install_skills::install_opencode_shim().await {
        eprintln!("warning: could not install the orx opencode skill: {err}");
    }
    let mut cmd = crate::process::tokio_command(&binary.path);
    cmd.current_dir(&repo);
    // This orx first on PATH (the agent shells out to plain `orx`), the imported
    // shell environment, and the dashboard's Environment tab vars.
    prepare_chat_env(&mut cmd, model, session_id)?;
    let config = launch_config(&cmd);
    cmd.env("OPENCODE_DB", database.path())
        .env("OPENCODE_DISABLE_AUTOUPDATE", "1");
    // Tag runs the agent launches (`orx exp run`) with this session so they can
    // be explicitly subscribed to. One serve child per session; set after the
    // synced-env loop so it isn't shadowed.
    crate::local::chat::set_chat_session_env(&mut cmd, session_id, "opencode", up_port)?;
    if let Some(port) = up_port {
        for (name, value) in crate::local::chat::delegation::mcp_server(session_id, port)?.env {
            cmd.env(name, value);
        }
    }
    if let Some(config) = &config_override {
        // The repo tracks its own opencode.json; ours rides OPENCODE_CONFIG.
        // Project configs load after OPENCODE_CONFIG and would override our
        // headless permission grants, so they are disabled for this child.
        cmd.env("OPENCODE_CONFIG", config)
            .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1")
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1");
    }
    let owner = crate::keep::Owner::Agent {
        harness: HARNESS.into(),
        session_id: session_id.into(),
        state: Value::Null,
    };
    let (keeper, endpoint, password) = runtime::start_kept_server(&binary, cmd, &owner).await?;
    let resident = Resident {
        project_id: project.id.clone(),
        model: model.map(str::to_string),
        config,
        native_store,
        alphaxiv_signed_in: crate::alphaxiv::signed_in(),
        skills,
        database: database.path().to_path_buf(),
        binary,
        base_url: endpoint.base_url.clone(),
        legacy_v2_api: endpoint.legacy_v2_api,
        password,
    };
    let verified = match model {
        Some(model) => verify_generation_models(&endpoint, model).await,
        None => Ok(()),
    };
    if let Err(error) = verified.and_then(|()| keeper.set_owner(&resident.owner(session_id)?)) {
        if let Err(stop_error) = runtime::stop_kept(&keeper).await {
            eprintln!("orx up: failed to stop OpenCode for {session_id}: {stop_error}");
        }
        return Err(error);
    }
    Ok(AgentChild {
        keeper,
        session_id: session_id.to_string(),
        resident,
        endpoint,
        database,
        resuming: None,
        last_used: std::time::Instant::now(),
    })
}

/// What a permission mode makes ask: everything that changes something in
/// Manual, shell commands and anything outside the worktree in Auto, which orx
/// then reviews, and nothing in Full access.
fn asks(mode: PermissionMode) -> &'static [&'static str] {
    match mode {
        PermissionMode::Ask => &[
            "edit",
            "bash",
            "webfetch",
            "websearch",
            "external_directory",
        ],
        PermissionMode::Auto => &["bash", "external_directory"],
        _ => &[],
    }
}

/// The server's environment: its models, and what its chat's mode asks. The mode
/// rides the inline config, not the worktree's config file, which side chats and
/// delegates share and OpenCode reloads live; a mode switch changes the inline
/// config, which restarts the server.
fn prepare_chat_env(
    cmd: &mut tokio::process::Command,
    model: Option<&str>,
    session_id: &str,
) -> Result<()> {
    use crate::local::harness::{effective_permission_id, permission_mode_for};
    crate::local::local_models::prepare_generation_env(cmd, model)?;
    let stored = crate::store::Store::open()?
        .get_chat_session(session_id)?
        .and_then(|session| session.permission_mode);
    let mode = effective_permission_id("opencode", stored.as_deref())
        .and_then(|id| permission_mode_for("opencode", &id))
        .unwrap_or(PermissionMode::Bypass);
    crate::local::local_models::merge_permission_asks(cmd, asks(mode))
}

/// A digest of the inline config `cmd` passes, so a changed provider key restarts the server
/// without the key being recorded.
fn launch_config(cmd: &tokio::process::Command) -> Option<String> {
    use sha2::{Digest, Sha256};
    cmd.as_std()
        .get_envs()
        .find(|(name, _)| *name == "OPENCODE_CONFIG_CONTENT")
        .and_then(|(_, value)| value)
        .map(|value| format!("{:x}", Sha256::digest(value.as_encoded_bytes())))
}

pub(crate) async fn verify_generation_models(endpoint: &AgentEndpoint, model: &str) -> Result<()> {
    verify_generation_models_with_timeout(endpoint, model, Duration::from_secs(30)).await
}

async fn verify_generation_models_with_timeout(
    endpoint: &AgentEndpoint,
    model: &str,
    timeout: Duration,
) -> Result<()> {
    let path = "/api/agent";
    let mut mismatch = None;
    tokio::time::timeout(timeout, async {
        loop {
            let response: Value = endpoint.client.get(format!("{}{path}", endpoint.base_url))
                .send().await?.error_for_status()?.json().await?;
            let agents = response.get("data").and_then(Value::as_array)
                .ok_or_else(|| anyhow!("OpenCode returned no effective agent configuration"))?;
            if agents.is_empty() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            mismatch = None;
            for name in ["title", "compaction"] {
                let Some(agent) = agents.iter().find(|agent| agent["id"] == name) else {
                    continue;
                };
                let configured = agent.get("model");
                let actual = configured.and_then(|value| Some(format!("{}/{}",
                    value.get("providerID")?.as_str()?, value.get("id")?.as_str()?)));
                if actual.as_deref() != Some(model) {
                    mismatch = Some(name);
                    break;
                }
            }
            if mismatch.is_none() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.map_err(|_| match mismatch {
        Some(name) => anyhow!("OpenCode's effective {name} model does not match the selected model. Check managed OpenCode settings."),
        None => anyhow!("OpenCode agent configuration timed out"),
    })?
}

async fn compact_v2(
    endpoint: &AgentEndpoint,
    native_id: &str,
    provider: &str,
    model: &str,
) -> Result<()> {
    let base = format!("{}/api/session/{native_id}", endpoint.base_url);
    endpoint
        .client
        .post(format!("{base}/model"))
        .json(&json!({"model":{"providerID":provider,"id":model}}))
        .send()
        .await?
        .error_for_status()?;
    let admitted: Value = endpoint
        .client
        .post(format!("{base}/compact"))
        .json(&json!({}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let id = admitted
        .pointer("/data/id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("OpenCode compaction response has no id"))?;
    tokio::time::timeout(COMPACTION_TIMEOUT, async {
        loop {
            let response = endpoint
                .client
                .get(format!("{base}/message/{id}"))
                .send()
                .await?;
            // Admission precedes the durable message projection.
            if response.status() != reqwest::StatusCode::NOT_FOUND {
                let message: Value = response.error_for_status()?.json().await?;
                match message.pointer("/data/status").and_then(Value::as_str) {
                    Some("completed") => return Ok(()),
                    Some("failed") => {
                        return Err(anyhow!(
                            "OpenCode compaction failed: {}",
                            message
                                .pointer("/data/error/message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown error")
                        ))
                    }
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("OpenCode compaction timed out"))?
}

/// Why a summarize attempt did or did not compact in place.
pub(crate) enum SummarizeOutcome {
    Compacted,
    NoServer,
    NoModel,
    ModelChanged,
}

/// The `orx up` opencode host: one serve child per chat session, keyed by the
/// orx session id, each running in that session's worktree. Share as
/// `Arc<AgentHost>` in axum state.
pub struct AgentHost {
    /// Explicit `orx up --model` default when the session has no model.
    pub(crate) model_override: Option<String>,
    /// Serializes ensure() spawns (across all sessions — a spawn is seconds,
    /// and one at a time keeps clone/fetch traffic sane). Never taken by
    /// status()/endpoint_for(), and `inner` is never held across a spawn — a slow
    /// clone or health poll must not block status reads or turn replies.
    spawn_lock: Mutex<()>,
    inner: Mutex<HashMap<String, AgentChild>>,
    up_port: std::sync::OnceLock<u16>,
    starting: std::sync::Mutex<HashMap<String, tokio::sync::watch::Sender<bool>>>,
    stopping: std::sync::atomic::AtomicBool,
}

struct StartupRegistration<'a> {
    host: &'a AgentHost,
    session: &'a str,
}

impl Drop for StartupRegistration<'_> {
    fn drop(&mut self) {
        if let Ok(mut starting) = self.host.starting.lock() {
            starting.remove(self.session);
        }
    }
}

/// How OpenCode settled the session's pending steers when a turn stopped.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct InterruptedSteers {
    /// Delivered into OpenCode's transcript before the stop (record on the stopped turn & forget).
    pub read: Vec<String>,
    /// Confirmed still sitting in OpenCode's inbox after cancel failed.
    pub retained: Vec<String>,
    /// Could not verify delivery or cancellation because OpenCode's export or inbox was unreadable.
    pub unknown: Vec<String>,
    /// First diagnostic error explaining why `unknown` could not be verified.
    pub unknown_reason: Option<String>,
}

impl AgentHost {
    fn selected_model<'a>(&'a self, model: Option<&'a str>) -> Option<&'a str> {
        model.filter(|model| !model.trim().is_empty()).or(self
            .model_override
            .as_deref()
            .filter(|model| !model.trim().is_empty()))
    }

    pub fn new(model_override: Option<String>) -> Self {
        Self {
            model_override,
            spawn_lock: Mutex::new(()),
            inner: Mutex::new(HashMap::new()),
            up_port: std::sync::OnceLock::new(),
            starting: std::sync::Mutex::new(HashMap::new()),
            stopping: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn set_up_port(&self, port: u16) {
        let _ = self.up_port.set(port);
    }

    /// Status of every live child; reaps children that died behind our back.
    pub async fn status(&self) -> Vec<AgentStatus> {
        let mut guard = self.inner.lock().await;
        guard.retain(|_, agent| agent.alive());
        guard.values().map(AgentChild::status).collect()
    }

    pub(crate) async fn endpoint_for(&self, session_id: &str) -> Option<AgentEndpoint> {
        self.server_for(session_id)
            .await
            .map(|(endpoint, _)| endpoint)
    }

    /// The session's live server and its keeper, which a turn checkpoints against.
    pub(crate) async fn server_for(&self, session_id: &str) -> Option<(AgentEndpoint, KeptHandle)> {
        let mut guard = self.inner.lock().await;
        let agent = guard.get_mut(session_id)?;
        if agent.alive() {
            agent.last_used = std::time::Instant::now();
            Some((agent.endpoint.clone(), agent.keeper.clone()))
        } else {
            guard.remove(session_id);
            None
        }
    }

    /// Lets go of what adoption held for a resuming turn once a turn holds it itself.
    pub(crate) async fn release_resume(&self, session_id: &str) {
        if let Some(agent) = self.inner.lock().await.get_mut(session_id) {
            agent.resuming = None;
        }
    }

    pub(crate) async fn resident_model(&self, session_id: &str) -> Option<String> {
        let guard = self.inner.lock().await;
        let agent = guard.get(session_id).filter(|agent| agent.alive())?;
        agent
            .resident
            .model
            .as_ref()
            .filter(|model| !model.trim().is_empty())
            .cloned()
    }

    /// Stops the session's execution and cancels what waits in its inbox, a steer the
    /// execution never read included: orx's own queue holds what runs next. Classifies
    /// each steer in `steers` as already `read` in OpenCode's transcript, `retained` in
    /// OpenCode's inbox (or unknown because OpenCode could not be inspected), or
    /// omitted when confirmed absent from both and safe for orx to requeue.
    pub(crate) async fn interrupt(
        &self,
        session_id: &str,
        native_id: &str,
        steers: &[String],
    ) -> Result<InterruptedSteers> {
        let Some(endpoint) = self.endpoint_for(session_id).await else {
            return Ok(InterruptedSteers::default());
        };
        let stop = async {
            endpoint
                .client
                .post(format!(
                    "{}/api/session/{native_id}/interrupt",
                    endpoint.base_url
                ))
                .timeout(Duration::from_secs(2))
                .json(&json!({}))
                .send()
                .await?
                .error_for_status()?;
            Ok::<_, crate::error::Error>(())
        }
        .await;
        if let Err(error) = stop {
            eprintln!("orx up: stopping OpenCode in chat {session_id}: {error:#}");
        }

        let inbox_url = format!("{}/api/session/{native_id}/inbox", endpoint.base_url);
        let read_inbox = || async {
            let waiting: Value = endpoint
                .client
                .get(&inbox_url)
                .timeout(Duration::from_secs(2))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
                .with_context(|| {
                    format!("Could not read OpenCode's inbox for chat {session_id}")
                })?;
            Ok::<_, crate::error::Error>(
                waiting["data"]
                    .as_array()
                    .ok_or_else(|| {
                        anyhow!("OpenCode's inbox response for chat {session_id} is invalid")
                    })?
                    .iter()
                    .filter_map(|item| item["id"].as_str().map(str::to_owned))
                    .collect::<std::collections::HashSet<String>>(),
            )
        };

        let mut deleted_ids = std::collections::HashSet::new();
        let mut any_cancel_failed = false;
        let to_cancel: Vec<String> = match read_inbox().await {
            Ok(waiting) => waiting.into_iter().collect(),
            Err(error) => {
                eprintln!("orx up: stopping OpenCode in chat {session_id}: {error:#}");
                any_cancel_failed = true;
                steers.iter().map(|s| steer_inbox_id(s)).collect()
            }
        };
        for id in to_cancel {
            match endpoint
                .client
                .delete(format!("{inbox_url}/{id}"))
                .timeout(Duration::from_secs(2))
                .send()
                .await
            {
                Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => {}
                Ok(resp) => match resp.error_for_status() {
                    Ok(_) => {
                        deleted_ids.insert(id);
                    }
                    Err(error) => {
                        any_cancel_failed = true;
                        eprintln!(
                            "orx up: stopping OpenCode in chat {session_id}: Could not cancel OpenCode prompt {id}: {error}"
                        );
                    }
                },
                Err(error) => {
                    any_cancel_failed = true;
                    eprintln!(
                        "orx up: stopping OpenCode in chat {session_id}: Could not cancel OpenCode prompt {id}: {error}"
                    );
                }
            }
        }

        if steers.is_empty() {
            return Ok(InterruptedSteers::default());
        }

        // Re-read the inbox whenever any cancel failed (or initial read failed) so we know
        // which steers actually remain in OpenCode's inbox.
        let mut unknown_reason: Option<String> = None;
        let remaining_inbox = if any_cancel_failed {
            match read_inbox().await {
                Ok(ids) => Some(ids),
                Err(error) => {
                    eprintln!("orx up: stopping OpenCode in chat {session_id}: {error:#}");
                    unknown_reason.get_or_insert_with(|| format!("{error:#}"));
                    None
                }
            }
        } else {
            Some(std::collections::HashSet::new())
        };

        let exported: Option<std::collections::HashSet<String>> = async {
            let export: Value = endpoint
                .client
                .get(format!(
                    "{}{}",
                    endpoint.base_url,
                    endpoint.v2_export_path(native_id)
                ))
                .timeout(Duration::from_secs(2))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
                .with_context(|| {
                    format!("Could not read OpenCode's transcript for chat {session_id}")
                })?;
            Ok::<_, crate::error::Error>(
                export["data"]["messages"]
                    .as_array()
                    .ok_or_else(|| {
                        anyhow!("OpenCode's transcript response for chat {session_id} is invalid")
                    })?
                    .iter()
                    .filter_map(|message| message["id"].as_str().map(str::to_owned))
                    .collect(),
            )
        }
        .await
        .map_err(|error| {
            eprintln!("orx up: stopping OpenCode in chat {session_id}: {error:#}");
            unknown_reason.get_or_insert_with(|| format!("{error:#}"));
            error
        })
        .ok();

        let mut outcome = InterruptedSteers::default();
        for steer in steers {
            let inbox_id = steer_inbox_id(steer);
            if exported.as_ref().is_some_and(|ids| ids.contains(&inbox_id)) {
                outcome.read.push(steer.clone());
                continue;
            }
            // A 200/204 DELETE proves OpenCode removed the steer before delivering it.
            if deleted_ids.contains(&inbox_id) {
                continue;
            }
            if remaining_inbox
                .as_ref()
                .is_some_and(|ids| ids.contains(&inbox_id))
            {
                outcome.retained.push(steer.clone());
                continue;
            }
            let absent_from_export = exported
                .as_ref()
                .is_some_and(|ids| !ids.contains(&inbox_id));
            let absent_from_inbox = remaining_inbox
                .as_ref()
                .is_some_and(|ids| !ids.contains(&inbox_id));
            if absent_from_export && absent_from_inbox {
                continue;
            }
            outcome.unknown.push(steer.clone());
        }
        if !outcome.unknown.is_empty() {
            outcome.unknown_reason = unknown_reason;
        }
        Ok(outcome)
    }

    pub fn start_reaper(self: &std::sync::Arc<Self>) {
        let host = std::sync::Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(crate::local::agent_lifecycle::REAPER_INTERVAL).await;
                let Some(host) = host.upgrade() else {
                    break;
                };
                host.reap_idle_at(
                    std::time::Instant::now(),
                    crate::local::agent_lifecycle::IdlePolicy::current(),
                )
                .await;
            }
        });
    }

    /// Stops servers unused past `policy` while OpenCode reports no session at work, which
    /// includes one paused on a prompt. The next message respawns and resumes the chat.
    async fn reap_idle_at(
        &self,
        now: std::time::Instant,
        policy: crate::local::agent_lifecycle::IdlePolicy,
    ) {
        let candidates: Vec<_> = self
            .inner
            .lock()
            .await
            .iter()
            .filter(|(_, agent)| agent.resuming.is_none() && agent.alive())
            .map(|(id, agent)| {
                let age = now.saturating_duration_since(agent.last_used);
                (id.clone(), agent.last_used, age, agent.endpoint.clone())
            })
            .filter(|(.., age, _)| *age >= crate::local::agent_lifecycle::MIN_IDLE_BEFORE_LIMIT)
            .collect();
        let mut idle = Vec::new();
        for (id, used, age, endpoint) in candidates {
            // An unanswered check keeps the server; the next tick asks again.
            let turn = store::Store::open().and_then(|store| store.chat_turn_leased(&id));
            if matches!(turn, Ok(false)) && sessions_at_work(&endpoint).await == Ok(false) {
                idle.push((id, used, age));
            }
        }
        let over_limit = policy.over_limit(&idle.iter().map(|(.., age)| *age).collect::<Vec<_>>());
        for (index, (id, used, age)) in idle.into_iter().enumerate() {
            if age < policy.idle_timeout && !over_limit.contains(&index) {
                continue;
            }
            let agent = {
                let mut inner = self.inner.lock().await;
                if inner.get(&id).is_none_or(|agent| agent.last_used != used) {
                    continue;
                }
                inner.remove(&id)
            };
            if let Some(agent) = agent {
                eprintln!(
                    "orx up: stopping idle OpenCode server session={id} idle_s={}",
                    age.as_secs()
                );
                if let Err(error) = agent.stop().await {
                    eprintln!("orx up: failed to stop idle OpenCode for {id}: {error}");
                }
            }
        }
    }

    pub(crate) async fn retire_idle_children(&self) -> Result<()> {
        let mut children = self.inner.lock().await;
        for session in children.keys().cloned().collect::<Vec<_>>() {
            if let Some(agent) = children.get(&session) {
                agent.stop().await.with_context(|| {
                    format!("Could not stop the idle OpenCode server for chat {session}")
                })?;
                children.remove(&session);
            }
        }
        Ok(())
    }

    pub(crate) async fn compact(
        &self,
        project: &LocalProject,
        session_id: &str,
        native_id: &str,
        model: Option<&str>,
    ) -> Result<()> {
        let operation = async {
            let _in_use = crate::local::harness::managed::OPENCODE_IN_USE.read().await;
            match self.summarize(session_id, native_id, model).await? {
                SummarizeOutcome::Compacted => return Ok(()),
                SummarizeOutcome::NoModel => {
                    return Err(anyhow!(
                        "Select an OpenCode model before compacting this chat"
                    ));
                }
                SummarizeOutcome::NoServer | SummarizeOutcome::ModelChanged => {}
            }
            let resident_model = self.resident_model(session_id).await;
            let model = self.selected_model(model).or(resident_model.as_deref());
            let model = model
                .filter(|model| {
                    model.split_once('/').is_some_and(|(provider, id)| {
                        !provider.trim().is_empty() && !id.trim().is_empty()
                    })
                })
                .ok_or_else(|| anyhow!("Select an OpenCode model before compacting this chat"))?;
            let saved_id = native_id.to_string();
            let native =
                tokio::task::spawn_blocking(move || native_store::opencode_session(&saved_id))
                    .await
                    .map_err(|error| anyhow!("OpenCode session lookup failed: {error}"))??
                    .ok_or_else(|| {
                        anyhow!("OpenCode's saved session is missing — cannot compact this chat")
                    })?;
            let binary = resolve_binary().await?;
            let (progress, _) = tokio::sync::watch::channel(String::new());
            self.ensure(
                project,
                session_id,
                Some(model),
                ResolvedRuntime {
                    binary,
                    database: native.path,
                    store: native.store,
                },
                progress,
            )
            .await?;
            match self.summarize(session_id, native_id, Some(model)).await? {
                SummarizeOutcome::Compacted => Ok(()),
                SummarizeOutcome::NoServer => Err(anyhow!("OpenCode stopped during compaction")),
                SummarizeOutcome::NoModel | SummarizeOutcome::ModelChanged => Err(anyhow!(
                    "OpenCode could not restore the selected compaction model"
                )),
            }
        };
        match tokio::time::timeout(COMPACTION_TIMEOUT, operation).await {
            Ok(result) => result,
            Err(_) => {
                self.kill_session(session_id).await;
                Err(anyhow!(
                    "OpenCode did not finish compacting within {}s",
                    COMPACTION_TIMEOUT.as_secs()
                ))
            }
        }
    }

    /// Ask opencode to summarize (compact) a session in place.
    pub(crate) async fn summarize(
        &self,
        session_id: &str,
        native_id: &str,
        model: Option<&str>,
    ) -> Result<SummarizeOutcome> {
        let Some(endpoint) = self.endpoint_for(session_id).await else {
            return Ok(SummarizeOutcome::NoServer);
        };
        // Native compaction can retain the model already bound to its resident process.
        let resident_model = self.resident_model(session_id).await;
        let model = self.selected_model(model).or(resident_model.as_deref());
        let Some((provider, model_id)) = model
            .and_then(|model| model.split_once('/'))
            .filter(|(provider, id)| !provider.trim().is_empty() && !id.trim().is_empty())
        else {
            return Ok(SummarizeOutcome::NoModel);
        };
        if resident_model.as_deref() != model {
            return Ok(SummarizeOutcome::ModelChanged);
        }
        verify_generation_models(&endpoint, model.unwrap_or_default()).await?;
        compact_v2(&endpoint, native_id, provider, model_id).await?;
        Ok(SummarizeOutcome::Compacted)
    }

    /// Spawn (or reuse) the opencode server for this session. Idempotent when
    /// the session's server is already alive; a dead child is replaced.
    pub async fn ensure(
        &self,
        project: &LocalProject,
        session_id: &str,
        model: Option<&str>,
        runtime: ResolvedRuntime,
        progress: tokio::sync::watch::Sender<String>,
    ) -> Result<AgentStatus> {
        let _spawning = self.spawn_lock.lock().await;
        if self.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(anyhow!("OpenCode is shutting down"));
        }
        let (sender, mut cancel) = tokio::sync::watch::channel(false);
        self.starting
            .lock()
            .map_err(|_| anyhow!("OpenCode startup lock failed"))?
            .insert(session_id.to_string(), sender);
        let _registration = StartupRegistration {
            host: self,
            session: session_id,
        };
        let cancelled = cancel.clone();
        tokio::select! {
            result = self.ensure_started(project, session_id, model, runtime, progress, &cancelled) => result,
            _ = cancel.changed() => Err(anyhow!("OpenCode startup was cancelled")),
        }
    }

    async fn ensure_started(
        &self,
        project: &LocalProject,
        session_id: &str,
        model: Option<&str>,
        runtime: ResolvedRuntime,
        progress: tokio::sync::watch::Sender<String>,
        cancelled: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<AgentStatus> {
        let ResolvedRuntime {
            binary,
            database: database_path,
            store: native_store,
        } = runtime;
        let model = self.selected_model(model);
        let database_path = native_store::opencode_database::normalize_path(&database_path)?;
        let mut current = crate::process::tokio_command(&binary.path);
        prepare_chat_env(&mut current, model, session_id)?;
        let config = launch_config(&current);
        let skills = tokio::task::spawn_blocking(|| {
            use crate::local::harness::Harness;
            crate::local::user_skills::fingerprint(crate::local::harness::opencode::OpenCode.id())
        })
        .await
        .map_err(|error| anyhow!("skill catalog task failed: {error}"))?;
        {
            let mut guard = self.inner.lock().await;
            if let Some(agent) = guard.get_mut(session_id) {
                agent.last_used = std::time::Instant::now();
                let resident = &agent.resident;
                if resident.project_id == project.id
                    && resident.alphaxiv_signed_in == crate::alphaxiv::signed_in()
                    && !crate::local::user_skills::changed(resident.skills, skills)
                    && resident.native_store == native_store
                    && resident.binary == binary
                    && agent.database.path() == database_path
                    && resident.model.as_deref() == model
                    && resident.config == config
                    && agent.alive()
                {
                    let status = agent.status();
                    let endpoint = agent.endpoint.clone();
                    drop(guard);
                    if let Some(model) = model {
                        verify_generation_models(&endpoint, model).await?;
                    }
                    return Ok(status);
                }
            }
            if let Some(old) = guard.remove(session_id) {
                if let Err(error) = old.stop().await {
                    eprintln!("orx up: failed to stop stale OpenCode for {session_id}: {error}");
                }
            }
        }
        // A binary replacement invalidates every owned child using this database.
        {
            let mut guard = self.inner.lock().await;
            let stale: Vec<String> = guard
                .iter()
                .filter(|(_, child)| {
                    child.database.path() == database_path && child.resident.binary != binary
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale {
                if let Some(child) = guard.remove(&id) {
                    child.stop().await?;
                }
            }
        }
        let database =
            runtime::prepare_database_with_progress(&binary, &database_path, |message| {
                progress.send_replace(message.to_string());
            })
            .await?;
        // inner released: status()/port reads keep answering while the spawn
        // (clone/fetch + health poll) is in flight instead of hanging.
        let agent = spawn_agent(
            project,
            model,
            session_id,
            self.up_port.get().copied(),
            native_store,
            binary,
            database,
            skills,
        )
        .await?;
        let mut inner = self.inner.lock().await;
        if *cancelled.borrow() || self.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            if let Err(error) = agent.stop().await {
                eprintln!("orx up: failed to stop cancelled OpenCode for {session_id}: {error}");
            }
            return Err(anyhow!("OpenCode startup was cancelled"));
        }
        let status = agent.status();
        inner.insert(session_id.to_string(), agent);
        Ok(status)
    }

    /// Takes back a server a previous `orx up` kept for `adoption.session_id`: it answers again,
    /// holds its database lease, and from here on is reused, restarted and stopped like one this
    /// host started.
    pub(crate) async fn adopt(&self, adoption: crate::local::harness::Adoption) -> Result<()> {
        let session_id = adoption.session_id;
        let resident: Resident = serde_json::from_value(adoption.state).map_err(|error| {
            anyhow!("The OpenCode server kept for chat {session_id} has no usable record: {error}")
        })?;
        let mut kept = crate::keep::attach(&adoption.keep_id).await?;
        drop(kept.take_stdout());
        let keeper = kept.handle();
        let mut endpoint = resident.endpoint()?;
        let deadline = tokio::time::Instant::now() + ADOPT_TIMEOUT;
        let answered = tokio::time::timeout_at(deadline, async {
            while keeper.try_wait().is_none() {
                if endpoint.check_health(deadline).await.unwrap_or(false) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            false
        })
        .await
        .unwrap_or(false);
        if !answered {
            return Err(anyhow!(
                "The OpenCode server kept for chat {session_id} no longer answers at {}",
                resident.base_url
            ));
        }
        let path = resident.database.clone();
        let database = tokio::task::spawn_blocking(move || {
            native_store::opencode_database::DatabaseLease::acquire(&path, 2)
        })
        .await??;
        if database.requires_migration() {
            return Err(anyhow!(
                "OpenCode database {} needs an upgrade its kept server cannot run",
                database.path().display()
            ));
        }
        let resuming = match adoption.resume_at {
            Some(_) => Some(crate::local::harness::managed::OPENCODE_IN_USE.read().await),
            None => None,
        };
        let mut inner = self.inner.lock().await;
        if self.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(anyhow!("OpenCode is shutting down"));
        }
        if inner.contains_key(&session_id) {
            return Err(anyhow!("Chat {session_id} already has an OpenCode server"));
        }
        inner.insert(
            session_id.clone(),
            AgentChild {
                keeper,
                session_id,
                resident,
                endpoint,
                database,
                resuming,
                last_used: std::time::Instant::now(),
            },
        );
        Ok(())
    }

    /// Kill and reap one session's child (on session delete). No-op when the
    /// session has none.
    pub async fn kill_session(&self, session_id: &str) {
        if let Ok(mut starting) = self.starting.lock() {
            if let Some(cancel) = starting.remove(session_id) {
                let _ = cancel.send(true);
            }
        }
        if let Some(agent) = self.inner.lock().await.remove(session_id) {
            if let Err(error) = agent.stop().await {
                eprintln!("orx up: failed to stop OpenCode for {session_id}: {error}");
            }
        }
    }

    /// Stops every server, except while this server hands them to the next.
    pub async fn shutdown(&self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut starting) = self.starting.lock() {
            for (_, cancel) in starting.drain() {
                let _ = cancel.send(true);
            }
        }
        for (session_id, agent) in self.inner.lock().await.drain() {
            if let Err(error) = agent.stop().await {
                eprintln!("orx up: failed to stop OpenCode for {session_id}: {error}");
            }
        }
    }
}
