use crate::store::StoreExt;
pub use orx_agents::opencode::runtime::*;
use std::path::Path;

use std::time::Duration;

use crate::error::{anyhow, Result};

use crate::local::native_store::opencode_database::DatabaseLease;

pub(crate) async fn prepare_database(binary: &ResolvedBinary, db: &Path) -> Result<DatabaseLease> {
    prepare_database_waiting(binary, db, Duration::from_secs(3), |_| {}).await
}

pub(super) async fn prepare_database_with_progress(
    binary: &ResolvedBinary,
    db: &Path,
    progress: impl FnMut(&str) + Send,
) -> Result<DatabaseLease> {
    prepare_database_waiting(binary, db, Duration::from_secs(600), progress).await
}

async fn prepare_database_waiting(
    binary: &ResolvedBinary,
    db: &Path,
    busy_timeout: Duration,
    mut progress: impl FnMut(&str) + Send,
) -> Result<DatabaseLease> {
    let deadline = tokio::time::Instant::now() + busy_timeout;
    let lease = loop {
        let path = db.to_path_buf();
        match tokio::task::spawn_blocking(move || DatabaseLease::acquire(&path, 2)).await? {
            Ok(lease) => break lease,
            Err(error)
                if error
                    .downcast_ref::<crate::local::native_store::opencode_database::DatabaseBusy>()
                    .is_some()
                    && tokio::time::Instant::now() < deadline =>
            {
                progress("Waiting for other OpenCode work or database migration to finish");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(error) => return Err(error),
        }
    };
    if !lease.requires_migration() {
        copy_user_credentials(&lease).await;
        return Ok(lease);
    }
    progress("Backing up and preparing the OpenCode database");
    let (mut lease, backup) = tokio::task::spawn_blocking(move || {
        let backup = lease.prepare_migration(opencode_native_ids)?;
        Ok::<_, anyhow::Error>((lease, backup))
    })
    .await??;
    if let Some(backup) = &backup {
        progress(&format!(
            "Backup saved to {}. Upgrading OpenCode history",
            backup.display()
        ));
    }
    let mut cmd = crate::process::tokio_command(&binary.path);
    crate::local::local_models::prepare_env(&mut cmd, None)?;
    cmd.current_dir(
        lease
            .path()
            .parent()
            .ok_or_else(|| anyhow!("OpenCode database has no parent"))?,
    )
    .env("OPENCODE_DB", lease.path())
    .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1");
    let result = async {
        let (mut child, endpoint) = start_server(binary, cmd).await?;
        let migrated = wait_migration(&mut child, &endpoint, &mut progress).await;
        let stopped = child.kill().await;
        migrated?;
        stopped?;
        progress("Validating OpenCode conversation history");
        lease.complete_migration()
    }
    .await;
    if let Err(error) = result {
        let _ = lease.fail_migration(&error.to_string());
        if let Some(backup) = backup {
            return Err(anyhow!(
                "{error}. Database backup retained at {}",
                backup.display()
            ));
        }
        return Err(error);
    }
    copy_user_credentials(&lease).await;
    Ok(lease)
}

fn opencode_native_ids() -> Result<Vec<String>> {
    let store = crate::store::Store::open()?;
    let mut candidates = Vec::new();
    for (id, _) in store.list_chat_session_project_ids()? {
        let Some(session) = store
            .get_chat_session(&id)?
            .filter(|session| session.harness == "opencode")
        else {
            continue;
        };
        candidates.extend(session.native_session_id);
        for message in store.list_chat_messages(&id)? {
            candidates.extend(message.base_native_session_id);
            candidates.extend(message.result_native_session_id);
        }
    }
    Ok(candidates)
}
