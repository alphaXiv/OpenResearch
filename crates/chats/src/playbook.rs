use std::path::{Path, PathBuf};

use agents::opencode::host::PLAYBOOK_REL;
use projects::git;
use store::LocalProject;
use system::error::{anyhow, Result};

const CHAT_FORMAT_REL: &str = ".openresearch/agent/chat-format.md";
pub const CHAT_FORMAT: &str = include_str!("../../../agent-playbook/chat-format.md");

const SYSTEM_PROMPT: &str = include_str!("../../../SYSTEM_PROMPT.md");
const SWARM_DIRECTOR_SKILL: &str =
    include_str!("../../../agent-skills/orx-swarm-director/SKILL.md");

#[derive(Default)]
pub struct ProjectState {
    experiments: usize,
    runs: usize,
    active_runs: usize,
    compute: Option<projects::ComputeTarget>,
    pub instructions: String,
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
            compute: projects::compute_default(&store, project_id)?,
            instructions: crate::instructions::read(&crate::instructions::path())?.content,
        })
    }
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

fn project_state_md(project: &LocalProject, state: &ProjectState) -> String {
    if project.is_scratch() {
        return "This chat has **no project** yet: OpenResearch keeps its repository in a \
                temporary folder of its own, and deleting the chat deletes it. The user \
                decides when the work is worth keeping and saves it as a project from the \
                chat; the repository then moves to the folder they choose with your commits, \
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

pub fn playbook_md(project: &LocalProject, state: &ProjectState) -> String {
    let id = &project.id;
    let name = &project.name;
    let publication_line = if project.github_enabled() {
        "- GitHub publication: enabled for experiment visibility; never used for compute transport"
    } else {
        "- GitHub publication: disabled"
    };
    let artifacts = projects::files::files_dir(project)
        .to_string_lossy()
        .into_owned();
    let paper_line = project.paper_id.as_deref().map_or(String::new(), |p| {
        let source = if account::papers::is_arxiv_id(account::papers::versionless_id(p)) {
            format!("arXiv {p} (https://arxiv.org/abs/{p})")
        } else {
            format!("{p} ({})", account::papers::alphaxiv_paper_url(p))
        };
        format!(
            "- Paper: {source} — the paper this project starts from; `orx paper {p}` fetches \
             its report\n"
        )
    });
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

fn append_director_playbook(playbook: String, swarm: &store::StoredSwarm) -> String {
    let mut facts = vec![
        format!(
            "- Swarm: **{}** (`{}` · status: `{}`)",
            swarm.title, swarm.id, swarm.status
        ),
        format!("- Goal: {}", swarm.goal.trim()),
    ];
    if let Some(backend) = swarm.config.compute_backend.as_deref() {
        facts.push(format!("- Compute backend: `{backend}`"));
    }
    if let Some(cap) = swarm.config.max_concurrent_runs {
        facts.push(format!("- Max concurrent runs: {cap}"));
    }
    if let Some(ms) = swarm.config.time_limit_ms {
        facts.push(format!("- Time limit: {} min", (ms / 60_000).max(1)));
    }
    if let Some(usd) = swarm.config.spend_limit_usd {
        facts.push(format!("- Agent spend limit: ${usd:.2}"));
    }
    if let Some(usd) = swarm.config.compute_spend_limit_usd {
        facts.push(format!("- Compute spend limit: ${usd:.2}"));
    }
    let body = projects::user_skills::strip_frontmatter(SWARM_DIRECTOR_SKILL)
        .unwrap_or(SWARM_DIRECTOR_SKILL)
        .trim();
    format!(
        "{}\n\n## Active Swarm Context\n\n{}\n\n{body}\n",
        playbook.trim_end(),
        facts.join("\n"),
    )
}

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

pub fn ensure_playbook(
    project: &LocalProject,
    session_id: &str,
    session_skills_dir: Option<&str>,
) -> Result<(PathBuf, PathBuf)> {
    let store = store::Store::open()?;
    let workdir = git::ensure_session_worktree(&store, project, session_id)?;
    let playbook = workdir.join(PLAYBOOK_REL);
    if let Some(parent) = playbook.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
    }
    let project_state = ProjectState::load(&project.id)?;
    let mut rendered = playbook_md(project, &project_state);
    if store.ui_state()?.execution_route.is_some() {
        rendered.push_str(
            "\n\nMain chat only: own research design, metric selection, algorithm changes and result interpretation. \
             Delegate environment and data setup, launch, routine diagnostics and all experiment dashboard work \
             (plan, signals, charts, patterns, verification and live repairs) via `delegate` with model `experiment-executor`, \
             shared worktree and a stable clientRequestId. This overrides generic model selection. \
             Pass only IDs (experiment, parent and run when known), metrics, workload changes, constraints and authorization. \
             Bundle dashboard work with the launch. Reuse the same executor via `send` for follow-up checks or repairs \
             if its route still matches. Do not duplicate its log reading or launch. Report an unavailable route instead of switching providers. \
             Monitoring alone never authorizes launch. Delegates must not re-delegate this work.\n",
        );
    }
    if let Some(swarm) = store.get_swarm_by_companion_session(session_id)? {
        rendered = append_director_playbook(rendered, &swarm);
    }
    std::fs::write(&playbook, rendered)
        .map_err(|e| anyhow!("Could not write {}: {}", playbook.display(), e))?;
    let chat_format = workdir.join(CHAT_FORMAT_REL);
    std::fs::write(&chat_format, CHAT_FORMAT)
        .map_err(|e| anyhow!("Could not write {}: {}", chat_format.display(), e))?;
    if let Some(dir) = session_skills_dir {
        projects::agent_skills::ensure_session_skills(&workdir, dir)?;
        projects::user_skills::write_into_session(&workdir, dir)?;
    }
    projects::latex_templates::write_into_session(&workdir)?;
    exclude_agent_files(Path::new(&project.repo_path));
    let _ = projects::files::ensure_dir(project);
    Ok((workdir, playbook))
}
