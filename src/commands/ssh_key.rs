use account::credentials::Credentials;
use account::openresearch::OpenResearch;
use compute::ssh_identity::{self, fingerprint, key_comment};
use system::error::{anyhow, Result};
use system::output::print_table;

pub(crate) const DEFAULT_KEY: &str = "~/.ssh/id_ed25519.pub";

const REGISTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

pub(crate) async fn ensure_default_registered(creds: &Credentials) -> Result<bool> {
    tokio::time::timeout(REGISTER_TIMEOUT, async {
        let ssh_dir = system::config::home_dir()
            .ok_or_else(|| anyhow!("Couldn't locate your home directory."))?
            .join(".ssh");
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&ssh_dir)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(ssh_dir.join(".orx-key-setup.lock"))?;
        let mut lock = fd_lock::RwLock::new(file);
        let _guard = lock
            .try_write()
            .map_err(|_| anyhow!("SSH key setup is already running. Try again shortly."))?;
        let existing = OpenResearch::new(creds).ssh_keys().await?;
        let line = ensure_default_public_key(&ssh_dir).await?;
        let fp =
            fingerprint(&line).ok_or_else(|| anyhow!("{DEFAULT_KEY} isn't an SSH public key."))?;
        if existing
            .ssh_keys
            .iter()
            .any(|key| fingerprint(&key.public_key).as_deref() == Some(fp.as_str()))
        {
            return Ok(false);
        }
        OpenResearch::new(creds)
            .create_ssh_key(&device_name(&line), &line)
            .await?;
        Ok(true)
    })
    .await
    .map_err(|_| anyhow!("SSH key setup timed out. Try again."))?
}

pub(crate) async fn default_key_fingerprint() -> Option<String> {
    let body = tokio::fs::read_to_string(expand(DEFAULT_KEY)).await.ok()?;
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .and_then(ssh_identity::sha256_fingerprint)
}

async fn ensure_default_public_key(ssh_dir: &std::path::Path) -> Result<String> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    let private = ssh_dir.join("id_ed25519");
    let public = ssh_dir.join("id_ed25519.pub");
    if !public.try_exists()? {
        let mut command = system::process::tokio_command("ssh-keygen");
        if private.try_exists()? {
            println!("Restoring the public-key file from the existing private key\u{2026}");
            command.args(["-y", "-P", "", "-f"]).arg(&private);
        } else {
            println!("Creating ~/.ssh/id_ed25519 and its public-key file\u{2026}");
            command
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(&private);
        }
        let output = command
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await?;
        if !output.status.success() {
            return Err(anyhow!("Couldn't prepare ~/.ssh/id_ed25519.pub. Existing keys were preserved. If the private key is passphrase-protected, restore its public-key file manually."));
        }
        if !public.try_exists()? {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&public)
                .await?;
            file.write_all(&output.stdout).await?;
            file.flush().await?;
        }
    }
    if !private.is_file() {
        return Err(anyhow!("~/.ssh/id_ed25519.pub exists, but its private key is missing. Restore ~/.ssh/id_ed25519; no keys were overwritten."));
    }
    let body = tokio::fs::read_to_string(&public).await?;
    let line = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if line.starts_with("-----BEGIN") || fingerprint(line).is_none() {
        return Err(anyhow!(
            "~/.ssh/id_ed25519.pub is not an SSH public key. Nothing was uploaded."
        ));
    }
    Ok(line.to_string())
}

fn expand(path: &str) -> std::path::PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => system::config::home_dir()
            .map(|h| h.join(rest))
            .unwrap_or_else(|| path.into()),
        None => path.into(),
    }
}

fn device_name(line: &str) -> String {
    key_comment(line)
        .or_else(|| {
            system::process::command("hostname")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|h| !h.is_empty())
        })
        .unwrap_or_else(|| "this computer".to_string())
}

pub async fn add(path: Option<String>) -> Result<()> {
    let creds = account::credentials::require_credentials().await?;
    match path {
        Some(path) => add_with_creds(&creds, path).await,
        None => {
            if ensure_default_registered(&creds).await? {
                println!(
                    "\u{2713} Registered {DEFAULT_KEY}. Your private key stays on this computer."
                );
            } else {
                println!("\u{2713} {DEFAULT_KEY} is already registered.");
            }
            Ok(())
        }
    }
}

async fn add_with_creds(creds: &Credentials, path: String) -> Result<()> {
    let resolved = expand(&path);

    let shown = ssh_identity::tilde(&resolved);
    let body = tokio::fs::read_to_string(&resolved).await.map_err(|_| {
        anyhow!(
            "Couldn't read {shown}. Pass the path to your public key, or create one:\n  \
             ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519\n  orx ssh-key add {DEFAULT_KEY}"
        )
    })?;
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return Err(anyhow!("{shown} is empty."));
    }
    if line.starts_with("-----BEGIN") {
        return Err(anyhow!(
            "{shown} is a private key — don't share it.\nRegister the matching public \
             key instead (usually the same name with .pub)."
        ));
    }

    let fp = fingerprint(line).ok_or_else(|| anyhow!("{shown} isn't an SSH public key."))?;
    if let Ok(existing) = OpenResearch::new(creds).ssh_keys().await {
        if let Some(dup) = existing
            .ssh_keys
            .iter()
            .find(|k| fingerprint(&k.public_key).as_deref() == Some(fp.as_str()))
        {
            println!(
                "This key is already registered as \u{201c}{}\u{201d}.",
                dup.name
            );
            return Ok(());
        }
    }

    let name = device_name(line);
    let key = OpenResearch::new(creds).create_ssh_key(&name, line).await.map_err(|err| {
        if err.is::<account::openresearch::Unauthorized>() {
            anyhow!(
                "The server wouldn't register a key with this token.\n  \
                 • It may predate `orx ssh-key add` — add the key to your OpenResearch account instead.\n  \
                 • Or you're on a box: a box's token can't add keys, so run this\n    \
                 on your own computer."
            )
        } else {
            err
        }
    })?;
    println!(
        "\u{2713} Registered SSH key \u{201c}{}\u{201d}.",
        key.ssh_key.name
    );
    println!("  Boxes in your orgs now accept this computer, including any already running.");
    Ok(())
}

pub async fn list() -> Result<()> {
    let creds = account::credentials::require_credentials().await?;
    let keys = OpenResearch::new(&creds).ssh_keys().await?.ssh_keys;
    if keys.is_empty() {
        println!("No SSH keys registered. Add this computer's key:");
        println!("  orx ssh-key add {DEFAULT_KEY}");
        return Ok(());
    }
    let local = ssh_identity::local_keys().await;
    let rows: Vec<Vec<String>> = keys
        .iter()
        .map(|key| {
            let here = ssh_identity::is_local(&local, &key.public_key);
            vec![
                key.name.clone(),
                if here {
                    "this computer"
                } else {
                    "another computer"
                }
                .to_string(),
            ]
        })
        .collect();
    print_table(&["NAME", "DEVICE"], &rows);
    Ok(())
}
