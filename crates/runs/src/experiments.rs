use std::collections::{HashMap, HashSet};
use std::path::Path;

use store::Store;
use system::error::{anyhow, Result};
use system::now_ms;

use crate::db::RunsDb;
use projects::git::Repo;
use store::{LocalExperiment, LocalProject};
use system::paths::slugify;

fn unique_slug(store: &Store, project: &LocalProject, base: &str) -> Result<String> {
    let mut taken: HashSet<String> = store
        .list_experiments_by_project(&project.id)?
        .into_iter()
        .map(|e| e.slug)
        .collect();
    for branch in Repo::open(&project.repo_path).branches()? {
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

pub fn with_parent(
    store: &Store,
    id: &str,
) -> Result<Option<(LocalExperiment, Option<LocalExperiment>)>> {
    let Some(experiment) = RunsDb(store).get_local_experiment(id)? else {
        return Ok(None);
    };
    let parent = match experiment.parent_experiment_id.as_deref() {
        Some(parent) => RunsDb(store).get_local_experiment(parent)?,
        None => None,
    };
    Ok(Some((experiment, parent)))
}

pub fn project_root(store: &Store, project_id: &str) -> Result<Option<LocalExperiment>> {
    Ok(store
        .list_experiments_by_project(project_id)?
        .into_iter()
        .find(|e| e.parent_experiment_id.is_none() && !e.archived))
}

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
    let selected = RunsDb(store)
        .get_local_experiment(id)?
        .ok_or_else(|| anyhow!("Experiment {id} not found."))?;
    let experiments = store.list_experiments_by_project(&selected.project_id)?;
    let ids = archive_ids(&experiments, &selected, direction);
    RunsDb(store).set_experiments_archived(&ids, archived)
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
    pub branch_commit: Option<String>,
}

pub fn delete_experiment(
    store: &Store,
    leases: &system::lease::Leases,
    id: &str,
) -> Result<DeletedExperiment> {
    let experiment = RunsDb(store)
        .get_local_experiment(id)?
        .ok_or_else(|| anyhow!("Experiment {id} not found."))?;
    let project = store
        .get_local_project(&experiment.project_id)?
        .ok_or_else(|| anyhow!("Project {} not found.", experiment.project_id))?;
    let owns_branch = experiment.branch_name.starts_with("orx/")
        && experiment.branch_name != project.baseline_branch
        && !store
            .list_experiments_by_project(&project.id)?
            .iter()
            .any(|other| other.id != experiment.id && other.branch_name == experiment.branch_name);
    let runs = RunsDb(store).list_runs_by_experiment(id)?.len();
    let branch = &experiment.branch_name;
    let mut branch_commit = None;
    let deleted = RunsDb(store).delete_local_experiment(leases, id, || {
        if owns_branch {
            branch_commit = Repo::open(&project.repo_path)
                .delete_branch(branch)
                .map_err(|error| anyhow!("Could not delete branch {branch}: {error}"))?;
        }
        Ok(())
    });
    if let Err(error) = deleted {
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

pub fn move_experiment(store: &Store, id: &str, parent: Option<&str>) -> Result<LocalExperiment> {
    RunsDb(store).with_run_artifacts_shared(|| move_experiment_locked(store, id, parent))
}

fn move_experiment_locked(
    store: &Store,
    id: &str,
    parent: Option<&str>,
) -> Result<LocalExperiment> {
    let tx = store.begin_immediate()?;
    let selected = RunsDb(store)
        .get_local_experiment(id)?
        .ok_or_else(|| anyhow!("Experiment {id} not found."))?;
    let project = store
        .get_local_project(&selected.project_id)?
        .ok_or_else(|| anyhow!("Project {} not found.", selected.project_id))?;
    let experiments = store.list_experiments_by_project(&project.id)?;
    check_move(&experiments, &project, &selected, parent)?;
    RunsDb(store).set_experiment_parent(&selected.id, parent)?;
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

pub fn effective_run_command<'a>(
    experiment: &'a LocalExperiment,
    project_command: Option<&'a str>,
) -> Option<&'a str> {
    Some(experiment.run_command.as_str())
        .filter(|c| !c.trim().is_empty())
        .or_else(|| project_command.filter(|c| !c.trim().is_empty()))
}

pub fn create_experiment(
    store: &Store,
    project: &LocalProject,
    parent: Option<&LocalExperiment>,
    title: Option<String>,
    description: Option<String>,
    run_command: Option<String>,
    chat_session_id: Option<String>,
) -> Result<LocalExperiment> {
    RunsDb(store).with_run_artifacts_shared(|| {
        let project = store
            .get_local_project(&project.id)?
            .ok_or_else(|| anyhow!("Project {} no longer exists.", project.id))?;
        let parent = match parent {
            Some(p) => Some(
                RunsDb(store)
                    .get_local_experiment(&p.id)?
                    .ok_or_else(|| anyhow!("Parent experiment {} no longer exists.", p.id))?,
            ),
            None => None,
        };
        create_experiment_locked(
            store,
            &project,
            parent.as_ref(),
            title,
            description,
            run_command,
            chat_session_id,
        )
    })
}

fn create_experiment_locked(
    store: &Store,
    project: &LocalProject,
    parent: Option<&LocalExperiment>,
    title: Option<String>,
    description: Option<String>,
    run_command: Option<String>,
    chat_session_id: Option<String>,
) -> Result<LocalExperiment> {
    if let Some(p) = parent {
        if p.project_id != project.id {
            return Err(anyhow!(
                "Parent experiment {} belongs to a different project.",
                p.id
            ));
        }
    }
    let base = slugify(title.as_deref().unwrap_or("experiment"));
    let slug = unique_slug(store, project, &base)?;

    let repo = Path::new(&project.repo_path);
    let fork_point = parent
        .map(|p| p.branch_name.as_str())
        .unwrap_or(&project.baseline_branch);
    let branch_name = format!("orx/{slug}");
    Repo::open(repo).create_branch(fork_point, &branch_name)?;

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
        agent_status: "idle".into(),
        id: uuid::Uuid::new_v4().to_string(),
        project_id: project.id.clone(),
        parent_experiment_id: parent.map(|p| p.id.clone()),
        slug,
        branch_name,
        title,
        description,
        run_command,
        created_at: now,
        updated_at: now,
        chat_session_id,
        archived: false,
    };
    RunsDb(store).create_local_experiment(&experiment)?;
    Ok(experiment)
}

pub fn experiment_project_settings(exp_id: &str) -> Result<projects::ProjectSettings> {
    let store = Store::open()?;
    match RunsDb(&store).get_local_experiment(exp_id)? {
        Some(experiment) => projects::settings(&store, &experiment.project_id),
        None => Ok(Default::default()),
    }
}
