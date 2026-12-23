use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex, PoisonError};

use system::error::{anyhow, Context, Result};

static SETTLED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

pub(crate) fn settle(id: &str) {
    SETTLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.to_owned());
}

pub(crate) fn settled(id: &str) -> bool {
    SETTLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(id)
}

fn git(repo: &Path) -> Command {
    let mut command = system::git::command();
    command
        .current_dir(repo)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn answer(command: &mut Command, input: Vec<u8>) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| anyhow!("Could not run git: {error}"))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let asked = std::thread::spawn(move || stdin.write_all(&input));
    let output = child.wait_with_output()?;
    let asked = asked.join().map_err(|_| anyhow!("Asking git stopped"))?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(anyhow!("git: {}", system::git::failure_detail(&output)));
    }
    asked?;
    Ok(output.stdout)
}

pub(crate) fn has_commit(repo: &Path, commit: &str) -> Result<bool> {
    let looked_up = || -> Result<bool> {
        std::fs::read_dir(repo)?;
        let found = answer(
            git(repo).args(["cat-file", "--batch-check=%(objecttype)"]),
            format!("{commit}\n").into_bytes(),
        )?;
        match String::from_utf8_lossy(&found).trim() {
            "commit" => Ok(true),
            other if other.ends_with(" missing") => Ok(false),
            other => Err(anyhow!("{commit} is not a commit: {other}")),
        }
    };
    looked_up().with_context(|| format!("Look up commit {commit} in {}", repo.display()))
}

pub(crate) fn remove_unchanged(repo: &Path, commit: &str, dir: &Path) -> Result<()> {
    let listed = git(repo)
        .args(["ls-tree", "-r", "-z", "-l", commit])
        .output()
        .map_err(|error| anyhow!("Could not run git: {error}"))?;
    if !listed.status.success() {
        return Err(anyhow!(
            "git ls-tree failed for {commit}: {}",
            system::git::failure_detail(&listed)
        ));
    }
    let mut candidates = Vec::new();
    for entry in listed.stdout.split(|byte| *byte == 0) {
        if let Some(candidate) = std::str::from_utf8(entry)
            .ok()
            .and_then(|entry| same_shape(dir, entry))
        {
            candidates.push(candidate);
        }
    }
    let mut paths = String::new();
    for (path, _) in &candidates {
        let path = path
            .to_str()
            .ok_or_else(|| anyhow!("{} is not UTF-8", path.display()))?;
        paths.push_str(path);
        paths.push('\n');
    }
    let hashes = String::from_utf8(answer(
        git(repo).args(["hash-object", "--no-filters", "--stdin-paths"]),
        paths.into_bytes(),
    )?)?;
    if hashes.lines().count() != candidates.len() {
        return Err(anyhow!("git hash-object skipped a file"));
    }
    for ((path, blob), hash) in candidates.iter().zip(hashes.lines()) {
        if blob != hash {
            continue;
        }
        std::fs::remove_file(path).with_context(|| format!("Remove {}", path.display()))?;
        for parent in path.ancestors().skip(1).take_while(|parent| *parent != dir) {
            if std::fs::remove_dir(parent).is_err() {
                break;
            }
        }
    }
    Ok(())
}

fn same_shape(dir: &Path, entry: &str) -> Option<(PathBuf, String)> {
    let (about, name) = entry.split_once('\t')?;
    let mut about = about.split_whitespace();
    let (mode, _, blob, size) = (about.next()?, about.next()?, about.next()?, about.next()?);
    if !matches!(mode, "100644" | "100755") || name.contains(['\n', '\r']) {
        return None;
    }
    let path = dir.join(name);
    for parent in path.ancestors().skip(1).take_while(|parent| *parent != dir) {
        if !std::fs::symlink_metadata(parent).ok()?.is_dir() {
            return None;
        }
    }
    let file = std::fs::symlink_metadata(&path).ok()?;
    if !file.is_file() || file.len() != size.parse::<u64>().ok()? {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if (file.permissions().mode() & 0o100 != 0) != (mode == "100755") {
            return None;
        }
    }
    Some((path, blob.to_owned()))
}
