use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::{DeleteArgs, DeleteCommand};
use system::error::{anyhow, Context, Result};

const CONFIRM_DATABASE: &str = "DELETE DATABASE";
const CONFIRM_CLI: &str = "DELETE CLI";
const CONFIRM_ALL: &str = "DELETE ALL";
const AGENT_SESSION_ENV_VARS: &[&str] = &[
    system::shell_env::CHAT_HARNESS_ENV,
    system::shell_env::CHAT_SESSION_ENV,
    system::shell_env::LOCAL_SESSION_ENV,
    "CODEX_THREAD_ID",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "OPENCODE",
    "CURSOR_AGENT",
];

pub async fn run(args: DeleteArgs) -> Result<()> {
    require_direct_human_session(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        agent_session_present(),
    )?;

    let confirmed_targets = DeleteTargets::resolve(args.command)?;
    confirmed_targets.print();
    confirm(args.command)?;

    let mut lifecycle_lock = system::lock::open_lifecycle_lock()?;
    let free = match lifecycle_lock.try_write() {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
        Err(error) => return Err(lock_error(error)),
    };
    if !free {
        if let Some(pid) = stop_idle_server().await? {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                match lifecycle_lock.try_write() {
                    Ok(_) => break,
                    Err(error) if error.kind() != io::ErrorKind::WouldBlock => {
                        return Err(lock_error(error))
                    }
                    Err(_) if Instant::now() >= deadline => {
                        return Err(anyhow!(
                            "OpenResearch was still running a minute after its background server (process {pid}) agreed to stop. End that process, quit the OpenResearch app, close `orx up` and `orx serve`, then run `orx delete` again."
                        ))
                    }
                    Err(_) => {}
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    let _lifecycle_guard = lifecycle_lock.try_write().map_err(lock_error)?;
    let targets = DeleteTargets::resolve(args.command)?;
    if targets != confirmed_targets {
        return Err(anyhow!(
            "The deletion targets changed while awaiting confirmation. Review them and run the command again."
        ));
    }

    for database in &targets.databases {
        crate::store_import::remove_with_sidecars(database)?;
        println!("✓ Deleted {} and its SQLite sidecars.", database.display());
    }
    if let Some(executable) = &targets.executable {
        std::fs::remove_file(executable)
            .map_err(|error| anyhow!("Could not delete {}: {error}", executable.display()))?;
        println!("✓ Deleted the orx CLI at {}.", executable.display());
        if let Some(receipt) = &targets.receipt {
            match std::fs::remove_file(receipt) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => eprintln!(
                    "Warning: the CLI was deleted, but its installer receipt remains: Could not delete {}: {error}",
                    receipt.display()
                ),
            }
        }
    }
    Ok(())
}

fn lock_error(error: io::Error) -> system::error::Error {
    if error.kind() == io::ErrorKind::WouldBlock {
        anyhow!(
            "Another OpenResearch process is running. Quit the OpenResearch app, close `orx up` and `orx serve`, and end any active runs, then run `orx delete` again."
        )
    } else {
        anyhow!("Could not lock OpenResearch for deletion: {error}")
    }
}

async fn stop_idle_server() -> Result<Option<u32>> {
    let data_dir = crate::commands::remote_host::canonical_data_dir()?;
    let server = match crate::commands::remote_host::ServerDescriptor::live(&data_dir).await {
        Ok(Some(server)) => server,
        Ok(None) => return Ok(None),
        Err(error) => {
            return Err(anyhow!(
                "OpenResearch is running, but orx could not reach its server: {error:#}. Quit the OpenResearch app and `orx up`, then run `orx delete` again."
            ))
        }
    };
    let (pid, port) = (server.pid, server.port);
    let response = system::net::loopback_client()
        .build()?
        .post(format!(
            "http://127.0.0.1:{port}{}",
            <crate::commands::up::app_window::StopHeadlessIfIdle as crate::commands::up::command::Command>::PATH
        ))
        .bearer_auth(&server.token)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|error| {
            anyhow!(
                "Could not ask the OpenResearch server (process {pid}, port {port}) to stop: {error}. Quit it, then run `orx delete` again."
            )
        })?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(anyhow!(
            "OpenResearch is running (process {pid}, port {port}). Quit the OpenResearch app or stop that `orx up`, then run `orx delete` again."
        ));
    }
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(anyhow!(
            "The OpenResearch server (process {pid}, port {port}) refused to stop ({status}): {body}. Quit it, then run `orx delete` again."
        ));
    }
    #[derive(serde::Deserialize)]
    struct Answer {
        stopping: bool,
    }
    let answer: Answer = serde_json::from_str(&body).map_err(|error| {
        anyhow!(
            "The OpenResearch server (process {pid}, port {port}) gave an answer orx can't read ({error}): {body}. Quit it, then run `orx delete` again."
        )
    })?;
    if !answer.stopping {
        return Err(anyhow!(
            "OpenResearch is running in the background (process {pid}, port {port}) and is still busy with runs, chats or an open dashboard. Let them finish or stop them, close the dashboard, then run `orx delete` again."
        ));
    }
    Ok(Some(pid))
}

fn agent_session_present() -> bool {
    AGENT_SESSION_ENV_VARS
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
}

fn require_direct_human_session(terminal: bool, agent_session: bool) -> Result<()> {
    if agent_session {
        return Err(anyhow!(
            "`orx delete` cannot run from an OpenResearch agent session. Run it directly in your terminal."
        ));
    }
    if !terminal {
        return Err(anyhow!(
            "`orx delete` requires an interactive terminal and cannot be piped."
        ));
    }
    Ok(())
}

fn confirm(command: DeleteCommand) -> Result<()> {
    let phrase = match command {
        DeleteCommand::Database => CONFIRM_DATABASE,
        DeleteCommand::Cli => CONFIRM_CLI,
        DeleteCommand::All => CONFIRM_ALL,
    };
    print!("Type {phrase} to continue: ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer.trim_end() != phrase {
        return Err(anyhow!("Confirmation did not match; nothing was deleted."));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct DeleteTargets {
    databases: Vec<PathBuf>,
    executable: Option<PathBuf>,
    receipt: Option<PathBuf>,
}

impl DeleteTargets {
    fn resolve(command: DeleteCommand) -> Result<Self> {
        let delete_database = matches!(command, DeleteCommand::Database | DeleteCommand::All);
        let delete_cli = matches!(command, DeleteCommand::Cli | DeleteCommand::All);
        let executable = delete_cli
            .then(std::env::current_exe)
            .transpose()?
            .map(|path| system::paths::canonicalize(&path).unwrap_or(path));
        if let Some(executable) = &executable {
            if let Ok(crate::updates::InstallChannel::AppBundle(root)) =
                crate::updates::detect_channel(executable)
            {
                return Err(anyhow!(
                    "This `orx` is the OpenResearch app's binary ({}).\n\
                     Deleting it would break the app, so `orx delete` won't.\n\
                     To remove the app, drag {} to the Trash. `orx delete database` \
                     still works.",
                    executable.display(),
                    root.display()
                ));
            }
        }
        let receipt = match &executable {
            Some(executable) => match crate::updates::load_receipt() {
                Ok(receipt) => receipt.and_then(|receipt| {
                    let prefix = PathBuf::from(receipt.install_prefix);
                    let prefix = system::paths::canonicalize(&prefix).unwrap_or(prefix);
                    crate::updates::exe_matches_prefix(executable, &prefix)
                        .then(crate::updates::receipt_path)
                }),
                Err(error) => {
                    eprintln!("Warning: could not read the installer receipt: {error}");
                    None
                }
            },
            None => None,
        };
        Ok(Self {
            databases: if delete_database {
                let dir = system::paths::data_dir();
                let legacy = dir.join(store::LEGACY_STORE_FILE);
                let upgrading = dir.join(crate::store_import::UPGRADING_FILE);
                let importing = dir.join(store::IMPORTING_STORE_FILE);
                let mut databases = Vec::new();
                for leftover in [legacy, upgrading, importing] {
                    for file in crate::store_import::with_sidecars(&leftover) {
                        if file
                            .try_exists()
                            .with_context(|| format!("Could not read {}", file.display()))?
                        {
                            databases.push(leftover);
                            break;
                        }
                    }
                }
                databases.push(dir.join(store::STORE_FILE));
                databases
            } else {
                Vec::new()
            },
            executable,
            receipt,
        })
    }

    fn print(&self) {
        println!("This permanently deletes:");
        for database in &self.databases {
            println!("  Database: {}", database.display());
        }
        if !self.databases.is_empty() {
            println!("  External project folders will not be deleted.");
        }
        if let Some(executable) = &self.executable {
            println!("  CLI executable: {}", executable.display());
        }
        if let Some(receipt) = &self.receipt {
            println!("  Installer receipt: {}", receipt.display());
        }
    }
}
