use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::Value;

use crate::registry::{agent, builtin_agents};
use agents_contract::{Harness, ProfileIdentity};
use agents_contract::{HarnessAuthState, HarnessInfo};
use agents_shared::accounts::profiles::{
    forget, invalid_home, label, labels, removed, save, validate_name, Profile, WRITE_LOCK,
};
pub use agents_shared::accounts::profiles::{present, validate_icon, Edit, Icon};
use system::error::{anyhow, bail, Context, Result};

pub fn harness_of(id: &str) -> Option<Harness> {
    builtin_agents()
        .into_iter()
        .map(agents_contract::Driver::spec)
        .find(|spec| spec.owns_profile(id))
        .map(|spec| spec.id.clone())
}

fn read() -> Result<BTreeMap<String, Profile>> {
    agents_shared::accounts::profiles::read(|id, harness| harness_of(id).as_ref() == Some(harness))
}

fn validate_logo(logo: &str) -> Result<()> {
    let valid = logo.len() <= 40
        && logo.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && logo
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
    if !valid {
        bail!("Choose a logo");
    }
    Ok(())
}

pub fn edit(key: &str, edit: &Edit) -> Result<bool> {
    if let Some(Some(logo)) = &edit.logo {
        validate_logo(logo)?;
    }
    let identity = edit.name.is_some() || edit.icon.is_some();
    let (recorded, relabels) = if let Some(id) = key.strip_prefix("opencode:") {
        if !agents_opencode::local_models::is_found_provider_id(id) {
            bail!("Choose an existing agent");
        }
        let recorded = agents_opencode::local_models::providers()?.contains_key(id)
            || agents_opencode::local_models::read()?.contains_key(id);
        let relabels = recorded && identity && agents_opencode::local_models::edit(id, edit)?;
        (recorded, relabels)
    } else if harness_of(key).is_some() {
        let _guard = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut profiles = read()?;
        let profile = profiles
            .get_mut(key)
            .ok_or_else(|| anyhow!("Agent account was removed"))?;
        if identity {
            edit.apply(&mut profile.name, &mut profile.icon)?;
            save(&profiles)?;
        }
        (true, false)
    } else if key
        .parse::<Harness>()
        .is_ok_and(|harness| agent(&harness).is_some())
    {
        (false, false)
    } else {
        bail!("Choose an existing agent");
    };
    label(
        key,
        &Edit {
            name: edit.name.clone().filter(|_| !recorded),
            icon: edit.icon.clone().filter(|_| !recorded),
            logo: edit.logo.clone(),
        },
    )?;
    Ok(relabels)
}

pub fn create(harness: &Harness, name: &str, icon: Option<Value>) -> Result<String> {
    let (agent, prefix) = agent(harness)
        .and_then(|agent| {
            let prefix = agent.spec().profile_prefix?;
            Some((agent, prefix))
        })
        .ok_or_else(|| anyhow!("Choose Claude Code or Codex for this account"))?;
    let name = validate_name(name)?;
    icon.as_ref().map(validate_icon).transpose()?;
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut profiles = read()?;
    let id = format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    );
    let root = system::paths::data_dir().join("agents/profiles").join(&id);
    if root.symlink_metadata().is_ok() {
        bail!("Agent account already exists. Try adding it again.");
    }
    if let Err(error) = agent.prepare_profile_home(&root) {
        let _ = std::fs::remove_dir_all(&root);
        return Err(error);
    }
    profiles.insert(
        id.clone(),
        Profile {
            harness: harness.clone(),
            name: name.to_string(),
            icon,
            created_at: system::now_ms(),
        },
    );
    if let Err(error) = save(&profiles) {
        let _ = std::fs::remove_dir_all(&root);
        return Err(error);
    }
    Ok(id)
}

pub fn home(id: &str, harness: &Harness) -> Result<PathBuf> {
    match agent(harness).filter(|agent| agent.spec().profile_prefix.is_some()) {
        Some(agent) => {
            if !agent.spec().owns_profile(id) {
                return Err(removed(&agent.spec().name));
            }
            read()?;
            agents_shared::accounts::profiles::home(id, agent.spec())
        }
        None => Err(removed("OpenAI Codex")),
    }
}

pub fn prepare_login_env(id: &str) -> Result<Vec<(&'static str, OsString)>> {
    harness_of(id)
        .and_then(|harness| agent(&harness))
        .ok_or_else(|| anyhow!("Choose an existing agent account"))?
        .prepare_login_env(Some(id))
}

pub fn remove(id: &str) -> Result<()> {
    let agent = harness_of(id)
        .and_then(|harness| agent(&harness))
        .ok_or_else(|| anyhow!("Choose an existing agent account"))?;
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut profiles = read()?;
    if !profiles.contains_key(id) {
        return Err(removed(&agent.spec().name));
    }
    let root = system::paths::data_dir().join("agents/profiles").join(id);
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
    let one_shot = system::paths::data_dir().join("agents/one-shot").join(id);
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

pub struct StoredProfile {
    pub harness: Harness,
    pub identity: ProfileIdentity,
}

pub fn list() -> Result<Vec<StoredProfile>> {
    let profiles = read()?;
    let labels = labels()?;
    Ok(profiles
        .into_iter()
        .map(|(id, profile)| StoredProfile {
            harness: profile.harness,
            identity: ProfileIdentity {
                logo: labels
                    .get(&id)
                    .and_then(|entry| entry.get("logo"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                id,
                name: profile.name,
                icon: profile.icon,
            },
        })
        .collect())
}

pub fn snapshot_entry(base: &HarnessInfo, profile: &StoredProfile, startup: bool) -> HarnessInfo {
    let mut info = base.profile_base(profile.identity.clone());
    if !base.installed || base.install_broken {
        return info;
    }
    let pending = startup || base.catalog_pending;
    match agent(&profile.harness) {
        Some(agent) => agent.profile_snapshot(&mut info, &profile.identity.id, pending),
        None => info.await_catalog(pending),
    }
    info
}

pub async fn detect_entry(base: &HarnessInfo, profile: &StoredProfile) -> HarnessInfo {
    let identity = profile.identity.clone();
    match (
        home(&profile.identity.id, &profile.harness),
        agent(&profile.harness),
    ) {
        (Ok(home), Some(agent)) => agent.detect_profile(base, &home, identity).await,
        (Ok(_), None) => base.profile_base(identity),
        (Err(error), _) => {
            let mut info = base.profile_base(identity);
            if invalid_home(&error) {
                info.needs_config_repair = true;
                info.agent_note = Some(error.to_string());
            } else {
                info.auth_state = HarnessAuthState::Unknown;
                info.auth_check_failed = true;
                info.agent_note = Some(format!(
                    "Could not read agent account {}: {error:#}",
                    system::paths::data_dir()
                        .join("agents/profiles")
                        .join(&profile.identity.id)
                        .display()
                ));
            }
            info
        }
    }
}

pub fn attach_labels(payload: &mut Value) -> Result<()> {
    let labels = labels()?;
    let Some(harnesses) = payload["harnesses"].as_array_mut() else {
        return Ok(());
    };
    for entry in harnesses.iter_mut() {
        entry.as_object_mut().unwrap().remove("label");
        if entry.get("profile").is_some() {
            continue;
        }
        if let Some(label) = entry["id"].as_str().and_then(|id| labels.get(id)) {
            entry["label"] = label.clone();
        }
        for found in entry["foundProviders"].as_array_mut().into_iter().flatten() {
            found.as_object_mut().unwrap().remove("label");
            let key = format!("opencode:{}", found["id"].as_str().unwrap_or_default());
            if let Some(label) = labels.get(&key) {
                found["label"] = label.clone();
            }
        }
    }
    Ok(())
}
