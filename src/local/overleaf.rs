use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Output;

use base64::Engine as _;

use crate::local::git::TemporaryDirectory;
use system::error::{anyhow, Result};

const TOKEN_ENV: &str = "ORX_OVERLEAF_TOKEN";

const HOST_ENV: &str = "ORX_OVERLEAF_HOST";

const PULLABLE_EXTENSIONS: &[&str] = &[
    "tex", "bib", "cls", "sty", "bst", "png", "jpg", "jpeg", "pdf", "eps", "svg",
];

const TEXT_EXTENSIONS: &[&str] = &["tex", "bib", "cls", "sty", "bst"];

pub const CLOUD_HOST: &str = "www.overleaf.com";

const MAX_FILES: usize = 64;
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;

const MAX_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;

const STDERR_TAIL_BYTES: usize = 2 * 1024;

pub fn token() -> Option<String> {
    super::overleaf_credentials::token()
}

pub fn set_token(token: &str) -> Result<()> {
    super::overleaf_credentials::set_token(token)
}

pub fn clear_token() -> Result<()> {
    super::overleaf_credentials::clear_token()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub host: String,
}

pub trait LinkedProject {
    fn project(&self) -> Project;
}

impl LinkedProject for store::OverleafLink {
    fn project(&self) -> Project {
        Project {
            id: self.overleaf_project_id.clone(),
            host: self.host.clone(),
        }
    }
}

impl Project {
    fn is_cloud(&self) -> bool {
        self.host == CLOUD_HOST || self.host == "overleaf.com"
    }

    pub fn git_url(&self) -> String {
        if self.is_cloud() {
            format!("https://git.overleaf.com/{}", self.id)
        } else {
            format!("https://{}/git/{}", self.host, self.id)
        }
    }

    fn git_host(&self) -> String {
        if self.is_cloud() {
            "git.overleaf.com".to_string()
        } else {
            self.host.clone()
        }
    }

    pub fn web_url(&self) -> String {
        format!("https://{}/project/{}", self.live_host(), self.id)
    }

    pub fn live_host(&self) -> String {
        if self.is_cloud() {
            CLOUD_HOST.to_string()
        } else {
            self.host.clone()
        }
    }
}

pub fn parse_project(input: &str) -> Result<Project> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(anyhow!("Paste an Overleaf project URL."));
    }
    let Some((host, segments)) = split_url(raw) else {
        return valid_id(raw)
            .map(|id| Project {
                id,
                host: "www.overleaf.com".to_string(),
            })
            .ok_or_else(bad_project);
    };
    let host = host.as_str();
    let id = match segments.iter().position(|s| *s == "project") {
        Some(at) => segments.get(at + 1).copied(),
        None if host.starts_with("git.") || segments.first() == Some(&"git") => {
            segments.iter().find(|s| valid_id(s).is_some()).copied()
        }
        None => None,
    };
    let id = id.and_then(valid_id).ok_or_else(bad_project)?;
    let host = match host.strip_prefix("git.") {
        Some(site) if site.ends_with("overleaf.com") => "www.overleaf.com".to_string(),
        Some(site) => site.to_string(),
        None => host.to_string(),
    };
    Ok(Project { id, host })
}

fn bad_project() -> system::error::Error {
    anyhow!("That does not look like an Overleaf project. Open the project in Overleaf and copy the URL from the address bar — it looks like https://www.overleaf.com/project/64f0c1a2b3d4e5f60718293a")
}

fn split_url(raw: &str) -> Option<(String, Vec<&str>)> {
    let rest = raw
        .split_once("://")
        .map(|(_, rest)| rest)
        .or_else(|| raw.starts_with("www.").then_some(raw))?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.to_ascii_lowercase();
    let path = path.split(['?', '#']).next().unwrap_or(path);
    Some((host, path.split('/').filter(|s| !s.is_empty()).collect()))
}

fn valid_id(candidate: &str) -> Option<String> {
    let id = candidate.trim();
    let ok = (6..=64).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && id.chars().any(|c| c.is_ascii_alphanumeric());
    ok.then(|| id.to_string())
}

pub struct Payload {
    pub dir: PathBuf,
    pub main: String,
    pub files: BTreeMap<String, PathBuf>,
    pub skipped: Vec<String>,
}

impl Payload {
    pub fn total_bytes(&self) -> u64 {
        self.files
            .values()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum()
    }
}

const REFERENCE_COMMANDS: &[(&str, &[&str])] = &[
    (
        "includegraphics",
        &[".pdf", ".png", ".jpg", ".jpeg", ".eps", ".svg"],
    ),
    ("input", &[".tex"]),
    ("include", &[".tex"]),
    ("bibliography", &[".bib"]),
    ("addbibresource", &[".bib"]),
];

const SUPPORT_EXTENSIONS: &[&str] = &["cls", "sty", "bst", "bib"];

pub fn collect(tex: &Path) -> Result<Payload> {
    let dir = tex
        .parent()
        .ok_or_else(|| anyhow!("the paper has no parent directory"))?;
    let root = system::paths::canonicalize(dir)?;
    let main = tex
        .file_name()
        .ok_or_else(|| anyhow!("the paper has no file name"))?
        .to_string_lossy()
        .to_string();

    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    files.insert(main.clone(), tex.to_path_buf());
    let mut total = std::fs::metadata(tex)?.len();

    let mut sources = vec![tex.to_path_buf()];
    let mut scanned: BTreeSet<PathBuf> = BTreeSet::new();
    let mut pending: Vec<Vec<String>> = support_files(&root)
        .into_iter()
        .map(|name| vec![name])
        .collect();

    while !sources.is_empty() || !pending.is_empty() {
        while let Some(path) = sources.pop() {
            if !scanned.insert(path.clone()) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                pending.extend(scan_references(&text));
            }
        }
        for reference in std::mem::take(&mut pending) {
            let Some((rel, path)) = reference.iter().find_map(|c| resolve(&root, c)) else {
                skipped.push(reference[0].clone());
                continue;
            };
            if files.contains_key(&rel) {
                continue;
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if files.len() >= MAX_FILES || total + size > MAX_TOTAL_BYTES {
                skipped.push(rel);
                continue;
            }
            total += size;
            if rel.to_ascii_lowercase().ends_with(".tex") {
                sources.push(path.clone());
            }
            files.insert(rel, path);
        }
    }
    Ok(Payload {
        dir: root,
        main,
        files,
        skipped,
    })
}

fn resolve(root: &Path, reference: &str) -> Option<(String, PathBuf)> {
    let trimmed = reference.trim().trim_matches('"');
    if trimmed.is_empty() || Path::new(trimmed).is_absolute() {
        return None;
    }
    if trimmed.split('/').any(|part| part.starts_with('.')) {
        return None;
    }
    let path = system::paths::canonicalize(root.join(trimmed)).ok()?;
    if !path.is_file() || !path.starts_with(root) {
        return None;
    }
    let rel = path
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some((rel, path))
}

fn support_files(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(std::result::Result::ok)
        .filter(|e| e.path().is_file())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| SUPPORT_EXTENSIONS.contains(&x.to_ascii_lowercase().as_str()))
        })
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect()
}

fn scan_references(source: &str) -> Vec<Vec<String>> {
    let source: String = source
        .lines()
        .map(strip_comment)
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = Vec::new();
    let mut rest = source.as_str();
    while let Some(at) = rest.find('\\') {
        rest = &rest[at + 1..];
        let name_len = rest
            .char_indices()
            .find(|(_, c)| !c.is_ascii_alphabetic())
            .map_or(rest.len(), |(i, _)| i);
        let (name, tail) = rest.split_at(name_len);
        let Some((_, extensions)) = REFERENCE_COMMANDS.iter().find(|(c, _)| *c == name) else {
            continue;
        };
        let Some((argument, after)) = braced_argument(tail) else {
            continue;
        };
        for reference in argument.split(',') {
            push_candidates(&mut out, reference, extensions);
        }
        rest = after;
    }
    out
}

fn push_candidates(out: &mut Vec<Vec<String>>, reference: &str, extensions: &[&str]) {
    let reference = reference.trim();
    if reference.is_empty() {
        return;
    }
    let mut group = vec![reference.to_string()];
    let has_extension = Path::new(reference).extension().is_some_and(|x| {
        extensions
            .iter()
            .any(|e| e[1..].eq_ignore_ascii_case(&x.to_string_lossy()))
    });
    if !has_extension {
        group.extend(extensions.iter().map(|e| format!("{reference}{e}")));
    }
    out.push(group);
}

fn braced_argument(tail: &str) -> Option<(&str, &str)> {
    let tail = tail.strip_prefix('*').unwrap_or(tail).trim_start();
    let tail = match tail.strip_prefix('[') {
        Some(rest) => rest.split_once(']')?.1.trim_start(),
        None => tail,
    };
    tail.strip_prefix('{')?.split_once('}')
}

fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'%' => return &line[..i],
            _ => i += 1,
        }
    }
    line
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Unsupported,
    Auth,
    NotFound,
}

impl Refusal {
    fn message(self) -> &'static str {
        match self {
            Refusal::Unsupported => "This Overleaf account does not have Git integration — it comes with a paid Overleaf plan. You can still upload a copy as a new project.",
            Refusal::Auth => "Overleaf rejected the Git authentication token. Generate one under Account Settings in Overleaf — and note that Git integration itself needs a paid Overleaf plan.",
            Refusal::NotFound => "Overleaf has no project with that id, or this account cannot open it.",
        }
    }
}

/// Read git's stderr for a refusal we can act on. Matched on the phrases git
/// actually prints rather than on a bare status code: git echoes the failing
/// URL, and an Overleaf project id is 24 hex characters that can contain `403`
/// by chance.
fn classify(stderr: &str) -> Option<Refusal> {
    let text = stderr.to_ascii_lowercase();
    let status = |code: &str| text.contains(&format!("returned error: {code}"));
    if status("401") || text.contains("authentication failed") {
        return Some(Refusal::Auth);
    }
    if status("403") || text.contains("premium") || text.contains("subscription") {
        return Some(Refusal::Unsupported);
    }
    if status("404") || (text.contains("repository") && text.contains("not found")) {
        return Some(Refusal::NotFound);
    }
    None
}

#[derive(Clone, Copy)]
struct Auth<'a> {
    host: &'a str,
    token: &'a str,
}

const CREDENTIAL_HELPER: &str = "!f() { host=; while IFS='=' read key value; do [ \"$key\" = host ] && host=$value; done; [ \"$host\" = \"$ORX_OVERLEAF_HOST\" ] || exit 0; echo username=git; echo \"password=$ORX_OVERLEAF_TOKEN\"; }; f";

fn git(dir: Option<&Path>, auth: Option<Auth>, args: &[&str]) -> Result<Output> {
    let mut command = super::git::git_command();
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(auth) = auth {
        command
            .env(HOST_ENV, auth.host)
            .env(TOKEN_ENV, auth.token)
            // The empty value first clears helpers configured system- and
            // user-wide, so a keychain helper cannot answer instead.
            .env("GIT_CONFIG_COUNT", "4")
            .env("GIT_CONFIG_KEY_0", "credential.helper")
            .env("GIT_CONFIG_VALUE_0", "")
            .env("GIT_CONFIG_KEY_1", "credential.helper")
            .env("GIT_CONFIG_VALUE_1", CREDENTIAL_HELPER)
            .env("GIT_CONFIG_KEY_2", "http.lowSpeedLimit")
            .env("GIT_CONFIG_VALUE_2", "1000")
            .env("GIT_CONFIG_KEY_3", "http.lowSpeedTime")
            .env("GIT_CONFIG_VALUE_3", "30");
    }
    command
        .args(args)
        .output()
        .map_err(|e| anyhow!("Could not run git: {e}"))
}

fn refuse(output: &Output) -> system::error::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    match classify(&stderr) {
        Some(refusal) => anyhow!("{}", refusal.message()),
        None => anyhow!("{}", tail(stderr.trim())),
    }
}

fn tail(text: &str) -> String {
    if text.len() <= STDERR_TAIL_BYTES {
        return text.to_string();
    }
    let start = text.len() - STDERR_TAIL_BYTES;
    let start = (start..text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    format!("…{}", &text[start..])
}

pub fn probe(project: &Project, token: &str) -> Result<()> {
    remote_head(project, token).map(|_| ())
}

pub type Baseline = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug)]
pub enum Resolution {
    TakeOverleaf,
    KeepLocal,
}

pub struct SyncOutcome {
    pub pulled: Vec<String>,
    pub pushed: Vec<String>,
    pub conflicts: Vec<String>,
    pub note: Option<String>,
    pub head: String,
    pub baseline: Baseline,
}

pub fn remote_head(project: &Project, token: &str) -> Result<String> {
    let host = project.git_host();
    let auth = Auth { host: &host, token };
    let output = git(None, Some(auth), &["ls-remote", &project.git_url(), "HEAD"])?;
    if !output.status.success() {
        return Err(refuse(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string())
}

pub fn sync(
    payload: &Payload,
    project: &Project,
    token: &str,
    baseline: &Baseline,
    resolutions: &BTreeMap<String, Resolution>,
) -> Result<SyncOutcome> {
    let host = project.git_host();
    let auth = Auth { host: &host, token };
    sync_with(
        payload,
        &project.git_url(),
        Some(auth),
        baseline,
        resolutions,
    )
}

pub fn folder_of(checkout_relative_tex: &str) -> Option<String> {
    checkout_relative_tex
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
}

pub fn to_checkout(folder: Option<&str>, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|path| match folder {
            Some(dir) => format!("{dir}/{path}"),
            None => path.clone(),
        })
        .collect()
}

pub fn from_checkout(folder: Option<&str>, path: &str) -> Option<String> {
    match folder {
        Some(dir) => path.strip_prefix(&format!("{dir}/")).map(str::to_string),
        None => Some(path.to_string()),
    }
}

fn sync_with(
    payload: &Payload,
    remote: &str,
    auth: Option<Auth>,
    baseline: &Baseline,
    resolutions: &BTreeMap<String, Resolution>,
) -> Result<SyncOutcome> {
    let temporary = TemporaryDirectory::new("orx-overleaf")?;
    let clone = temporary.path().join("project");
    let clone_arg = clone.to_string_lossy().to_string();

    let output = git(
        None,
        auth,
        &[
            "-c",
            "core.hooksPath=",
            // The bytes must round-trip: git-for-windows checks out CRLF by
            // default, and hashing a smudged working tree against the LF file
            // on disk would make every file look changed on both sides.
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.eol=lf",
            "clone",
            "--quiet",
            remote,
            &clone_arg,
        ],
    )?;
    if !output.status.success() {
        return Err(refuse(&output));
    }

    let mut notes = Vec::new();
    let remote_files = tree_files(&clone)?;
    if let Some(note) = main_document_note(&remote_files, &payload.main) {
        notes.push(note);
    }
    if !payload.skipped.is_empty() {
        notes.push(format!(
            "Not sent (missing, outside the paper's folder, or past the size limit): {}.",
            payload.skipped.join(", ")
        ));
    }

    let mut plan = plan(
        &clone,
        &remote_files,
        payload,
        baseline,
        resolutions,
        &mut notes,
    );
    let (staged, pushed_hashes) =
        stage(&clone, &remote_files, payload, baseline, &plan, &mut notes)?;
    plan.baseline.extend(pushed_hashes);
    let (head, committed) = commit_and_push(&clone, payload, auth, &staged)?;

    // The checkout is written only now. A push that fails after we had already
    // replaced the paper on disk would leave the editor showing the old text
    // over new bytes, and the next save would send that stale copy back.
    let pulled = apply(&payload.dir, baseline, &mut plan, &mut notes);

    Ok(SyncOutcome {
        pulled,
        pushed: if committed { staged } else { Vec::new() },
        conflicts: plan.conflicts,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
        head,
        baseline: plan.baseline,
    })
}

#[derive(Default)]
struct Plan {
    pulls: Vec<(String, PathBuf, Vec<u8>)>,
    conflicts: Vec<String>,
    forced: BTreeMap<String, PathBuf>,
    held: BTreeSet<String>,
    baseline: Baseline,
}

fn plan(
    clone: &Path,
    remote_files: &BTreeSet<String>,
    payload: &Payload,
    baseline: &Baseline,
    resolutions: &BTreeMap<String, Resolution>,
    notes: &mut Vec<String>,
) -> Plan {
    let mut plan = Plan::default();
    let mut deleted_here = Vec::new();
    let mut left_alone = Vec::new();
    let mut refused = Vec::new();
    let mut bytes = 0u64;
    let keep = |plan: &mut Plan, rel: &str| {
        if let Some(base) = baseline.get(rel) {
            plan.baseline.insert(rel.to_string(), base.clone());
        }
    };
    let hold = |plan: &mut Plan, rel: &str| {
        keep(plan, rel);
        plan.held.insert(rel.to_string());
    };

    for rel in remote_files {
        let Some(local_path) = confined_path(&payload.dir, rel) else {
            refused.push(rel.clone());
            hold(&mut plan, rel);
            continue;
        };
        let source = clone.join(rel);
        let Ok(metadata) = std::fs::symlink_metadata(&source) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(remote_bytes) = std::fs::read(&source) else {
            continue;
        };
        let remote_hash = hash(&remote_bytes);
        let local_hash = std::fs::read(&local_path).ok().map(|b| hash(&b));
        let base = baseline.get(rel).map(String::as_str);

        if local_hash.as_deref() == Some(remote_hash.as_str()) {
            plan.baseline.insert(rel.clone(), remote_hash);
            continue;
        }
        if !pullable(rel) && !payload.files.contains_key(rel) {
            left_alone.push(rel.clone());
            hold(&mut plan, rel);
            continue;
        }
        let we_moved = local_hash.as_deref() != base;
        let overleaf_moved = base != Some(remote_hash.as_str());

        if we_moved && !overleaf_moved {
            if local_hash.is_none() {
                deleted_here.push(rel.clone());
                hold(&mut plan, rel);
            } else {
                keep(&mut plan, rel);
            }
            continue;
        }
        let take_overleaf = match (we_moved, resolutions.get(rel)) {
            (false, _) => true,
            (true, Some(Resolution::TakeOverleaf)) => true,
            (true, Some(Resolution::KeepLocal)) => false,
            (true, None) => {
                plan.conflicts.push(rel.clone());
                hold(&mut plan, rel);
                continue;
            }
        };
        if !take_overleaf {
            plan.baseline.insert(rel.clone(), remote_hash);
            if !payload.files.contains_key(rel) {
                match system::paths::canonicalize(&local_path) {
                    Ok(real) if real.starts_with(&payload.dir) => {
                        plan.forced.insert(rel.clone(), real);
                    }
                    Err(_) if local_hash.is_none() => {
                        deleted_here.push(rel.clone());
                        hold(&mut plan, rel);
                    }
                    _ => {
                        refused.push(rel.clone());
                        hold(&mut plan, rel);
                    }
                }
            }
            continue;
        }
        if plan.pulls.len() >= MAX_FILES || bytes + metadata.len() > MAX_TOTAL_BYTES {
            refused.push(rel.clone());
            hold(&mut plan, rel);
            continue;
        }
        bytes += metadata.len();
        plan.baseline.insert(rel.clone(), remote_hash);
        plan.pulls.push((rel.clone(), local_path, remote_bytes));
    }

    if !deleted_here.is_empty() {
        notes.push(format!(
            "Still on Overleaf, deleted here: {}. Delete them in Overleaf too if that was the intent.",
            deleted_here.join(", ")
        ));
    }
    if !left_alone.is_empty() {
        notes.push(format!(
            "Left on Overleaf, not part of a paper: {}.",
            left_alone.join(", ")
        ));
    }
    if !refused.is_empty() {
        notes.push(format!(
            "Not pulled (unsafe path, or past the size limit): {}.",
            refused.join(", ")
        ));
    }
    plan
}

fn apply(dir: &Path, baseline: &Baseline, plan: &mut Plan, notes: &mut Vec<String>) -> Vec<String> {
    let mut pulled = Vec::new();
    let mut failed = Vec::new();
    for (rel, path, bytes) in std::mem::take(&mut plan.pulls) {
        match write_pulled(dir, &path, &bytes) {
            Ok(()) => pulled.push(rel),
            Err(_) => {
                match baseline.get(&rel) {
                    Some(base) => plan.baseline.insert(rel.clone(), base.clone()),
                    None => plan.baseline.remove(&rel),
                };
                failed.push(rel);
            }
        }
    }
    if !failed.is_empty() {
        notes.push(format!(
            "Could not write Overleaf's copy of {} — check that nothing in the paper's folder is a symlink or read-only.",
            failed.join(", ")
        ));
    }
    pulled
}

fn stage(
    clone: &Path,
    remote_files: &BTreeSet<String>,
    payload: &Payload,
    baseline: &Baseline,
    plan: &Plan,
    notes: &mut Vec<String>,
) -> Result<(Vec<String>, Baseline)> {
    let mut staged = Vec::new();
    let mut deleted_there = Vec::new();
    let mut pushed_hashes = Baseline::new();
    let pulling: BTreeSet<&String> = plan.pulls.iter().map(|(rel, _, _)| rel).collect();
    for (rel, source) in payload.files.iter().chain(plan.forced.iter()) {
        if plan.held.contains(rel) || pulling.contains(rel) {
            continue;
        }
        if !remote_files.contains(rel) && baseline.contains_key(rel) {
            deleted_there.push(rel.clone());
            pushed_hashes.insert(rel.clone(), baseline[rel].clone());
            continue;
        }
        let Ok(bytes) = std::fs::read(source) else {
            continue;
        };
        let hashed = hash(&bytes);
        if plan.baseline.get(rel) == Some(&hashed) {
            continue;
        }
        let destination = clone.join(rel);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&destination, &bytes)?;
        staged.push(rel.clone());
        pushed_hashes.insert(rel.clone(), hashed);
    }
    if !deleted_there.is_empty() {
        notes.push(format!(
            "Deleted on Overleaf but still here: {}. Not sent back — delete them here too if that was the intent.",
            deleted_there.join(", ")
        ));
    }
    Ok((staged, pushed_hashes))
}

fn commit_and_push(
    clone: &Path,
    payload: &Payload,
    auth: Option<Auth>,
    staged: &[String],
) -> Result<(String, bool)> {
    if staged.is_empty() {
        return Ok((head_sha(clone)?, false));
    }
    // `:(literal)` because a real figure can be named `fig[1].png`, and git
    // would otherwise read the name as a pathspec that matches nothing.
    let literal: Vec<String> = staged
        .iter()
        .map(|rel| format!(":(literal){rel}"))
        .collect();
    let mut add = vec!["-c", "core.autocrlf=false", "add", "--force", "--"];
    add.extend(literal.iter().map(String::as_str));
    let output = git(Some(clone), None, &add)?;
    if !output.status.success() {
        return Err(refuse(&output));
    }

    let unchanged = git(Some(clone), None, &["diff", "--cached", "--quiet"])
        .map(|o| o.status.success())
        .unwrap_or(false);
    if unchanged {
        return Ok((head_sha(clone)?, false));
    }

    let message = format!("Update {} from orx", payload.main);
    let mut commit = vec![
        "-c",
        "commit.gpgSign=false",
        "-c",
        "core.hooksPath=",
        "commit",
        "--quiet",
        "--no-verify",
        "--no-gpg-sign",
        "-m",
        &message,
    ];
    if !has_identity(clone) {
        let mut with_identity = vec![
            "-c",
            "user.name=orx",
            "-c",
            "user.email=orx@openresearch.sh",
        ];
        with_identity.append(&mut commit);
        commit = with_identity;
    }
    let output = git(Some(clone), None, &commit)?;
    if !output.status.success() {
        return Err(refuse(&output));
    }

    let branch = git(Some(clone), None, &["symbolic-ref", "--short", "HEAD"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "master".to_string());
    let refspec = format!("HEAD:refs/heads/{branch}");
    let output = git(
        Some(clone),
        auth,
        &["push", "--quiet", "--no-verify", "origin", &refspec],
    )?;
    if !output.status.success() {
        return Err(refuse(&output));
    }
    Ok((head_sha(clone)?, true))
}

fn has_identity(clone: &Path) -> bool {
    git(Some(clone), None, &["var", "GIT_COMMITTER_IDENT"])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn head_sha(clone: &Path) -> Result<String> {
    Ok(git(Some(clone), None, &["rev-parse", "HEAD"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default())
}

fn tree_files(clone: &Path) -> Result<BTreeSet<String>> {
    if !git(
        Some(clone),
        None,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
    )
    .map(|o| o.status.success())
    .unwrap_or(false)
    {
        return Ok(BTreeSet::new());
    }
    let output = git(
        Some(clone),
        None,
        &["ls-tree", "-r", "-z", "--name-only", "HEAD"],
    )?;
    if !output.status.success() {
        return Err(refuse(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect())
}

pub(crate) fn confined_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    let path = Path::new(rel);
    let ordinary = path.components().all(|c| match c {
        Component::Normal(name) => !name.to_string_lossy().starts_with('.'),
        _ => false,
    });
    (!path.is_absolute() && ordinary).then(|| dir.join(path))
}

pub(crate) fn pullable(rel: &str) -> bool {
    has_extension(rel, PULLABLE_EXTENSIONS)
}

pub(crate) fn text_doc(rel: &str) -> bool {
    has_extension(rel, TEXT_EXTENSIONS)
}

fn has_extension(rel: &str, extensions: &[&str]) -> bool {
    Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.contains(&e.to_ascii_lowercase().as_str()))
}

pub(crate) fn write_pulled(dir: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        // Checked before anything is created: `create_dir_all` follows a
        // symlinked component, which would leave directories outside the paper
        // even though the refusal below stops the bytes.
        let mut existing = parent;
        while !existing.exists() {
            match existing.parent() {
                Some(up) => existing = up,
                None => break,
            }
        }
        if !system::paths::canonicalize(existing)?.starts_with(dir) {
            return Err(anyhow!(
                "{} resolves outside the paper's folder",
                parent.display()
            ));
        }
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(anyhow!("{} is a symlink", path.display()));
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn main_document_note(remote_files: &BTreeSet<String>, main: &str) -> Option<String> {
    let others: Vec<&str> = remote_files
        .iter()
        .filter(|rel| !rel.contains('/') && rel.to_ascii_lowercase().ends_with(".tex"))
        .map(String::as_str)
        .filter(|rel| *rel != main)
        .collect();
    (!others.is_empty()).then(|| {
        format!(
            "Overleaf's project also has {}. Set {main} as the main document there, or it will keep compiling the other file.",
            others.join(", ")
        )
    })
}

pub fn upload_form_html(payload: &Payload) -> Result<String> {
    if payload.total_bytes() > MAX_UPLOAD_BYTES {
        return Err(anyhow!(
            "This paper and its figures are larger than {}, which is more than an Overleaf upload can carry. Link an Overleaf project and push over Git instead.",
            system::data_dir::human_bytes(MAX_UPLOAD_BYTES)
        ));
    }
    let engine = payload
        .files
        .get(&payload.main)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|source| crate::local::latex::program_from_source(&source))
        .map(super::latex::Program::binary);
    let mut fields = String::new();
    for (rel, path) in &payload.files {
        let bytes = std::fs::read(path)?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let uri = format!("data:{};base64,{encoded}", mime_for(rel));
        fields.push_str(&hidden("snip_uri[]", &uri));
        fields.push_str(&hidden("snip_name[]", rel));
    }
    fields.push_str(&hidden("main_document", &payload.main));
    if let Some(engine) = engine {
        fields.push_str(&hidden("engine", engine));
    }
    Ok(format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>Opening Overleaf…</title></head>\
<body><p>Opening Overleaf…</p>\
<form id=\"upload\" method=\"post\" action=\"https://www.overleaf.com/docs\" accept-charset=\"utf-8\">{fields}\
<noscript><button type=\"submit\">Continue to Overleaf</button></noscript></form>\
<script>document.getElementById('upload').submit();</script></body></html>"
    ))
}

fn hidden(name: &str, value: &str) -> String {
    format!(
        "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
        escape(name),
        escape(value)
    )
}

pub(crate) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn mime_for(name: &str) -> &'static str {
    let extension = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "eps" => "application/postscript",
        _ => "text/plain",
    }
}
