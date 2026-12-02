//! The user's OpenResearch instructions: one file in the config directory that
//! orx appends to every agent's playbook. Agents change it only through a card
//! the user approves.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::{
    ChatHost, OrxDisplay, OrxKind, OrxSource, PromptAnswer, TurnOverrides, WirePrompt,
    ORX_MESSAGE_PREFIX,
};
use crate::error::{anyhow, bail, Context, Result};
use crate::store::StoredChatSession;

pub fn path() -> PathBuf {
    let dir = crate::config::config_dir();
    // Each test thread gets its own file, so one test's instructions never reach another's turns.
    dir.join("AGENTS.md")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub content: String,
    pub version: String,
    pub exists: bool,
}

pub fn version(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

/// The file as it is; a missing file reads as empty.
pub fn read(path: &Path) -> Result<Snapshot> {
    let (content, exists) = match std::fs::read_to_string(path) {
        Ok(content) => (content, true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (String::new(), false),
        Err(error) => bail!(
            "Couldn't read your OpenResearch instructions at {}: {error}. Fix the file, or delete it to start over.",
            path.display()
        ),
    };
    Ok(Snapshot {
        version: version(&content),
        content,
        exists,
    })
}

/// Saves `content` if the file is still at `base_version`; otherwise returns the file as it is now.
pub fn write(
    path: &Path,
    content: &str,
    base_version: &str,
) -> Result<std::result::Result<Snapshot, Snapshot>> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("Couldn't create {}", parent.display()))?;
    // Held across processes: dashboards with different data directories share this file.
    let lock_path = parent.join("AGENTS.md.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("Couldn't open {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("Couldn't lock {}", lock_path.display()))?;
    let _lock = crate::file_lock::FileLock::new(lock);
    let current = read(path)?;
    // Already saved, as when an approval is answered again after the agent couldn't be told.
    if current.exists && current.content == content {
        return Ok(Ok(current));
    }
    if current.version != base_version {
        return Ok(Err(current));
    }
    // Writes through a symlink, so instructions kept with the user's dotfiles stay there.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    crate::local::git::atomic_write_with_mode(&target, content.as_bytes(), None).with_context(
        || {
            format!(
                "Couldn't save your OpenResearch instructions to {}",
                target.display()
            )
        },
    )?;
    Ok(Ok(Snapshot {
        version: version(content),
        content: content.to_string(),
        exists: true,
    }))
}

/// The change as `git diff` shows it, every line in context, for the card.
fn diff(old: &str, new: &str) -> Result<String> {
    let dir = crate::local::git::TemporaryDirectory::new("orx-instructions-diff")?;
    for (side, content) in [("a", old), ("b", new)] {
        std::fs::create_dir(dir.path().join(side))?;
        std::fs::write(dir.path().join(side).join("AGENTS.md"), content)?;
    }
    let out = crate::local::git::git_command()
        .current_dir(dir.path())
        .args([
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--no-prefix",
        ])
        .args(["--unified=100000", "a/AGENTS.md", "b/AGENTS.md"])
        .output()
        .context("Couldn't run git to show the proposed change")?;
    // `--no-index` exits 1 when the files differ.
    if out.status.code() != Some(1) {
        bail!(
            "git couldn't compare the proposed instructions: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl ChatHost {
    /// Shows the user a card offering `content` as their new instructions. Returns what the agent is told.
    pub async fn propose_instructions(
        self: &Arc<Self>,
        session_id: &str,
        content: String,
    ) -> Result<String> {
        let current = read(&path())?;
        if current.content == content {
            return Ok("Your draft matches the user's OpenResearch instructions, so there is nothing to propose.".into());
        }
        let prompt = WirePrompt {
            kind: "instructions".into(),
            diff: Some(diff(&current.content, &content)?),
            instructions: Some(content),
            instructions_version: Some(current.version),
            ..Default::default()
        };
        let prompt_id = format!("instructions_{}", uuid::Uuid::new_v4());
        self.post_card(session_id, &prompt_id, prompt).await?;
        Ok("Your proposed OpenResearch instructions are waiting for the user on a card in this chat. \
            Nothing has changed yet, so don't say it has. A message here will tell you when they approve or decline it."
            .into())
    }

    /// Saves an approved proposal, resolves its card and tells the agent the outcome.
    pub(super) async fn answer_instructions(
        self: &Arc<Self>,
        session: StoredChatSession,
        prompt: WirePrompt,
        req: PromptAnswer,
    ) -> Result<()> {
        if req.from.is_some() {
            bail!("Only the user can change their OpenResearch instructions.");
        }
        let told = if req.approve {
            let content = prompt.instructions.unwrap_or_default();
            let base = prompt.instructions_version.unwrap_or_default();
            let file = path();
            let written = tokio::task::spawn_blocking(move || write(&file, &content, &base))
                .await
                .context("Couldn't save your OpenResearch instructions")??;
            if written.is_err() {
                bail!("Your OpenResearch instructions changed after the agent proposed this, so approving it would undo that change. Decline it and ask the agent to propose again.");
            }
            "The user approved your proposed OpenResearch instructions, and they are saved. New OpenResearch chats start with them. Chats already open, this one included, may keep the instructions they started with until their agent restarts."
        } else {
            "The user declined your proposed change to their OpenResearch instructions, so they stay as they were."
        };
        // The card stays open until the agent is told, so a failed send can be answered again.
        self.send_message(
            &session.id,
            format!("{ORX_MESSAGE_PREFIX}{told}"),
            TurnOverrides::default(),
            Vec::new(),
            Vec::new(),
            None,
            Some(OrxDisplay {
                text: told.into(),
                source: OrxSource {
                    kind: OrxKind::Message,
                    from: None,
                    status: None,
                },
            }),
        )
        .await
        .context("The agent couldn't be told your answer. Answer the card again to retry")?;
        self.resolve_prompt_card(&req);
        Ok(())
    }
}
