mod legacy_upgrade;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use store::{
    connect, establish, is_transient, migrate, read_only_uri, Store, IMPORTING_STORE_FILE,
    LEGACY_STORE_FILE, STORE_FILE,
};
use system::error::{anyhow, bail, Context, Result};
use system::now_ms;

const LAST_LEGACY_VERSION: &str = "0.2.32";
const LAST_LEGACY_SCHEMA: i64 = 2;
const IMPORTED_READER: i64 = 2;
pub(crate) const UPGRADING_FILE: &str = "orx.db.upgrade";

const LEGACY_RUN_LOST: &str = "This run was started by orx 0.2.x, and this version of orx \
     cannot check or stop it, so how it ended is unknown. It may still be running and using its \
     machine. Before running the experiment again, ask the user to look on that machine and stop \
     the run there if it is still going.";

pub(crate) fn with_sidecars(path: &Path) -> [PathBuf; 4] {
    ["", "-wal", "-shm", "-journal"].map(|suffix| {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        file.into()
    })
}

pub(crate) fn remove_with_sidecars(path: &Path) -> Result<()> {
    for file in with_sidecars(path) {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Could not remove {}", file.display()))
            }
        }
    }
    Ok(())
}

pub(crate) fn prepare(dir: &Path) -> Result<()> {
    let say = |message: String| {
        let _ = writeln!(std::io::stderr(), "orx up: {message}");
    };
    let importing = dir.join(IMPORTING_STORE_FILE);
    let upgrading = dir.join(UPGRADING_FILE);
    let leftovers = || {
        for leftover in [&importing, &upgrading] {
            if let Err(error) = remove_with_sidecars(leftover) {
                say(format!(
                    "a leftover of the import was not removed: {error:#}"
                ));
            }
        }
    };
    leftovers();

    let store = dir.join(STORE_FILE);
    if store
        .try_exists()
        .with_context(|| format!("Could not read {}", store.display()))?
        && !uninitialized(&store)?
    {
        return Ok(());
    }
    let legacy = dir.join(LEGACY_STORE_FILE);
    if !legacy
        .try_exists()
        .with_context(|| format!("Could not read {}", legacy.display()))?
    {
        return Ok(());
    }
    let source = read_only_uri(&legacy)?;
    let older = require_known_schema(&legacy, &source)?;
    say(format!(
        "importing {}. This can take a minute.",
        legacy.display()
    ));
    let source = match older {
        false => source,
        true => match upgrade(&legacy, &source, &upgrading) {
            Ok(source) => source,
            Err(error) => {
                leftovers();
                let path = legacy.display();
                if retryable(&error) {
                    bail!(
                        "Could not update a copy of {path} for the import, and {path} has not \
                         been changed. Start orx again to retry. The error was: {error:#}"
                    );
                }
                bail!(
                    "{path} was last updated by an orx older than {LAST_LEGACY_VERSION}, and \
                     this version of orx could not update a copy of it for the import: \
                     {error:#}. Install orx {LAST_LEGACY_VERSION} from \
                     {}/releases/tag/v{LAST_LEGACY_VERSION}, start it once so it updates \
                     {path}, then install this version again and start it. {path} has not been \
                     changed.",
                    account::updates::REPO_URL
                );
            }
        },
    };
    let imported = remove_with_sidecars(&importing)
        .and_then(|()| transfer(dir, &source, &importing))
        .and_then(|report| {
            fence(&legacy).with_context(|| {
                format!(
                    "Could not mark {} as imported, which keeps orx 0.2.x from writing to it \
                     after the import",
                    legacy.display()
                )
            })?;
            remove_with_sidecars(&store)?;
            std::fs::rename(&importing, &store).with_context(|| {
                format!(
                    "Could not move {} to {}",
                    importing.display(),
                    store.display()
                )
            })?;
            Ok(report)
        })
        .map_err(|error| {
            let legacy = legacy.display();
            let unchanged = format!(
                "Could not import {legacy} into {}, and {legacy} still holds everything it held.",
                store.display()
            );
            if retryable(&error) {
                anyhow!("{unchanged} Start orx again to retry the import. The error was: {error:#}")
            } else {
                anyhow!(
                    "{unchanged} Starting orx again will fail the same way. Report this message \
                     with `orx feedback` and keep {legacy}, so that a version of orx with a fix \
                     can import it. To use orx before then, run `orx delete database`: it \
                     permanently deletes {legacy} and the projects, chats and run records in it, \
                     and orx starts empty. Project folders are not deleted. The error was: \
                     {error:#}"
                )
            }
        });
    leftovers();
    for note in imported? {
        say(format!(
            "imported {}, but {}. {} keeps the originals.",
            legacy.display(),
            note.plain,
            legacy.display()
        ));
        say(format!("import detail: {}.", note.detail));
    }
    Ok(())
}

#[cfg(desktop_app)]
pub(crate) fn progress(dir: &Path) -> Option<f64> {
    let size = |name: &str| {
        with_sidecars(&dir.join(name))
            .iter()
            .filter_map(|file| file.metadata().ok())
            .map(|file| file.len())
            .sum::<u64>()
    };
    let legacy = size(LEGACY_STORE_FILE);
    let upgrading = size(UPGRADING_FILE);
    let written = upgrading + size(IMPORTING_STORE_FILE);
    if legacy == 0 || written == 0 {
        return None;
    }

    let copies = if upgrading == 0 { 2 } else { 3 };
    Some((written as f64 / (copies * legacy) as f64).min(0.95))
}

pub(crate) fn uninitialized(path: &Path) -> Result<bool> {
    let mut conn = establish(&read_only_uri(path)?, path)?;
    store_sql::layout::uninitialized(&mut conn).map_err(|error| {
        not_a_database(path, &error.to_string())
            .unwrap_or_else(|| anyhow!(error).context(format!("Could not read {}", path.display())))
    })
}

fn fence(legacy: &Path) -> Result<()> {
    let path = legacy
        .to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8", legacy.display()))?;
    store_sql::legacy_import::fence(&mut establish(path, legacy)?, IMPORTED_READER)?;
    Ok(())
}

pub(crate) fn not_a_database(path: &Path, cause: &str) -> Option<system::error::Error> {
    (cause.contains("not a database") || cause.contains("malformed")).then(|| {
        anyhow!(
            "{} is not a database orx can read ({cause}). It has not been changed. Replace it \
             with a backup copy and start orx again, or run `orx delete database` to permanently \
             delete it and start orx empty.",
            path.display()
        )
    })
}

fn retryable(error: &system::error::Error) -> bool {
    is_transient(error)
        || error.chain().any(|cause| {
            cause.downcast_ref::<std::io::Error>().is_some()
                || matches!(
                    cause
                        .downcast_ref::<rusqlite::Error>()
                        .and_then(rusqlite::Error::sqlite_error_code),
                    Some(
                        rusqlite::ErrorCode::DiskFull
                            | rusqlite::ErrorCode::SystemIoFailure
                            | rusqlite::ErrorCode::CannotOpen
                            | rusqlite::ErrorCode::DatabaseBusy
                            | rusqlite::ErrorCode::DatabaseLocked
                    )
                )
        })
}

fn upgrade(legacy: &Path, source: &str, upgrading: &Path) -> Result<String> {
    let copy = system::paths::absolute(upgrading)
        .with_context(|| format!("Could not find the full path of {}", upgrading.display()))?;
    let copy = copy
        .to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8", upgrading.display()))?;
    remove_with_sidecars(upgrading)?;
    store_sql::legacy_import::vacuum_into(&mut establish(source, legacy)?, copy).with_context(
        || {
            format!(
                "Could not copy {} to {}",
                legacy.display(),
                upgrading.display()
            )
        },
    )?;
    legacy_upgrade::upgrade(upgrading).with_context(|| {
        format!(
            "Could not update {} the way orx {LAST_LEGACY_VERSION} does",
            upgrading.display()
        )
    })?;
    let source = read_only_uri(upgrading)?;
    if require_known_schema(upgrading, &source)? {
        bail!(
            "{} is still older than orx {LAST_LEGACY_VERSION} after the update",
            upgrading.display()
        );
    }
    Ok(source)
}

fn require_known_schema(legacy: &Path, source: &str) -> Result<bool> {
    let unread = |text: String| {
        not_a_database(legacy, &text).unwrap_or_else(|| {
            anyhow!(
                "Could not read {}, so it was not imported: {text}",
                legacy.display()
            )
        })
    };
    let mut conn = establish(source, legacy)?;
    let store_sql::legacy_import::LegacySchema {
        version,
        complete,
        min_reader: reader,
        orx,
    } = store_sql::legacy_import::read_schema(&mut conn)
        .map_err(|error| unread(error.to_string()))?;
    let path = legacy.display();
    if !orx {
        bail!(
            "{path} has no local_projects table, so it is not a database orx wrote, and nothing \
             was imported from it. It has not been changed. Move it out of the data directory, \
             then start orx again."
        );
    }
    if version > LAST_LEGACY_SCHEMA || reader.is_some_and(|reader| reader > IMPORTED_READER) {
        bail!(
            "{path} was written by an orx newer than {LAST_LEGACY_VERSION} (schema version \
             {version}, minimum reader version {}), and this version of orx imports only what \
             orx {LAST_LEGACY_VERSION} writes (schema version {LAST_LEGACY_SCHEMA}). Update orx, \
             then start it again. {path} has not been changed.",
            reader.unwrap_or(1)
        );
    }
    Ok(version < LAST_LEGACY_SCHEMA || !complete)
}

fn transfer(
    dir: &Path,
    source: &str,
    importing: &Path,
) -> Result<Vec<store_sql::legacy_import::Note>> {
    let mut conn = connect(importing)?;
    migrate(&mut conn, importing)?;
    store_sql::legacy_import::attach(&mut conn, source)?;
    let mut report = store_sql::legacy_import::unreadable_json(&mut conn)?;
    let now = now_ms();
    let store = Store::wrap(conn, dir.to_path_buf());
    let tx = store.begin_immediate()?;
    store_sql::legacy_import::copy_rows(&mut store.conn())?;
    report.extend(store_sql::legacy_import::orphans(&mut store.conn())?);
    let lost = ::runs::retire_legacy_runs(&store, LEGACY_RUN_LOST, now)?;
    ::runs::notify::adopt_legacy_notices(crate::OWNERS, &store, &lost, LEGACY_RUN_LOST, now)?;
    tx.commit()?;
    let mut conn = store.into_conn();
    store_sql::legacy_import::detach(&mut conn)?;
    let (violations, first) = store_sql::legacy_import::foreign_key_violations(&mut conn)?;
    if violations > 0 {
        bail!(
            "{violations} imported rows refer to rows that were not imported. The first are: {}",
            first.unwrap_or_default()
        );
    }
    store_sql::legacy_import::use_rollback_journal(&mut conn)?;
    Ok(report)
}
