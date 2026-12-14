pub mod acp;
pub mod agent_skills;
pub use orx_agents::{
    agent_lifecycle, alphaxiv_tools, browser_cookies, codex, model_routes, native_chats,
    native_store,
};
pub mod agent_profiles;
pub(crate) mod agent_surface;
pub use orx_system::bash;
pub mod chat;
pub mod claude;
pub mod datadir;
pub mod demo;
pub mod experiments;
pub mod files;
pub mod git;
pub mod github;
pub mod harness;
pub(crate) use orx_system::keychain;
pub mod latex;
pub mod latex_templates;
pub mod local_models;
pub use orx_store::model;
pub mod opencode;
pub mod opencode_signin;
pub mod overleaf;
pub mod overleaf_live;
pub mod portable_git;
pub use orx_account::prices;
pub mod projects;
pub mod remote_cleanup;
pub mod resolve;
pub mod share;
pub use orx_system::shell_env;
pub mod skills;
pub use orx_compute::specs::slurm;
pub mod spend;
pub use orx_remote::ssh_identity;
pub mod starter;
pub mod storage;
pub mod swarm;
pub use orx_compute::trackio;
pub mod usage;
pub mod user_skills;

use crate::error::{anyhow, Result};
use crate::store::{now_ms, Store, StoredRun};

pub fn local_run(store: &Store, run_id: &str) -> Result<Option<StoredRun>> {
    match store.get_run(run_id)? {
        Some(run) => Ok(store.get_local_experiment(&run.experiment_id)?.map(|_| run)),
        None => Ok(None),
    }
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(48).collect();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "experiment".to_string()
    } else {
        out
    }
}

pub use orx_compute::source::{BACKENDS, FLAVORED_BACKENDS};

pub fn apply_compute_default(
    store: &Store,
    project_id: &str,
    backend: &mut Option<String>,
    flavor: &mut Option<String>,
) -> Result<()> {
    let (b, f) = resolve_compute_default(
        backend.take(),
        flavor.take(),
        compute_default(store, project_id)?.map(|target| target.value),
    );
    *backend = b;
    *flavor = f;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ComputeTarget {
    pub value: (String, Option<String>),
    pub project: bool,
}

pub fn compute_default(store: &Store, project_id: &str) -> Result<Option<ComputeTarget>> {
    Ok(match store.project_settings(project_id)?.compute {
        Some(own) => Some(ComputeTarget {
            value: (own.backend, own.flavor),
            project: true,
        }),
        None => crate::config::compute_default().map(|value| ComputeTarget {
            value,
            project: false,
        }),
    })
}

pub fn disabled_lit_sources(
    store: &Store,
    chat: Option<&str>,
    project_id: Option<&str>,
) -> Result<Vec<String>> {
    if let Some(own) = chat
        .map(|chat| store.chat_lit_sources(chat))
        .transpose()?
        .flatten()
    {
        return Ok(own);
    }
    let project = match project_id {
        Some(id) => store.project_settings(id)?.disabled_lit_sources,
        None => None,
    };
    Ok(project.unwrap_or_else(crate::config::disabled_lit_sources))
}

pub async fn disabled_lit_sources_here() -> Result<Vec<String>> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Effective {
        disabled_lit_sources: Vec<String>,
    }
    let effective: Effective = crate::plane::local_plane::api(
        reqwest::Method::GET,
        "settings/lit-sources/effective",
        None,
    )
    .await?;
    Ok(effective.disabled_lit_sources)
}

fn resolve_compute_default(
    explicit_backend: Option<String>,
    explicit_flavor: Option<String>,
    default: Option<(String, Option<String>)>,
) -> (Option<String>, Option<String>) {
    let Some((default_backend, default_flavor)) = default else {
        return (explicit_backend, explicit_flavor);
    };
    let backend = explicit_backend.unwrap_or_else(|| default_backend.clone());
    let flavor = explicit_flavor.or_else(|| {
        if backend == default_backend {
            default_flavor
        } else {
            None
        }
    });
    (Some(backend), flavor)
}

pub fn validate_compute_default(backend: &str, flavor: Option<&str>) -> Result<()> {
    if !BACKENDS.contains(&backend) {
        return Err(anyhow!(
            "Unknown backend '{backend}'. Valid backends: {}.",
            BACKENDS.join(", ")
        ));
    }
    if flavor.is_some_and(|f| !f.is_empty()) && !FLAVORED_BACKENDS.contains(&backend) {
        return Err(anyhow!(
            "Backend '{backend}' does not take a flavor (flavors apply to {}).",
            FLAVORED_BACKENDS.join(", ")
        ));
    }
    Ok(())
}

pub fn fmt_ago(ms: i64) -> String {
    let secs = (now_ms() - ms).max(0) / 1000;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

pub fn run_duration_ms(run: &StoredRun, started_at: Option<i64>) -> i64 {
    elapsed_ms(
        &run.status,
        started_at.unwrap_or(run.created_at),
        run.updated_at,
        run.ended_at,
    )
}

pub fn elapsed_ms(status: &str, start: i64, updated_at: i64, ended_at: Option<i64>) -> i64 {
    let end = ended_at.unwrap_or_else(|| {
        if crate::store::is_terminal_status(status) {
            updated_at
        } else {
            now_ms()
        }
    });
    end.saturating_sub(start).max(0)
}
