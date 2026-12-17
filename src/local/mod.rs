pub(crate) mod agent_surface;
pub mod datadir;
pub mod demo;
pub mod remote_cleanup;
pub mod resolve;
pub mod share;
pub mod spend;
pub mod storage;
pub mod trackio;

use chats::db::ChatsDb;
use projects::db::ProjectsDb;
use store::Store;
use system::error::Result;
use system::now_ms;

pub const FLAVOR_REQUIRED_BACKENDS: &[&str] = &["hf", "modal", "openresearch"];

pub fn apply_compute_default(
    store: &Store,
    project_id: &str,
    backend: &mut Option<String>,
    flavor: &mut Option<String>,
) -> Result<()> {
    let (b, f) = resolve_compute_default(
        backend.take(),
        flavor.take(),
        projects::compute_default(store, project_id)?.map(|target| target.value),
    );
    *backend = b;
    *flavor = f;
    Ok(())
}

pub fn disabled_lit_sources(
    store: &Store,
    chat: Option<&str>,
    project_id: Option<&str>,
) -> Result<Vec<String>> {
    if let Some(own) = chat
        .map(|chat| ChatsDb(store).chat_lit_sources(chat))
        .transpose()?
        .flatten()
    {
        return Ok(own);
    }
    let project = match project_id {
        Some(id) => ProjectsDb(store).project_settings(id)?.disabled_lit_sources,
        None => None,
    };
    match project {
        Some(project) => Ok(project),
        None => Ok(system::settings::read()?.disabled_lit_sources),
    }
}

pub async fn disabled_lit_sources_here() -> Result<Vec<String>> {
    let effective = crate::plane::local_plane::invoke::<
        crate::commands::up::lit_sources::EffectiveLitSources,
    >(&(), &())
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
