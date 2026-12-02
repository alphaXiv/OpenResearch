//! Local experiment creation — slug, branch, row. Used by
//! `orx create-experiment` through the local execution plane.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::error::{anyhow, Result};
use crate::store::{now_ms, Store};

use super::git;
use super::model::{LocalExperiment, LocalProject};
use super::slugify;

/// First free slug within the project: `base`, `base-2`, `base-3`, …
fn unique_slug(store: &Store, project: &LocalProject, base: &str) -> Result<String> {
    let mut taken: HashSet<String> = store
        .list_experiments_by_project(&project.id)?
        .into_iter()
        .map(|e| e.slug)
        .collect();
    for branch in git::local_branches(Path::new(&project.repo_path))? {
        if let Some(slug) = branch.strip_prefix("orx/") {
            taken.insert(slug.to_string());
        }
    }
    if !taken.contains(base) {
        return Ok(base.to_string());
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}-{n}");
        if !taken.contains(&candidate) {
            return Ok(candidate);
        }
        n += 1;
    }
}

/// The project's active root experiment (parent NULL) — oldest first when several
/// exist. `None` on a fresh project: the tree starts empty and the first
/// no-parent create becomes the baseline. CLI creates without a parent attach
/// here once a root exists (pass `--baseline` to add another root).
pub fn project_root(store: &Store, project_id: &str) -> Result<Option<LocalExperiment>> {
    // list is ordered created_at ASC, so `find` picks the oldest root.
    Ok(store
        .list_experiments_by_project(project_id)?
        .into_iter()
        .find(|e| e.parent_experiment_id.is_none() && !e.archived))
}

/// Warning for pre-orx/<slug>-baseline rows: roots created before baselines
/// got their own branch ride the project's base branch, so that branch is an
/// immutable experiment node. `None` for experiments created since.
pub fn legacy_root_warning(project: &LocalProject, experiment: &LocalExperiment) -> Option<String> {
    (experiment.parent_experiment_id.is_none() && experiment.branch_name == project.baseline_branch)
        .then(|| {
            format!(
                "warning: root experiment {} rides the project's base branch '{}' \
                 (created before baselines got their own orx/* branch). Treat '{}' \
                 as immutable — publish READMEs/notebooks elsewhere, or recreate the \
                 tree with `orx create-experiment --baseline`.",
                experiment.id, project.baseline_branch, project.baseline_branch
            )
        })
}

#[derive(Clone, Copy)]
pub enum ArchiveDirection {
    Ancestors,
    Descendants,
    Only,
    Region,
    TaskRegion,
}

pub fn set_archived(
    store: &mut Store,
    id: &str,
    direction: ArchiveDirection,
    archived: bool,
) -> Result<Vec<String>> {
    let selected = store
        .get_local_experiment(id)?
        .ok_or_else(|| anyhow!("Experiment {id} not found."))?;
    let experiments = store.list_experiments_by_project(&selected.project_id)?;
    let ids = archive_ids(&experiments, &selected, direction);
    store.set_experiments_archived(&ids, archived)
}

fn archive_ids(
    experiments: &[LocalExperiment],
    selected: &LocalExperiment,
    direction: ArchiveDirection,
) -> Vec<String> {
    match direction {
        ArchiveDirection::Only => vec![selected.id.clone()],
        ArchiveDirection::Region | ArchiveDirection::TaskRegion => {
            let in_scope = |experiment: &LocalExperiment| {
                !matches!(direction, ArchiveDirection::TaskRegion)
                    || selected.chat_session_id.is_some()
                        && experiment.chat_session_id == selected.chat_session_id
            };
            if !selected.archived || !in_scope(selected) {
                return Vec::new();
            }
            let by_id: HashMap<_, _> = experiments.iter().map(|e| (e.id.as_str(), e)).collect();
            let mut root = selected;
            while let Some(parent) = root
                .parent_experiment_id
                .as_deref()
                .and_then(|id| by_id.get(id))
            {
                if !parent.archived || !in_scope(parent) {
                    break;
                }
                root = parent;
            }
            let mut children: HashMap<&str, Vec<&LocalExperiment>> = HashMap::new();
            for experiment in experiments {
                if let Some(parent) = experiment.parent_experiment_id.as_deref() {
                    children.entry(parent).or_default().push(experiment);
                }
            }
            let mut ids = Vec::new();
            let mut stack = vec![root];
            while let Some(experiment) = stack.pop() {
                ids.push(experiment.id.clone());
                if let Some(next) = children.get(experiment.id.as_str()) {
                    stack.extend(
                        next.iter()
                            .copied()
                            .filter(|child| child.archived && in_scope(child)),
                    );
                }
            }
            ids
        }
        ArchiveDirection::Ancestors => {
            let by_id: HashMap<_, _> = experiments.iter().map(|e| (e.id.as_str(), e)).collect();
            let mut ids = Vec::new();
            let mut parent = selected.parent_experiment_id.as_deref();
            while let Some(id) = parent {
                let Some(experiment) = by_id.get(id) else {
                    break;
                };
                ids.push(experiment.id.clone());
                parent = experiment.parent_experiment_id.as_deref();
            }
            ids
        }
        ArchiveDirection::Descendants => {
            let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
            for experiment in experiments {
                if let Some(parent) = experiment.parent_experiment_id.as_deref() {
                    children.entry(parent).or_default().push(&experiment.id);
                }
            }
            let mut ids = Vec::new();
            let mut stack = vec![selected.id.as_str()];
            while let Some(id) = stack.pop() {
                if let Some(next) = children.get(id) {
                    for child in next {
                        ids.push((*child).to_string());
                        stack.push(*child);
                    }
                }
            }
            ids
        }
    }
}

pub struct DeletedExperiment {
    pub experiment: LocalExperiment,
    pub runs: usize,
    /// The deleted branch's last commit, for recovery.
    pub branch_commit: Option<String>,
}

/// Permanently delete a childless experiment with no active runs: its `orx/` branch, its runs
/// and their local artifacts; their remote dirs are queued for removal. Safe to retry.
pub fn delete_experiment(store: &Store, id: &str) -> Result<DeletedExperiment> {
    let experiment = store
        .get_local_experiment(id)?
        .ok_or_else(|| anyhow!("Experiment {id} not found."))?;
    let project = store
        .get_local_project(&experiment.project_id)?
        .ok_or_else(|| anyhow!("Project {} not found.", experiment.project_id))?;
    // Legacy roots ride the project's base branch, which is never an experiment's to delete.
    let owns_branch = experiment.branch_name.starts_with("orx/")
        && experiment.branch_name != project.baseline_branch
        && !store
            .list_experiments_by_project(&project.id)?
            .iter()
            .any(|other| other.id != experiment.id && other.branch_name == experiment.branch_name);
    let runs = store.list_runs_by_experiment(id)?.len();
    let branch = &experiment.branch_name;
    let mut branch_commit = None;
    let deleted = store.delete_local_experiment(id, || {
        if owns_branch {
            branch_commit = git::delete_branch(Path::new(&project.repo_path), branch)
                .map_err(|error| anyhow!("Could not delete branch {branch}: {error}"))?;
        }
        Ok(())
    });
    if let Err(error) = deleted {
        // The branch and its reflog are gone, so a retry could not report its commit.
        return Err(match &branch_commit {
            Some(sha) => anyhow!(
                "{error} Branch {branch} was already deleted; restore it with `git branch {branch} {sha}`."
            ),
            None => error,
        });
    }
    Ok(DeletedExperiment {
        experiment,
        runs,
        branch_commit,
    })
}

/// Re-parent an experiment under `parent`, or make it a root when `None`.
/// Returns the pre-move row.
pub fn move_experiment(store: &Store, id: &str, parent: Option<&str>) -> Result<LocalExperiment> {
    // Deletes hold this lock exclusively, so a node can't gain a child mid-delete.
    store.with_run_artifacts_shared(|| move_experiment_locked(store, id, parent))
}

fn move_experiment_locked(
    store: &Store,
    id: &str,
    parent: Option<&str>,
) -> Result<LocalExperiment> {
    // Concurrent moves must not both pass the cycle check against the same tree.
    let tx = store.begin_immediate()?;
    let selected = store
        .get_local_experiment(id)?
        .ok_or_else(|| anyhow!("Experiment {id} not found."))?;
    let project = store
        .get_local_project(&selected.project_id)?
        .ok_or_else(|| anyhow!("Project {} not found.", selected.project_id))?;
    let experiments = store.list_experiments_by_project(&project.id)?;
    check_move(&experiments, &project, &selected, parent)?;
    store.set_experiment_parent(&selected.id, parent)?;
    tx.commit()?;
    Ok(selected)
}

fn check_move(
    experiments: &[LocalExperiment],
    project: &LocalProject,
    selected: &LocalExperiment,
    parent: Option<&str>,
) -> Result<()> {
    if selected.parent_experiment_id.as_deref() == parent {
        return Err(match parent {
            Some(parent) => anyhow!("Experiment {} is already under {parent}.", selected.id),
            None => anyhow!("Experiment {} is already a root.", selected.id),
        });
    }
    let Some(parent) = parent else {
        return Ok(());
    };
    // A child on the base branch would lose the legacy-root warning and invert its diff.
    if selected.branch_name == project.baseline_branch {
        return Err(anyhow!(
            "Experiment {} rides the project's base branch '{}', so it must stay a root.",
            selected.id,
            project.baseline_branch
        ));
    }
    if !experiments.iter().any(|e| e.id == parent) {
        return Err(anyhow!(
            "Parent experiment {parent} not found in this experiment's project. \
             Choose an experiment id from `orx project view {}`.",
            project.id
        ));
    }
    let descendants = archive_ids(experiments, selected, ArchiveDirection::Descendants);
    if parent == selected.id || descendants.iter().any(|id| id == parent) {
        return Err(anyhow!(
            "Cannot move experiment {} under itself or one of its descendants.",
            selected.id
        ));
    }
    Ok(())
}

/// The command a launch would run: the experiment's own, else the project default.
pub fn effective_run_command<'a>(
    experiment: &'a LocalExperiment,
    project_command: Option<&'a str>,
) -> Option<&'a str> {
    Some(experiment.run_command.as_str())
        .filter(|c| !c.trim().is_empty())
        .or_else(|| project_command.filter(|c| !c.trim().is_empty()))
}

/// Create a local experiment. Every node gets its own `orx/<slug>` branch:
/// a child forks off its parent's tip, a baseline/root off
/// the project's base branch. The base branch itself is never an experiment
/// node — it stays mutable (README, notebooks, publication surface) while
/// `orx/*` branches hold the experiment nodes' recorded code.
pub fn create_experiment(
    store: &Store,
    project: &LocalProject,
    parent: Option<&LocalExperiment>,
    slug: Option<&str>,
    title: Option<String>,
    description: Option<String>,
    run_command: Option<String>,
) -> Result<LocalExperiment> {
    // Deletes hold this lock exclusively, so neither the project nor the parent can be deleted before insert.
    store.with_run_artifacts_shared(|| {
        let project = store
            .get_local_project(&project.id)?
            .ok_or_else(|| anyhow!("Project {} no longer exists.", project.id))?;
        let parent = match parent {
            Some(p) => Some(
                store
                    .get_local_experiment(&p.id)?
                    .ok_or_else(|| anyhow!("Parent experiment {} no longer exists.", p.id))?,
            ),
            None => None,
        };
        create_experiment_locked(
            store,
            &project,
            parent.as_ref(),
            slug,
            title,
            description,
            run_command,
        )
    })
}

fn create_experiment_locked(
    store: &Store,
    project: &LocalProject,
    parent: Option<&LocalExperiment>,
    slug: Option<&str>,
    title: Option<String>,
    description: Option<String>,
    run_command: Option<String>,
) -> Result<LocalExperiment> {
    if let Some(p) = parent {
        if p.project_id != project.id {
            return Err(anyhow!(
                "Parent experiment {} belongs to a different project.",
                p.id
            ));
        }
    }
    let base = match slug {
        Some(s) => slugify(s),
        None => slugify(title.as_deref().unwrap_or("experiment")),
    };
    let slug = unique_slug(store, project, &base)?;

    let repo = Path::new(&project.repo_path);
    let fork_point = parent
        .map(|p| p.branch_name.as_str())
        .unwrap_or(&project.baseline_branch);
    let branch_name = format!("orx/{slug}");
    git::create_experiment_branch(repo, fork_point, &branch_name)?;

    // Inherit: explicit > parent's command > project default > "".
    let run_command = run_command
        .filter(|c| !c.trim().is_empty())
        .or_else(|| {
            parent
                .map(|p| p.run_command.clone())
                .filter(|c| !c.trim().is_empty())
        })
        .or_else(|| project.run_command.clone())
        .unwrap_or_default();

    let now = now_ms();
    let experiment = LocalExperiment {
        id: uuid::Uuid::new_v4().to_string(),
        project_id: project.id.clone(),
        parent_experiment_id: parent.map(|p| p.id.clone()),
        slug,
        branch_name,
        title,
        description,
        run_command,
        agent_status: "idle".to_string(),
        created_at: now,
        updated_at: now,
        chat_session_id: crate::local::chat::launching_chat_session(),
        archived: false,
    };
    store.create_local_experiment(&experiment)?;
    Ok(experiment)
}
