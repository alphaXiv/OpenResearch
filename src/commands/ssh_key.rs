use crate::client::{create_ssh_key, list_ssh_keys};
use crate::config::Credentials;
use crate::error::{anyhow, Result};
use crate::local::ssh_identity::{
    self, device_name, ensure_default_registered, expand, fingerprint, DEFAULT_KEY,
};
use crate::output::print_table;

pub async fn add(path: Option<String>) -> Result<()> {
    let creds = crate::error::require_credentials().await;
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
    if let Ok(existing) = list_ssh_keys(creds).await {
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
    let key = create_ssh_key(creds, &name, line).await.map_err(|err| {
        if err.is::<crate::client::Unauthorized>() {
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
    let creds = crate::error::require_credentials().await;
    let keys = list_ssh_keys(&creds).await?.ssh_keys;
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
