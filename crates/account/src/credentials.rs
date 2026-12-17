use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::fs;

use system::error::{anyhow, Result};
use system::paths::config_dir;

pub fn default_api_url() -> String {
    std::env::var("OPENRESEARCH_API_URL")
        .unwrap_or_else(|_| "https://api.openresearch.sh".to_string())
}

pub(crate) fn alphaxiv_api_url() -> String {
    std::env::var("ALPHAXIV_API_URL").unwrap_or_else(|_| "https://api.alphaxiv.org".to_string())
}

pub fn alphaxiv_web_url() -> String {
    std::env::var("ALPHAXIV_WEB_URL").unwrap_or_else(|_| "https://www.alphaxiv.org".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(rename = "apiUrl")]
    pub api_url: String,
    pub token: String,
}

fn credentials_path() -> PathBuf {
    config_dir().join("credentials.json")
}

pub fn credentials_present() -> std::io::Result<bool> {
    credentials_path().try_exists()
}

pub async fn load_credentials() -> Result<Option<Credentials>> {
    let path = credentials_path();
    let raw = match fs::read_to_string(&path).await {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(api::bad_request(format!(
                "Could not read your OpenResearch credentials at {}: {e}. Run `{} login` to sign in again.",
                path.display(),
                system::shell_env::orx()
            ))
            .into())
        }
    };
    let creds = serde_json::from_str::<Credentials>(&raw).map_err(|e| {
        api::bad_request(format!(
            "Could not parse your OpenResearch credentials at {}: {e}. Run `{} login` to sign in again.",
            path.display(),
            system::shell_env::orx()
        ))
    })?;
    Ok(Some(creds).filter(|creds| !creds.api_url.is_empty() && !creds.token.is_empty()))
}

pub async fn openresearch_api_url() -> Result<String> {
    Ok(match load_credentials().await? {
        Some(creds) => creds.api_url,
        None => default_api_url(),
    })
}

pub(crate) async fn save_credentials(creds: &Credentials) -> Result<()> {
    let path = credentials_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).await?;
    }
    let body = format!("{}\n", serde_json::to_string_pretty(creds)?);
    fs::write(&path, body).await?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        fs::set_permissions(&path, perms).await?;
    }

    Ok(())
}

pub async fn clear_credentials() -> Result<()> {
    match fs::remove_file(credentials_path()).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub async fn require_credentials() -> Result<Credentials> {
    match load_credentials().await {
        Ok(Some(creds)) => Ok(creds),
        Err(e) => Err(e),
        Ok(None) => Err(anyhow!(
            "Not logged in. Run `{} login` first.",
            system::shell_env::orx()
        )),
    }
}
