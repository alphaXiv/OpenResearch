use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;

use system::error::{anyhow, Context, Result};

pub struct ManagedEnv {
    pub name: &'static str,
    pub label: &'static str,
    pub min_python: (u32, u32),
    pub requirement: &'static str,
    pub ready_check: &'static str,
    pub override_var: Option<&'static str>,
}

impl ManagedEnv {
    pub fn dir(&self) -> PathBuf {
        system::paths::config_dir().join("envs").join(self.name)
    }

    pub fn python(&self) -> PathBuf {
        python_in(&self.dir())
    }

    pub fn override_python(&self) -> Option<String> {
        let var = self.override_var?;
        std::env::var(var)
            .ok()
            .filter(|python| !python.trim().is_empty())
            .or_else(|| system::shell_env::synced_env_var(var))
    }

    pub fn interpreter(&self) -> String {
        if let Some(python) = self.override_python() {
            return python;
        }
        let managed = self.python();
        if managed.exists() {
            return managed.to_string_lossy().into_owned();
        }
        "python3".to_string()
    }

    pub fn require_caller_override(
        &self,
        caller_overrides: &std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        let Some(var) = self.override_var else {
            return Ok(());
        };
        let Some(caller) = caller_overrides.get(var) else {
            return Ok(());
        };
        let caller = caller.trim();
        let own = self.override_python();
        if caller.is_empty() || own.as_deref().map(str::trim) == Some(caller) {
            return Ok(());
        }
        let own = match own {
            Some(python) => format!("{var} set to {python}"),
            None => format!("its managed environment at {}", self.dir().display()),
        };
        Err(anyhow!(
            "This shell sets {var} to {caller}, but orx up runs {} with {own}. Add {var} in \
             Settings → Environment so every {} call uses it, or restart orx up from this shell.",
            self.label,
            self.label
        ))
    }

    async fn ready(&self, python: &Path) -> bool {
        system::process::tokio_command(python)
            .args(["-c", self.ready_check])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map(|status| status.success())
            .unwrap_or(false)
    }

    pub async fn ensure(&self) -> Result<PathBuf> {
        self.ensure_in(self.dir()).await
    }

    async fn ensure_in(&self, env_dir: PathBuf) -> Result<PathBuf> {
        static INSTALL_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        let _install = INSTALL_LOCK
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;
        let python = python_in(&env_dir);
        let _env_lock = lock_env(&env_dir).await;
        if python.exists() && self.ready(&python).await {
            return Ok(python);
        }
        let base = base_python(self.min_python, self.label).await?;
        let staged_dir = env_dir.with_extension("new");
        let staged_python = python_in(&staged_dir);
        let retired_dir = env_dir.with_extension("old");
        for leftover in [&staged_dir, &retired_dir] {
            if leftover.exists() {
                std::fs::remove_dir_all(leftover)
                    .with_context(|| format!("Could not remove {}", leftover.display()))?;
            }
        }
        if let Some(parent) = env_dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let via_uv = !self.create_venv(base, &staged_dir).await?;
        eprintln!(
            "orx: installing {} for {} (one time)…",
            self.requirement, self.label
        );
        let status = if via_uv {
            system::process::tokio_command("uv")
                .args(["pip", "install", "--quiet", "--python"])
                .arg(&staged_python)
                .arg(self.requirement)
                .status()
                .await?
        } else {
            system::process::tokio_command(&staged_python)
                .args([
                    "-m",
                    "pip",
                    "install",
                    "--quiet",
                    "--disable-pip-version-check",
                    self.requirement,
                ])
                .status()
                .await?
        };
        if !status.success() || !self.ready(&staged_python).await {
            return Err(anyhow!(
                "Could not install {} into the {} environment at {}.",
                self.requirement,
                self.label,
                env_dir.display()
            ));
        }

        let replaces = env_dir.exists();
        if replaces {
            std::fs::rename(&env_dir, &retired_dir).with_context(|| {
                format!(
                    "Could not replace the {} environment at {}",
                    self.label,
                    env_dir.display()
                )
            })?;
        }
        if let Err(error) = std::fs::rename(&staged_dir, &env_dir) {
            if replaces {
                std::fs::rename(&retired_dir, &env_dir).with_context(|| {
                    format!(
                        "Could not restore the {} environment from {}",
                        self.label,
                        retired_dir.display()
                    )
                })?;
            }
            return Err(error).with_context(|| {
                format!(
                    "Could not move the new {} environment to {}",
                    self.label,
                    env_dir.display()
                )
            });
        }
        if replaces {
            let _ = std::fs::remove_dir_all(&retired_dir);
        }
        Ok(python)
    }

    async fn create_venv(&self, base: &str, env_dir: &Path) -> Result<bool> {
        let venv = system::process::tokio_command(base)
            .args(["-m", "venv"])
            .arg(env_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await?;
        if venv.status.success() {
            return Ok(true);
        }
        let venv_error = first_line(&venv.stderr);
        if env_dir.exists() {
            std::fs::remove_dir_all(env_dir)?;
        }
        let uv = system::process::tokio_command("uv")
            .args(["venv", "--quiet", "--python", base])
            .arg(env_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await;
        match uv {
            Ok(uv) if uv.status.success() => Ok(false),
            Ok(uv) => Err(anyhow!(
                "Could not create the {} environment at {} with `{base} -m venv` ({venv_error}) \
                 or with uv ({}).",
                self.label,
                env_dir.display(),
                first_line(&uv.stderr)
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(anyhow!(
                "Could not create the {} environment at {}: `{base} -m venv` failed \
                 ({venv_error}). Install uv (https://docs.astral.sh/uv/) or your Python's venv \
                 package, such as `sudo apt install python3-venv`, and retry.",
                self.label,
                env_dir.display()
            )),
            Err(error) => Err(anyhow!("Could not run uv: {error}")),
        }
    }
}

fn first_line(output: &[u8]) -> String {
    let output = String::from_utf8_lossy(output);
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no output")
        .to_string()
}

fn python_in(env_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        env_dir.join("Scripts").join("python.exe")
    } else {
        env_dir.join("bin").join("python")
    }
}

fn parse_python_version(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.trim().split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

pub async fn base_python(min_python: (u32, u32), label: &str) -> Result<&'static str> {
    let mut too_old = None;
    for candidate in [
        "python3",
        "python",
        "python3.14",
        "python3.13",
        "python3.12",
        "python3.11",
        "python3.10",
    ] {
        let Some(version) = system::process::tokio_command(candidate)
            .args([
                "-c",
                "import sys, venv; print('%d.%d' % sys.version_info[:2])",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .await
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| parse_python_version(&String::from_utf8_lossy(&output.stdout)))
        else {
            continue;
        };
        if version >= min_python {
            return Ok(candidate);
        }
        too_old.get_or_insert((candidate, version));
    }
    let (min_major, min_minor) = min_python;
    Err(match too_old {
        Some((candidate, (major, minor))) => anyhow!(
            "{label} needs Python {min_major}.{min_minor} or newer, but `{candidate}` is Python \
             {major}.{minor}. Install a newer Python and retry."
        ),
        None => anyhow!("{label} needs Python {min_major}.{min_minor} or newer."),
    })
}

async fn lock_env(env_dir: &Path) -> Option<system::lock::FileLock> {
    let lock_path = env_dir.with_extension("lock");
    std::fs::create_dir_all(lock_path.parent()?).ok()?;
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .ok()?;
    tokio::task::spawn_blocking(move || {
        lock_file
            .lock()
            .map(|()| system::lock::FileLock::new(lock_file))
            .ok()
    })
    .await
    .ok()?
}
