use crate::store::TurnStoreExt;
pub use orx_agents::agent_profiles::*;

use crate::error::{anyhow, bail, Context, Result};

pub fn forget(key: &str) -> Result<()> {
    {
        let _guard = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut labels = labels()?;
        if labels.remove(key).is_some() {
            save_labels(&labels)?;
        }
    }
    let store = crate::store::Store::open()?;
    let mut hidden = store.ui_state_raw()?.hidden_agents;
    let before = hidden.len();
    hidden.retain(|hidden| hidden != key);
    if hidden.len() != before {
        store.update_ui_state(&crate::store::UiStateChanges {
            hidden_agents: Some(serde_json::to_value(hidden)?),
            ..Default::default()
        })?;
    }
    Ok(())
}

pub fn remove(id: &str) -> Result<()> {
    let harness = harness_of(id).ok_or_else(|| anyhow!("Choose an existing agent account"))?;
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut profiles = read()?;
    if !profiles.contains_key(id) {
        return Err(removed(harness));
    }
    let root = crate::data_dir::data_dir().join("agents/profiles").join(id);
    if root
        .parent()
        .unwrap()
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        bail!("Agent account homes must be a directory");
    }

    match root.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&root)?,
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(&root)?,
        Ok(_) => bail!("Agent account home must be a directory"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let one_shot = crate::data_dir::data_dir().join("agents/one-shot").join(id);
    match std::fs::remove_dir_all(&one_shot) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("Could not remove {}", one_shot.display()));
        }
        _ => {}
    }
    profiles.remove(id);
    save(&profiles)?;
    drop(_guard);
    forget(id)
}
