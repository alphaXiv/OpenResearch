use std::path::Path;

use system::error::Result;

use agents_shared::native_store::{newest_modified, remove_session_path, SessionFiles};

pub fn delete_isolated_sessions(
    ids: &std::collections::BTreeSet<String>,
    surviving: &std::collections::HashSet<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    remove_isolated_sessions(&system::paths::data_dir().join("agents"), ids, surviving)
}

fn remove_isolated_sessions(
    agents: &Path,
    ids: &std::collections::BTreeSet<String>,
    surviving: &std::collections::HashSet<String>,
) -> Result<()> {
    let mut deleting = ids
        .iter()
        .filter(|id| !surviving.contains(*id))
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    let codex = agents.join("codex");
    if let (Ok(spawned), Ok(kept)) = (
        agents_codex::codex_spawned_threads(&codex, &deleting),
        agents_codex::codex_spawned_threads(&codex, surviving),
    ) {
        deleting = spawned
            .into_iter()
            .filter(|id| !kept.contains(id))
            .collect();
    }
    let files = isolated_session_files(agents)?;
    for id in &deleting {
        for path in files.get(id).into_iter().flatten() {
            remove_session_path(path)?;
        }
    }
    Ok(())
}

type IsolatedHome = fn(&Path) -> Result<SessionFiles>;

const ISOLATED_HOMES: [(IsolatedHome, bool); 3] = [
    (agents_claude::isolated_session_files, false),
    (agents_codex::isolated_session_files, true),
    (agents_cursor::isolated_session_files, false),
];

static NEXT_SWEEP_TARGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn sweep_isolated_sessions(
    agents: &Path,
    mut referenced: std::collections::HashSet<String>,
    settle: std::time::Duration,
    budget: std::time::Duration,
) -> Result<bool> {
    let deadline = std::time::Instant::now() + budget;
    let codex_readable =
        match agents_codex::codex_spawned_threads(&agents.join("codex"), &referenced) {
            Ok(spawned) => {
                referenced.extend(spawned);
                true
            }
            Err(_) => false,
        };
    let first = NEXT_SWEEP_TARGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut failure = None;
    let targets = ISOLATED_HOMES.len() + 1;
    for step in 0..targets {
        if std::time::Instant::now() >= deadline {
            return Ok(true);
        }
        let swept = match ISOLATED_HOMES.get((first + step) % targets) {
            Some((_, spawns)) if *spawns && !codex_readable => Ok(false),
            Some((home, _)) => sweep_isolated_home(agents, *home, &referenced, settle, deadline),
            None => agents_opencode::sweep_opencode(agents, &referenced, settle).map(|()| false),
        };
        match swept {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(false), Err)
}

fn sweep_isolated_home(
    agents: &Path,
    home: IsolatedHome,
    referenced: &std::collections::HashSet<String>,
    settle: std::time::Duration,
    deadline: std::time::Instant,
) -> Result<bool> {
    for (id, paths) in home(agents)? {
        if referenced.contains(&id)
            || !paths.iter().all(|path| {
                newest_modified(path).is_some_and(|at| at.elapsed().unwrap_or_default() >= settle)
            })
        {
            continue;
        }
        for path in &paths {
            let _ = remove_session_path(path);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(true);
        }
    }
    Ok(false)
}

fn isolated_session_files(agents: &Path) -> Result<SessionFiles> {
    let mut sessions = SessionFiles::new();
    for (home, _) in ISOLATED_HOMES {
        for (id, paths) in home(agents)? {
            sessions.entry(id).or_default().extend(paths);
        }
    }
    Ok(sessions)
}
