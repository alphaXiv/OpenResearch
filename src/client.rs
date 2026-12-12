use std::collections::HashMap;
use std::sync::OnceLock;

use reqwest::{Client, Method};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Credentials;
use crate::error::{anyhow, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Org {
    pub id: String,
    pub name: String,
    pub created_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    pub sizable: bool,
    pub per_gb_hour: Option<f64>,
    pub included_gb: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuOffer {
    pub provider: String,
    pub offer_id: String,
    pub gpu: String,
    pub gpu_count: i64,
    pub vcpus: f64,
    pub ram_gb: f64,
    pub price_per_hour: f64,
    pub disk: Disk,
    pub region: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListCatalog {
    pub offers: Vec<GpuOffer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuOffer {
    pub provider: String,
    pub offer_id: String,
    pub cpu_flavor: String,
    pub vcpus: f64,
    pub ram_gb: f64,
    pub price_per_hour: f64,
    pub disk: Disk,
    pub region: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListCpuCatalog {
    pub offers: Vec<CpuOffer>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentUser {
    pub id: String,
    pub email: String,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub alphaxiv_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CurrentUserResponse {
    pub user: CurrentUser,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListOrgs {
    pub orgs: Vec<Org>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SandboxTarget {
    New {
        gpu: String,
        #[serde(rename = "gpuCount")]
        gpu_count: i64,
        #[serde(rename = "diskGb")]
        disk_gb: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
    },
    #[serde(rename = "new-cpu")]
    NewCpu {
        #[serde(rename = "cpuFlavor")]
        cpu_flavor: String,
        #[serde(rename = "vcpuCount")]
        vcpu_count: i64,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSandboxBody {
    pub organization_id: String,
    pub target: SandboxTarget,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rental_lease: Option<CreateRentalLease>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRentalLease {
    pub version: u8,
    pub max_active_seconds: u64,
}
#[derive(Clone, Deserialize)]
pub struct RentalLeaseCapability {
    pub version: u8,
    pub token: String,
}
impl std::fmt::Debug for RentalLeaseCapability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RentalLeaseCapability")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sandbox {
    pub id: String,
    pub organization_id: String,
    pub project_id: Option<String>,
    pub ssh_hostname: Option<String>,
    pub ssh_port: Option<i64>,
    pub ssh_username: Option<String>,
    pub status: String,
    pub machine_type: String,
    pub created_by: Option<String>,
    pub updated_at: String,
    pub provision_warnings: Option<String>,
    #[serde(default)]
    pub failure_code: Option<String>,
    #[serde(default)]
    pub failure_message: Option<String>,
    #[serde(default)]
    pub failed_at: Option<String>,
    pub provider_name: Option<String>,
    pub provider_instance_id: Option<String>,
    pub price_per_hour: Option<f64>,
    pub gpu: Option<String>,
    pub gpu_count: Option<i64>,
    pub vcpu_count: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SandboxEnvelope {
    pub sandbox: Sandbox,
    #[serde(default, rename = "rentalLease")]
    pub rental_lease: Option<RentalLeaseCapability>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListSandboxes {
    pub sandboxes: Vec<Sandbox>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKey {
    pub id: String,
    pub name: String,
    pub public_key: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSshKeys {
    pub ssh_keys: Vec<SshKey>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyEnvelope {
    pub ssh_key: SshKey,
}

pub(crate) fn transport_error(base: &str, err: reqwest::Error) -> crate::error::Error {
    let mut detail = err.to_string();
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(&err);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !detail.contains(&text) {
            detail.push_str(": ");
            detail.push_str(&text);
        }
        source = std::error::Error::source(cause);
    }
    anyhow!("Could not reach alphaXiv at {base}: {detail}")
}

pub(crate) fn http() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| crate::net::remote_client().build().expect("http client"))
}

#[derive(Debug)]
pub struct Unauthorized;

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unauthorized — your token is invalid or revoked. Run `orx login` again.")
    }
}

impl std::error::Error for Unauthorized {}

#[derive(Debug)]
pub struct ApiTransportError(pub String);

impl std::fmt::Display for ApiTransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ApiTransportError {}

#[derive(Debug)]
pub struct ApiResponseError(pub u16, pub String);

impl std::fmt::Display for ApiResponseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for ApiResponseError {}

#[derive(Debug)]
pub struct AlphaXivUnavailable;

impl std::fmt::Display for AlphaXivUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenResearch couldn't reach alphaXiv. Try again in a moment.")
    }
}

impl std::error::Error for AlphaXivUnavailable {}

async fn send_request(
    creds: &Credentials,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<reqwest::Response> {
    let url = format!("{}{}", creds.api_url, path);
    let mut req = http().request(method, &url).bearer_auth(&creds.token);
    if let Some(ref b) = body {
        req = req.header("content-type", "application/json").json(b);
    }

    let res = match req.send().await {
        Ok(res) => res,
        Err(err) => {
            return Err(ApiTransportError(format!(
                "Could not reach the API at {}: {}",
                creds.api_url, err
            ))
            .into());
        }
    };

    let status = res.status();
    if status.as_u16() == 401 {
        return Err(Unauthorized.into());
    }
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        let detail = res.text().await.unwrap_or_default();
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        return Err(ApiResponseError(
            status.as_u16(),
            format!(
                "Request to {} failed ({} {}){}",
                path,
                status.as_u16(),
                reason,
                suffix
            ),
        )
        .into());
    }

    Ok(res)
}

async fn request<T: DeserializeOwned>(
    creds: &Credentials,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<T> {
    let res = send_request(creds, method, path, body).await?;
    let parsed = res.json::<T>().await?;
    Ok(parsed)
}

async fn request_no_content(
    creds: &Credentials,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<()> {
    send_request(creds, method, path, body).await?;
    Ok(())
}

pub async fn submit_feedback(creds: Option<&Credentials>, body: &impl Serialize) -> Result<()> {
    let base = creds.map_or_else(crate::config::default_api_url, |c| c.api_url.clone());
    let mut req = http()
        .post(format!("{base}/feedback"))
        .timeout(std::time::Duration::from_secs(10))
        .json(body);
    if let Some(creds) = creds {
        req = req.bearer_auth(&creds.token);
    }
    let res = req.send().await?;
    let status = res.status();
    if !status.is_success() {
        let detail: String = res
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(1000)
            .collect();
        return Err(anyhow!("Feedback rejected ({status}): {detail}"));
    }
    Ok(())
}

async fn api_get<T: DeserializeOwned>(creds: &Credentials, path: &str) -> Result<T> {
    request(creds, Method::GET, path, None).await
}

async fn api_post<T: DeserializeOwned>(creds: &Credentials, path: &str, body: Value) -> Result<T> {
    request(creds, Method::POST, path, Some(body)).await
}

const ACCOUNT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub async fn current_user(creds: &Credentials) -> Result<CurrentUserResponse> {
    tokio::time::timeout(ACCOUNT_TIMEOUT, api_get(creds, "/users/me"))
        .await
        .map_err(|_| {
            ApiTransportError(format!(
                "Could not reach the API at {}: timed out",
                creds.api_url
            ))
        })?
}

async fn post_alphaxiv_id_token(
    api_url: &str,
    path: &str,
    token: Option<&str>,
    id_token: &str,
) -> Result<reqwest::Response> {
    let mut request = http()
        .post(format!("{api_url}{path}"))
        .json(&serde_json::json!({ "idToken": id_token }))
        .timeout(ACCOUNT_TIMEOUT);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|err| ApiTransportError(format!("Could not reach the API at {api_url}: {err}")))?;
    match response.status().as_u16() {
        401 => {
            let body = response.json::<Value>().await.unwrap_or_default();
            if body["error"] == "invalid_token" {
                Err(anyhow!(
                    "OpenResearch couldn't verify the alphaXiv sign-in. Try again."
                ))
            } else {
                Err(Unauthorized.into())
            }
        }
        404 => Err(anyhow!(
            "The OpenResearch server at {api_url} is too old for alphaXiv sign-in."
        )),
        503 => Err(AlphaXivUnavailable.into()),
        _ => Ok(response),
    }
}

pub async fn alphaxiv_desktop_token(api_url: &str, id_token: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Issued {
        token: String,
    }

    let response =
        post_alphaxiv_id_token(api_url, "/auth/alphaxiv/desktop", None, id_token).await?;
    match response.status().as_u16() {
        200 => Ok(response.json::<Issued>().await?.token),
        409 => Err(anyhow!(
            "An OpenResearch account already uses this email. Sign in at openresearch.sh and connect alphaXiv there, then try again."
        )),
        status => Err(anyhow!(
            "Request to /auth/alphaxiv/desktop failed ({status})."
        )),
    }
}

pub async fn link_alphaxiv(creds: &Credentials, id_token: &str) -> Result<()> {
    let response = post_alphaxiv_id_token(
        &creds.api_url,
        "/auth/alphaxiv/link",
        Some(&creds.token),
        id_token,
    )
    .await?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        409 => Err(anyhow!(
            "This alphaXiv account or your OpenResearch account is already linked to another account."
        )),
        status => Err(anyhow!("Request to /auth/alphaxiv/link failed ({status}).")),
    }
}

pub async fn list_orgs(creds: &Credentials) -> Result<ListOrgs> {
    api_get(creds, "/orgs").await
}

pub async fn list_catalog(creds: &Credentials) -> Result<ListCatalog> {
    api_get(creds, "/compute/catalog").await
}

pub async fn list_cpu_catalog(creds: &Credentials) -> Result<ListCpuCatalog> {
    api_get(creds, "/compute/catalog/cpu").await
}

pub async fn create_sandbox(
    creds: &Credentials,
    body: &CreateSandboxBody,
) -> Result<SandboxEnvelope> {
    let body = serde_json::to_value(body)?;
    api_post(creds, "/sandboxes", body).await
}

pub async fn get_sandbox(creds: &Credentials, sandbox_id: &str) -> Result<SandboxEnvelope> {
    api_get(creds, &format!("/sandboxes/{sandbox_id}")).await
}

pub async fn delete_sandbox(creds: &Credentials, sandbox_id: &str) -> Result<()> {
    request_no_content(
        creds,
        Method::DELETE,
        &format!("/sandboxes/{sandbox_id}"),
        None,
    )
    .await
}

pub async fn list_sandboxes(creds: &Credentials, org_id: &str) -> Result<ListSandboxes> {
    api_get(creds, &format!("/sandboxes?organizationId={org_id}")).await
}

pub async fn list_ssh_keys(creds: &Credentials) -> Result<ListSshKeys> {
    api_get(creds, "/ssh-keys").await
}

pub async fn create_ssh_key(
    creds: &Credentials,
    name: &str,
    public_key: &str,
) -> Result<SshKeyEnvelope> {
    api_post(
        creds,
        "/ssh-keys",
        serde_json::json!({ "name": name, "publicKey": public_key }),
    )
    .await
}

const MAX_PUBLISHED_PROJECT_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedProject {
    pub id: String,
    pub slug: String,
    pub url: String,
    pub source_project_id: String,
    pub name: String,
    pub byte_size: u64,
    pub published_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicProject {
    pub slug: String,
    pub url: String,
    pub name: String,
    pub byte_size: u64,
    pub publisher: Option<String>,
}

async fn shared_projects_request(
    creds: &Credentials,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<reqwest::Response> {
    let mut request = http()
        .request(method, format!("{}{path}", creds.api_url))
        .bearer_auth(&creds.token);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send()
        .await
        .map_err(|err| anyhow!("Could not reach the API at {}: {err}", creds.api_url))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let message = response
        .json::<Value>()
        .await
        .ok()
        .and_then(|body| body["error"]["message"].as_str().map(str::to_owned));
    Err(match (status.as_u16(), message) {
        (401, _) => Unauthorized.into(),
        (404, None) => anyhow!("{} can't publish projects yet.", creds.api_url),
        (_, Some(message)) => anyhow!("{message}"),
        _ => anyhow!("Request to {path} failed ({status})."),
    })
}

fn transfer_stall() -> std::time::Duration {
    crate::config::paced(std::time::Duration::from_secs(60))
}

pub async fn publish_project(
    creds: &Credentials,
    source_project_id: &str,
    manifest: &crate::local::share::Manifest,
    file: &std::path::Path,
    mut on_progress: impl FnMut(u64, u64) + Send + 'static,
) -> Result<PublishedProject> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reserved {
        shared_project_id: String,
        upload_id: String,
        upload: Upload,
    }
    #[derive(Deserialize)]
    struct Upload {
        url: String,
        headers: HashMap<String, String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Published {
        shared_project: PublishedProject,
    }

    let digest_path = file.to_path_buf();
    let (sha256, byte_size) =
        tokio::task::spawn_blocking(move || crate::compute::digest_file(&digest_path))
            .await
            .map_err(|error| anyhow!("hashing the project failed: {error}"))??;
    if byte_size > MAX_PUBLISHED_PROJECT_BYTES {
        return Err(anyhow!(
            "This project is {} as a .orx file; published projects can be at most {}. Leave out logs or artifacts and try again.",
            crate::store::human_bytes(byte_size),
            crate::store::human_bytes(MAX_PUBLISHED_PROJECT_BYTES)
        ));
    }
    let stall = transfer_stall();
    let stalled =
        |_| anyhow!("openresearch.sh stopped answering. Check your connection and try again.");
    let reserved = shared_projects_request(
        creds,
        Method::POST,
        "/shared-projects",
        Some(serde_json::json!({
            "sourceProjectId": source_project_id,
            "name": manifest.project.name.trim().chars().take(200).collect::<String>(),
            "summary": {
                "experiments": manifest.experiments.len(),
                "runs": manifest.runs.len(),
                "chats": manifest.chats.len(),
            },
            "byteSize": byte_size,
            "sha256": sha256,
        })),
    );
    let reserved: Reserved =
        tokio::time::timeout(stall, async { anyhow::Ok(reserved.await?.json().await?) })
            .await
            .map_err(stalled)??;
    let body = tokio::fs::File::open(file).await?;
    on_progress(0, byte_size);
    let sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counter = sent.clone();
    let body = futures::StreamExt::inspect(tokio_util::io::ReaderStream::new(body), move |chunk| {
        if let Ok(chunk) = chunk {
            let len = chunk.len() as u64;
            let sent = counter.fetch_add(len, std::sync::atomic::Ordering::Relaxed) + len;
            on_progress(sent, byte_size);
        }
    });
    // The presigned URL signs the length, and R2 refuses chunked uploads.
    let mut put = http()
        .put(&reserved.upload.url)
        .header(reqwest::header::CONTENT_LENGTH, byte_size)
        .body(reqwest::Body::wrap_stream(body));
    for (header, value) in &reserved.upload.headers {
        put = put.header(header, value);
    }
    let upload = put.send();
    tokio::pin!(upload);
    let mut seen = 0;
    let response = loop {
        tokio::select! {
            response = &mut upload => {
                break response.map_err(|err| anyhow!("Uploading the project failed: {err}"))?;
            }
            () = tokio::time::sleep(stall) => {
                let now = sent.load(std::sync::atomic::Ordering::Relaxed);
                if now == seen {
                    return Err(anyhow!(
                        "Uploading the project stalled. Check your connection and try again."
                    ));
                }
                seen = now;
            }
        }
    };
    if !response.status().is_success() {
        return Err(anyhow!(
            "Uploading the project failed ({}).",
            response.status()
        ));
    }
    let publish_path = format!("/shared-projects/{}/publish", reserved.shared_project_id);
    let published = shared_projects_request(
        creds,
        Method::POST,
        &publish_path,
        Some(serde_json::json!({ "uploadId": reserved.upload_id })),
    );
    let published: Published =
        tokio::time::timeout(stall, async { anyhow::Ok(published.await?.json().await?) })
            .await
            .map_err(stalled)??;
    Ok(published.shared_project)
}

pub async fn find_published_project(
    creds: &Credentials,
    project_id: &str,
) -> Result<Option<PublishedProject>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct List {
        shared_projects: Vec<PublishedProject>,
    }
    let list: List = shared_projects_request(creds, Method::GET, "/shared-projects", None)
        .await?
        .json()
        .await?;
    Ok(list
        .shared_projects
        .into_iter()
        .find(|link| link.source_project_id == project_id))
}

pub async fn delete_published_project(creds: &Credentials, id: &str) -> Result<()> {
    shared_projects_request(
        creds,
        Method::DELETE,
        &format!("/shared-projects/{id}"),
        None,
    )
    .await?;
    Ok(())
}

pub fn published_project_slug(link: &str) -> Option<&str> {
    let link = link.trim();
    let link = link[..link.find(['?', '#']).unwrap_or(link.len())].trim_end_matches('/');
    let slug = link.rsplit_once("/p/").map_or(link, |(_, slug)| slug);
    (slug.len() == 12 && slug.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(slug)
}

pub async fn public_feed(api_url: &str, path: &str) -> Result<Option<String>> {
    let url = format!("{api_url}{path}");
    let response = http()
        .get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|err| anyhow!("Could not reach the API at {api_url}: {err}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(anyhow!("Fetching {url} failed ({status})"));
    }
    let body = response
        .text()
        .await
        .map_err(|err| anyhow!("Could not read {url}: {err}"))?;
    Ok(Some(body))
}

async fn public_project_response(api_url: &str, path: &str) -> Result<reqwest::Response> {
    let response = http()
        .get(format!("{api_url}{path}"))
        .send()
        .await
        .map_err(|err| anyhow!("Could not reach the API at {api_url}: {err}"))?;
    match response.status().as_u16() {
        200 => Ok(response),
        404 => Err(anyhow!(
            "This project link doesn't work; its publisher may have unpublished it."
        )),
        status => Err(anyhow!("Opening the project link failed ({status}).")),
    }
}

pub async fn get_public_project(api_url: &str, slug: &str) -> Result<PublicProject> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Found {
        shared_project: PublicProject,
    }
    let found: Found =
        public_project_response(api_url, &format!("/shared-projects/by-slug/{slug}"))
            .await?
            .json()
            .await?;
    Ok(found.shared_project)
}

pub async fn download_public_project(
    api_url: &str,
    slug: &str,
    out: &std::path::Path,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;
    let stall = transfer_stall();
    let stalled =
        |_| anyhow!("Downloading the project stalled. Check your connection and try again.");
    let response = tokio::time::timeout(
        stall,
        public_project_response(api_url, &format!("/shared-projects/by-slug/{slug}/file")),
    )
    .await
    .map_err(stalled)??;
    let mut file = tokio::fs::File::create(out).await?;
    let mut received = 0u64;
    let total = response.content_length();
    on_progress(0, total);
    let mut stream = response.bytes_stream();
    while let Some(chunk) = tokio::time::timeout(stall, stream.next())
        .await
        .map_err(stalled)?
    {
        let chunk = chunk.map_err(|err| anyhow!("Downloading the project failed: {err}"))?;
        received += chunk.len() as u64;
        if received > MAX_PUBLISHED_PROJECT_BYTES {
            return Err(anyhow!(
                "The project file is larger than {}.",
                crate::store::human_bytes(MAX_PUBLISHED_PROJECT_BYTES)
            ));
        }
        file.write_all(&chunk).await?;
        on_progress(received, total);
    }
    file.flush().await?;
    Ok(())
}

const ALPHAXIV_UA: &str = concat!("openresearch-cli/", env!("CARGO_PKG_VERSION"));

const MAX_RETRY_WAIT_SECS: u64 = 5;

fn retry_delay(retry_after: Option<u64>, attempt: u64) -> std::time::Duration {
    let secs = retry_after.unwrap_or(attempt);
    let jitter_ms = u64::try_from(uuid::Uuid::new_v4().as_u128() % 500).unwrap_or(0);
    std::time::Duration::from_millis(secs * 1000 + jitter_ms)
}

fn retry_after_secs(value: &str) -> Option<u64> {
    let value = value.trim();
    value.parse().ok().or_else(|| {
        let at = httpdate::parse_http_date(value).ok()?;
        Some(
            at.duration_since(std::time::SystemTime::now())
                .map_or(0, |d| d.as_secs()),
        )
    })
}

async fn public_get(
    request: impl Fn() -> reqwest::RequestBuilder,
    service: &str,
    unreachable: impl Fn(reqwest::Error) -> crate::error::Error,
) -> Result<reqwest::Response> {
    const ATTEMPTS: u64 = 3;
    let mut attempt = 1;
    loop {
        let res = request()
            .header("user-agent", ALPHAXIV_UA)
            .send()
            .await
            .map_err(&unreachable)?;
        if res.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Ok(res);
        }
        let retry_after = res
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(retry_after_secs);
        drop(res);
        if attempt == ATTEMPTS || retry_after.is_some_and(|secs| secs > MAX_RETRY_WAIT_SECS) {
            let wait = match retry_after {
                Some(secs) if secs > 0 => format!("retry in {secs}s"),
                _ => "wait a minute before retrying".to_string(),
            };
            return Err(anyhow!(
                "{service} is rate-limiting requests (429 Too Many Requests); {wait}"
            ));
        }
        tokio::time::sleep(retry_delay(retry_after, attempt)).await;
        attempt += 1;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperHit {
    pub paper_id: String,
    pub title: String,
    #[serde(rename = "abstract", default)]
    pub abstract_: String,
    #[serde(default)]
    pub publication_date: Option<String>,
    #[serde(default)]
    pub votes: i64,
    #[serde(default)]
    pub snippets: Vec<PaperSnippet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperSnippet {
    #[serde(default)]
    pub page_number: i64,
    pub snippet: String,
}

#[derive(Clone, Copy)]
pub struct PaperDiscoveryOptions<'a> {
    pub published_after: Option<&'a str>,
    pub published_before: Option<&'a str>,
    pub prioritize: &'a str,
}

#[derive(Clone, Copy)]
pub struct OpenAlexDiscoveryOptions<'a> {
    pub limit: u32,
    pub published_after: Option<&'a str>,
    pub published_before: Option<&'a str>,
    pub prioritize: &'a str,
    pub source_filter: Option<&'a str>,
}

fn paper_discovery_url(
    base: &str,
    strategy: &str,
    query: &str,
    options: PaperDiscoveryOptions<'_>,
) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(&format!("{base}/search/v2/paper/discover/{strategy}"))?;
    {
        let mut params = url.query_pairs_mut();
        params.append_pair("q", query);
        params.append_pair("prioritize", options.prioritize);
        if let Some(date) = options.published_after {
            params.append_pair("publishedAfter", date);
        }
        if let Some(date) = options.published_before {
            params.append_pair("publishedBefore", date);
        }
    }
    Ok(url)
}

async fn discover_papers(
    strategy: &str,
    query: &str,
    options: PaperDiscoveryOptions<'_>,
) -> Result<Vec<PaperHit>> {
    let base = crate::config::alphaxiv_api_url();
    let url = paper_discovery_url(&base, strategy, query, options)?;
    let res = public_get(
        || http().get(url.clone()),
        "alphaXiv",
        |e| transport_error(&base, e),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "alphaXiv {} retrieval failed ({} {})",
            strategy,
            status.as_u16(),
            reason
        ));
    }
    Ok(res.json::<Vec<PaperHit>>().await?)
}

pub async fn discover_papers_by_keyword(
    query: &str,
    options: PaperDiscoveryOptions<'_>,
) -> Result<Vec<PaperHit>> {
    discover_papers("keyword", query, options).await
}

pub async fn discover_papers_by_embedding(
    query: &str,
    options: PaperDiscoveryOptions<'_>,
) -> Result<Vec<PaperHit>> {
    discover_papers("embedding", query, options).await
}

pub(crate) fn versionless_id(paper_id: &str) -> &str {
    paper_id
        .rfind('v')
        .filter(|&i| i > 0 && paper_id.as_bytes()[i - 1] != b'-' && !paper_id[i + 1..].is_empty())
        .filter(|&i| paper_id[i + 1..].chars().all(|c| c.is_ascii_digit()))
        .map_or(paper_id, |i| &paper_id[..i])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FastPaperHit {
    pub paper_id: String,
    pub title: String,
    #[serde(default)]
    pub snippet: Option<String>,
}

pub async fn search_papers_fast(query: &str) -> Result<Vec<FastPaperHit>> {
    let base = crate::config::alphaxiv_api_url();
    let url = format!(
        "{}/search/v2/paper/fast?q={}&includePrivate=false",
        base,
        urlencoding::encode(query)
    );
    let res = public_get(
        || http().get(&url),
        "alphaXiv",
        |e| transport_error(&base, e),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "alphaXiv search failed ({} {})",
            status.as_u16(),
            reason
        ));
    }
    Ok(res.json::<Vec<FastPaperHit>>().await?)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPaper {
    pub paper_id: String,
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<i64>,
    pub repo_url: Option<String>,
    pub repo_stars: Option<i64>,
}

fn bibtex_authors(bibtex: &str) -> Vec<String> {
    let Some(start) = bibtex
        .find("author={")
        .map(|index| index + "author={".len())
    else {
        return Vec::new();
    };
    let Some(len) = bibtex[start..].find('}') else {
        return Vec::new();
    };
    bibtex[start..start + len]
        .split(" and ")
        .map(|name| match name.split_once(',') {
            Some((family, given)) => format!("{} {}", given.trim(), family.trim()),
            None => name.split_whitespace().collect::<Vec<_>>().join(" "),
        })
        .filter(|name| !name.is_empty())
        .collect()
}

pub async fn resolve_paper(paper_id: &str) -> Result<ResolvedPaper> {
    let id = versionless_id(paper_id);
    let base = crate::config::alphaxiv_api_url();
    let url = format!("{}/papers/v3/{}", base, urlencoding::encode(id));
    let res = public_get(
        || http().get(&url),
        "alphaXiv",
        |e| transport_error(&base, e),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        return Err(anyhow!(
            "Paper {} not found on alphaXiv/arXiv ({})",
            id,
            status.as_u16()
        ));
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Paper {
        group_id: Option<String>,
        universal_id: Option<String>,
        title: Option<String>,
        citation_bibtex: Option<String>,
        first_publication_date: Option<i64>,
    }
    let paper = res.json::<Paper>().await?;
    let mut resolved = ResolvedPaper {
        paper_id: paper.universal_id.unwrap_or_else(|| id.to_string()),
        title: paper.title,
        authors: paper
            .citation_bibtex
            .as_deref()
            .map(bibtex_authors)
            .unwrap_or_default(),
        published_at: paper.first_publication_date,
        repo_url: None,
        repo_stars: None,
    };
    let Some(group_id) = paper.group_id.filter(|g| !g.is_empty()) else {
        return Ok(resolved);
    };

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Implementations {
        #[serde(default)]
        paper_resources: Vec<Resource>,
        #[serde(default)]
        alpha_xiv_implementations: Vec<Resource>,
    }
    #[derive(Deserialize)]
    struct Resource {
        #[serde(rename = "type")]
        kind: Option<String>,
        url: Option<String>,
        #[serde(default)]
        stars: Option<i64>,
        #[serde(default)]
        source: Option<String>,
    }
    let url = format!(
        "{}/papers/v3/{}/implementations",
        base,
        urlencoding::encode(&group_id)
    );
    let res = public_get(
        || http().get(&url),
        "alphaXiv",
        |e| transport_error(&base, e),
    )
    .await?;
    if !res.status().is_success() {
        return Ok(resolved);
    }
    let Ok(impls) = res.json::<Implementations>().await else {
        return Ok(resolved);
    };

    let is_github = |r: &&Resource| {
        r.kind.as_deref() == Some("github") && r.url.as_deref().is_some_and(|u| !u.is_empty())
    };
    let best = impls
        .paper_resources
        .iter()
        .filter(is_github)
        .max_by_key(|r| (r.source.as_deref() == Some("author"), r.stars.unwrap_or(0)))
        .or_else(|| impls.alpha_xiv_implementations.iter().find(is_github));
    if let Some(repo) = best {
        resolved.repo_url = repo.url.clone();
        resolved.repo_stars = repo.stars;
    }
    Ok(resolved)
}

const MAX_PAPER_PDF_BYTES: u64 = 64 * 1024 * 1024;

fn paper_pdf_url(paper_id: &str) -> String {
    let id = versionless_id(paper_id);
    let path = id
        .split('/')
        .map(|segment| urlencoding::encode(segment).into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if is_arxiv_id(id) {
        format!("https://export.arxiv.org/pdf/{path}")
    } else {
        format!("https://www.alphaxiv.org/abs/{path}.pdf")
    }
}

pub(crate) fn is_arxiv_id(id: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    id.contains('/')
        || id.split_once('.').is_some_and(|(month, number)| {
            month.len() == 4 && digits(month) && (4..=5).contains(&number.len()) && digits(number)
        })
}

fn paper_pdf_http() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        crate::net::remote_client()
            .connect_timeout(std::time::Duration::from_secs(20))
            .read_timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("http client")
    })
}

pub async fn fetch_paper_pdf(paper_id: &str) -> Result<Vec<u8>> {
    // The id reaches here straight from the request body; `..` would walk to
    // another paper's PDF on the same host.
    if paper_id
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(anyhow!("{paper_id} is not a paper id"));
    }
    let url = paper_pdf_url(paper_id);
    let host = if is_arxiv_id(versionless_id(paper_id)) {
        "arXiv"
    } else {
        "alphaXiv"
    };
    let res = public_get(
        || paper_pdf_http().get(&url),
        host,
        |e| anyhow!("Could not reach {host} at {url}: {e}"),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "{} PDF download failed ({} {})",
            host,
            status.as_u16(),
            reason
        ));
    }
    let is_pdf = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/pdf"));
    if !is_pdf {
        return Err(anyhow!("{url} did not return a PDF"));
    }
    if res
        .content_length()
        .is_some_and(|len| len > MAX_PAPER_PDF_BYTES)
    {
        return Err(anyhow!("{url} is too large to download"));
    }
    capped_body(res, MAX_PAPER_PDF_BYTES, &url).await
}

async fn capped_body(res: reqwest::Response, max: u64, url: &str) -> Result<Vec<u8>> {
    use futures::StreamExt;
    let mut body = Vec::new();
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| anyhow!("PDF download from {url} was interrupted: {e}"))?;
        body.extend_from_slice(&chunk);
        if body.len() as u64 > max {
            return Err(anyhow!("{url} is too large to download"));
        }
    }
    Ok(body)
}

pub async fn fetch_paper_github(paper_id: &str) -> Result<Option<String>> {
    let versionless = versionless_id(paper_id);
    let base = crate::config::alphaxiv_api_url();
    let url = format!(
        "{}/papers/v3/feed?universalId={}&pageNum=0&pageSize=1&sort=Hot&interval=All%20time",
        base,
        urlencoding::encode(versionless)
    );
    let res = public_get(
        || http().get(&url),
        "alphaXiv",
        |e| transport_error(&base, e),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "alphaXiv paper lookup failed ({} {})",
            status.as_u16(),
            reason
        ));
    }

    #[derive(Deserialize)]
    struct FeedResponse {
        papers: Vec<FeedPaper>,
    }
    #[derive(Deserialize)]
    struct FeedPaper {
        github_url: Option<String>,
    }

    let body = res.json::<FeedResponse>().await?;
    Ok(body.papers.into_iter().next().and_then(|p| p.github_url))
}

pub async fn fetch_paper_markdown(kind: &str, paper_id: &str) -> Result<Option<String>> {
    let base = crate::config::alphaxiv_web_url();
    let url = format!("{base}/{kind}/{paper_id}.md");
    let res = public_get(
        || http().get(&url),
        "alphaXiv",
        |e| transport_error(&base, e),
    )
    .await?;
    let status = res.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "alphaXiv request for {} failed ({} {})",
            url,
            status.as_u16(),
            reason
        ));
    }
    Ok(Some(res.text().await?))
}

pub const BIORXIV_SOURCE_ID: &str = "S4306402567";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LitHit {
    pub source: String,
    pub id: String,
    pub title: String,
    #[serde(rename = "abstract", default)]
    pub abstract_: String,
    #[serde(default)]
    pub publication_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub votes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citations: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<PaperSnippet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formalization: Option<crate::gigalean::Paper>,
}

impl From<PaperHit> for LitHit {
    fn from(h: PaperHit) -> Self {
        LitHit {
            source: "alphaxiv".to_string(),
            id: h.paper_id,
            title: h.title,
            abstract_: h.abstract_,
            publication_date: h.publication_date,
            votes: Some(h.votes),
            citations: None,
            snippets: h.snippets,
            formalization: None,
        }
    }
}

fn strip_openalex_prefix(id: &str) -> &str {
    let id = id.split(['?', '#']).next().unwrap_or(id);
    id.trim_end_matches('/').rsplit('/').next().unwrap_or(id)
}

fn strip_doi_prefix(doi: &str) -> &str {
    doi.strip_prefix("https://doi.org/")
        .or_else(|| doi.strip_prefix("http://doi.org/"))
        .or_else(|| doi.strip_prefix("doi:"))
        .unwrap_or(doi)
}

fn reconstruct_abstract(index: &Option<HashMap<String, Vec<i64>>>) -> String {
    let Some(index) = index else {
        return String::new();
    };
    let mut positioned: Vec<(i64, &str)> = Vec::new();
    for (token, positions) in index {
        for &p in positions {
            positioned.push((p, token.as_str()));
        }
    }
    positioned.sort_by_key(|(p, _)| *p);
    positioned
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Deserialize)]
struct OaAuthor {
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct OaAuthorship {
    #[serde(default)]
    author: Option<OaAuthor>,
}

#[derive(Debug, Clone, Deserialize)]
struct OaLocation {
    #[serde(default)]
    pdf_url: Option<String>,
    #[serde(default)]
    landing_page_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OpenAlexWork {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    doi: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub publication_date: Option<String>,
    #[serde(default)]
    pub cited_by_count: Option<i64>,
    #[serde(default)]
    abstract_inverted_index: Option<HashMap<String, Vec<i64>>>,
    #[serde(default)]
    authorships: Vec<OaAuthorship>,
    #[serde(default)]
    best_oa_location: Option<OaLocation>,
}

impl OpenAlexWork {
    pub fn abstract_text(&self) -> String {
        reconstruct_abstract(&self.abstract_inverted_index)
    }

    pub fn author_names(&self) -> Vec<String> {
        self.authorships
            .iter()
            .filter_map(|a| a.author.as_ref()?.display_name.clone())
            .collect()
    }

    pub fn doi_bare(&self) -> Option<String> {
        self.doi.as_deref().map(|d| strip_doi_prefix(d).to_string())
    }

    pub fn work_id(&self) -> Option<String> {
        self.id
            .as_deref()
            .map(|i| strip_openalex_prefix(i).to_string())
    }

    pub fn oa_url(&self) -> Option<String> {
        self.best_oa_location
            .as_ref()
            .and_then(|l| l.pdf_url.clone().or_else(|| l.landing_page_url.clone()))
    }

    fn routing_id(&self, prefer_doi: bool) -> String {
        let doi = self.doi_bare();
        if prefer_doi {
            if let Some(d) = doi {
                return d;
            }
        }
        doi.or_else(|| self.work_id()).unwrap_or_default()
    }

    fn into_lit_hit(self, biorxiv: bool) -> LitHit {
        let id = self.routing_id(biorxiv);
        let abstract_ = self.abstract_text();
        LitHit {
            source: if biorxiv { "biorxiv" } else { "openalex" }.to_string(),
            id,
            title: self.title.unwrap_or_default(),
            abstract_,
            publication_date: self.publication_date,
            votes: None,
            citations: self.cited_by_count,
            snippets: Vec::new(),
            formalization: None,
        }
    }
}

const OPENALEX_SELECT: &str =
    "id,doi,title,publication_date,cited_by_count,abstract_inverted_index";

fn openalex_discovery_url(
    base: &str,
    query: &str,
    mailto: Option<&str>,
    options: OpenAlexDiscoveryOptions<'_>,
) -> Result<reqwest::Url> {
    let fetch_limit = if options.prioritize == "default" {
        options.limit
    } else {
        options.limit.saturating_mul(4).max(50)
    };
    let mut url = reqwest::Url::parse(&format!("{base}/works"))?;
    {
        let mut params = url.query_pairs_mut();
        params.append_pair("search", query);
        params.append_pair("per_page", &fetch_limit.clamp(1, 200).to_string());
        if let Some(mailto) = mailto {
            params.append_pair("mailto", mailto);
        }
        params.append_pair("select", OPENALEX_SELECT);

        let mut filters = Vec::new();
        if let Some(source) = options.source_filter {
            filters.push(format!("primary_location.source.id:{source}"));
        }
        if let Some(date) = options.published_after {
            filters.push(format!("from_publication_date:{date}"));
        }
        if let Some(date) = options.published_before {
            filters.push(format!("to_publication_date:{date}"));
        }
        if !filters.is_empty() {
            params.append_pair("filter", &filters.join(","));
        }
    }
    Ok(url)
}

fn openalex_request(url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
    let request = http().get(url);
    match crate::config::openalex_api_key() {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

fn rerank_openalex_works(works: &mut [OpenAlexWork], prioritize: &str) {
    match prioritize {
        "recency" => {
            works.sort_by(|a, b| compare_dates(&a.publication_date, &b.publication_date, true))
        }
        "historical" => {
            works.sort_by(|a, b| compare_dates(&a.publication_date, &b.publication_date, false))
        }
        "popular" => works.sort_by(|a, b| {
            b.cited_by_count
                .unwrap_or_default()
                .cmp(&a.cited_by_count.unwrap_or_default())
        }),
        _ => {}
    }
}

pub async fn discover_openalex(
    query: &str,
    options: OpenAlexDiscoveryOptions<'_>,
) -> Result<Vec<LitHit>> {
    let base = crate::config::openalex_api_url();
    let mailto = crate::config::openalex_mailto();
    let url = openalex_discovery_url(&base, query, mailto.as_deref(), options)?;
    let res = public_get(
        || openalex_request(url.clone()),
        "OpenAlex",
        |e| anyhow!("Could not reach OpenAlex at {base}: {e}"),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "OpenAlex search failed ({} {})",
            status.as_u16(),
            reason
        ));
    }

    #[derive(Deserialize)]
    struct WorksResponse {
        #[serde(default)]
        results: Vec<OpenAlexWork>,
    }
    let biorxiv = options.source_filter == Some(BIORXIV_SOURCE_ID);
    let mut body = res.json::<WorksResponse>().await?;
    rerank_openalex_works(&mut body.results, options.prioritize);
    Ok(body
        .results
        .into_iter()
        .take(options.limit as usize)
        .map(|w| w.into_lit_hit(biorxiv))
        .collect())
}

fn openalex_selector(input: &str) -> String {
    let bare = strip_doi_prefix(input.trim());
    if bare.starts_with("10.") {
        return format!("doi:{bare}");
    }
    strip_openalex_prefix(bare).to_string()
}

pub async fn fetch_openalex_work(id_or_doi: &str) -> Result<Option<OpenAlexWork>> {
    let base = crate::config::openalex_api_url();
    let mut url = format!("{}/works/{}", base, openalex_selector(id_or_doi));
    if let Some(mailto) = crate::config::openalex_mailto() {
        url.push_str(&format!("?mailto={}", urlencoding::encode(&mailto)));
    }
    let res = public_get(
        || openalex_request(&url),
        "OpenAlex",
        |e| anyhow!("Could not reach OpenAlex at {base}: {e}"),
    )
    .await?;
    let status = res.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "OpenAlex lookup failed ({} {})",
            status.as_u16(),
            reason
        ));
    }
    Ok(Some(res.json::<OpenAlexWork>().await?))
}

#[derive(Debug, Clone, Deserialize)]
pub struct BiorxivDetail {
    #[serde(default)]
    pub doi: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub authors: String,
    #[serde(rename = "abstract", default)]
    pub abstract_: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub published: String,
}

pub async fn fetch_biorxiv(doi: &str) -> Result<Option<BiorxivDetail>> {
    let base = crate::config::biorxiv_api_url();
    let url = format!("{}/details/biorxiv/{}/na/json", base, doi.trim());
    let res = public_get(
        || http().get(&url),
        "bioRxiv",
        |e| anyhow!("Could not reach bioRxiv at {base}: {e}"),
    )
    .await?;
    let status = res.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "bioRxiv lookup failed ({} {})",
            status.as_u16(),
            reason
        ));
    }

    #[derive(Deserialize)]
    struct DetailsResponse {
        #[serde(default)]
        collection: Vec<BiorxivDetail>,
    }
    let body = res.json::<DetailsResponse>().await?;
    Ok(body.collection.into_iter().last())
}

#[derive(Clone, Copy)]
pub struct PubmedDiscoveryOptions<'a> {
    pub limit: u32,
    pub published_after: Option<&'a str>,
    pub published_before: Option<&'a str>,
    pub prioritize: &'a str,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PubmedArticle {
    pub pmid: String,
    pub title: String,
    pub abstract_: String,
    pub authors: Vec<String>,
    pub journal: String,
    pub publication_date: Option<String>,
    pub doi: Option<String>,
    pub pmcid: Option<String>,
}

impl PubmedArticle {
    fn into_lit_hit(self) -> LitHit {
        LitHit {
            source: "pubmed".to_string(),
            id: self.pmid,
            title: self.title,
            abstract_: self.abstract_,
            publication_date: self.publication_date,
            votes: None,
            citations: None,
            snippets: Vec::new(),
            formalization: None,
        }
    }
}

fn pubmed_discovery_url(
    base: &str,
    query: &str,
    email: &str,
    options: PubmedDiscoveryOptions<'_>,
) -> Result<reqwest::Url> {
    let fetch_limit = if matches!(options.prioritize, "recency" | "historical") {
        options.limit.saturating_mul(4).max(50)
    } else {
        options.limit
    };
    let mut url = reqwest::Url::parse(&format!("{base}/esearch.fcgi"))?;
    {
        let mut params = url.query_pairs_mut();
        params.append_pair("db", "pubmed");
        params.append_pair("term", query);
        params.append_pair("retmode", "json");
        params.append_pair("retmax", &fetch_limit.clamp(1, 200).to_string());
        params.append_pair("sort", "relevance");
        params.append_pair("tool", "orx");
        params.append_pair("email", email);
        // E-utilities ignores a date range unless both bounds are set.
        if options.published_after.is_some() || options.published_before.is_some() {
            let bound = |date: Option<&str>, fallback: &str| {
                date.map_or_else(|| fallback.to_string(), |d| d.replace('-', "/"))
            };
            params.append_pair("datetype", "pdat");
            params.append_pair("mindate", &bound(options.published_after, "1000/01/01"));
            params.append_pair("maxdate", &bound(options.published_before, "3000/12/31"));
        }
    }
    Ok(url)
}

fn pubmed_fetch_url(base: &str, pmids: &[String], email: &str) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(&format!("{base}/efetch.fcgi"))?;
    url.query_pairs_mut()
        .append_pair("db", "pubmed")
        .append_pair("id", &pmids.join(","))
        .append_pair("retmode", "xml")
        .append_pair("tool", "orx")
        .append_pair("email", email);
    Ok(url)
}

async fn pubmed_get(base: &str, url: reqwest::Url, action: &str) -> Result<reqwest::Response> {
    let res = public_get(
        || http().get(url.clone()),
        "PubMed",
        |e| anyhow!("Could not reach PubMed at {base}: {e}"),
    )
    .await?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "PubMed {} failed ({} {})",
            action,
            status.as_u16(),
            reason
        ));
    }
    Ok(res)
}

async fn fetch_pubmed_articles(pmids: &[String]) -> Result<Vec<PubmedArticle>> {
    let base = crate::config::pubmed_api_url();
    let url = pubmed_fetch_url(&base, pmids, &crate::config::ncbi_email())?;
    let xml = pubmed_get(&base, url, "lookup").await?.text().await?;
    parse_pubmed_articles(&xml)
}

pub async fn discover_pubmed(
    query: &str,
    options: PubmedDiscoveryOptions<'_>,
) -> Result<(Vec<LitHit>, Vec<String>)> {
    let base = crate::config::pubmed_api_url();
    let url = pubmed_discovery_url(&base, query, &crate::config::ncbi_email(), options)?;

    #[derive(Deserialize, Default)]
    struct ErrorList {
        #[serde(default)]
        phrasesnotfound: Vec<String>,
        #[serde(default)]
        fieldsnotfound: Vec<String>,
    }
    #[derive(Deserialize, Default)]
    struct WarningList {
        #[serde(default)]
        quotedphrasesnotfound: Vec<String>,
        #[serde(default)]
        phrasesignored: Vec<String>,
    }
    #[derive(Deserialize)]
    struct SearchResult {
        #[serde(default)]
        idlist: Vec<String>,
        #[serde(rename = "ERROR")]
        error: Option<String>,
        #[serde(default)]
        errorlist: ErrorList,
        #[serde(default)]
        warninglist: WarningList,
    }
    #[derive(Deserialize)]
    struct SearchResponse {
        esearchresult: SearchResult,
    }
    let result = pubmed_get(&base, url, "search")
        .await?
        .json::<SearchResponse>()
        .await?
        .esearchresult;
    if let Some(error) = result.error {
        return Err(anyhow!("PubMed search failed: {error}"));
    }

    let feedback = [
        ("phrases not found", &result.errorlist.phrasesnotfound),
        ("fields not found", &result.errorlist.fieldsnotfound),
        (
            "quoted phrases not found",
            &result.warninglist.quotedphrasesnotfound,
        ),
        ("phrases ignored", &result.warninglist.phrasesignored),
    ]
    .into_iter()
    .filter(|(_, terms)| !terms.is_empty())
    .map(|(kind, terms)| format!("PubMed {kind}: {}", terms.join(", ")))
    .collect();

    if result.idlist.is_empty() {
        return Ok((Vec::new(), feedback));
    }

    let mut articles = fetch_pubmed_articles(&result.idlist).await?;
    rerank_pubmed_articles(&mut articles, options.prioritize);
    let hits = articles
        .into_iter()
        .take(options.limit as usize)
        .map(PubmedArticle::into_lit_hit)
        .collect();
    Ok((hits, feedback))
}

fn rerank_pubmed_articles(articles: &mut [PubmedArticle], prioritize: &str) {
    match prioritize {
        "recency" => {
            articles.sort_by(|a, b| compare_dates(&a.publication_date, &b.publication_date, true))
        }
        "historical" => {
            articles.sort_by(|a, b| compare_dates(&a.publication_date, &b.publication_date, false))
        }
        _ => {}
    }
}

fn compare_dates(a: &Option<String>, b: &Option<String>, newest_first: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) if newest_first => b.cmp(a),
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

pub async fn fetch_pubmed(pmid: &str) -> Result<Option<PubmedArticle>> {
    Ok(fetch_pubmed_articles(&[pmid.to_string()])
        .await?
        .into_iter()
        .next())
}

fn xml_child<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children().find(|c| c.has_tag_name(name))
}

fn xml_path<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
    path: &[&str],
) -> Option<roxmltree::Node<'a, 'i>> {
    path.iter().try_fold(node, |n, name| xml_child(n, name))
}

fn xml_text(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants()
        .filter(roxmltree::Node::is_text)
        .filter_map(|n| n.text())
        .collect::<String>()
        .trim()
        .to_string()
}

fn pubmed_date(node: roxmltree::Node<'_, '_>) -> Option<String> {
    let year = match xml_child(node, "Year") {
        Some(y) => xml_text(y),
        None => xml_text(xml_child(node, "MedlineDate")?)
            .get(..4)
            .filter(|y| y.bytes().all(|b| b.is_ascii_digit()))?
            .to_string(),
    };
    let month = xml_child(node, "Month").map(xml_text).and_then(|m| {
        const MONTHS: [&str; 12] = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ];
        let lower = m.to_ascii_lowercase();
        match lower.parse::<u32>() {
            Ok(n) if (1..=12).contains(&n) => Some(n),
            _ => MONTHS
                .iter()
                .position(|name| lower.starts_with(name))
                .map(|i| i as u32 + 1),
        }
    });
    let day = xml_child(node, "Day").and_then(|d| xml_text(d).parse::<u32>().ok());
    Some(match (month, day) {
        (Some(m), Some(d)) => format!("{year}-{m:02}-{d:02}"),
        (Some(m), None) => format!("{year}-{m:02}"),
        _ => year,
    })
}

fn pubmed_abstract(parent: roxmltree::Node<'_, '_>) -> String {
    let Some(abs) = xml_child(parent, "Abstract") else {
        return String::new();
    };
    abs.children()
        .filter(|c| c.has_tag_name("AbstractText"))
        .map(|section| match section.attribute("Label") {
            Some(label) if !label.eq_ignore_ascii_case("unlabelled") => {
                format!("{label}: {}", xml_text(section))
            }
            _ => xml_text(section),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn pubmed_authors(parent: roxmltree::Node<'_, '_>) -> Vec<String> {
    let Some(list) = xml_child(parent, "AuthorList") else {
        return Vec::new();
    };
    list.children()
        .filter(|c| c.has_tag_name("Author"))
        .filter_map(|author| {
            if let Some(collective) = xml_child(author, "CollectiveName") {
                return Some(xml_text(collective));
            }
            let last = xml_text(xml_child(author, "LastName")?);
            Some(match xml_child(author, "ForeName") {
                Some(fore) => format!("{} {last}", xml_text(fore)),
                None => last,
            })
        })
        .collect()
}

fn pubmed_article_id(data: roxmltree::Node<'_, '_>, kind: &str) -> Option<String> {
    xml_child(data, "ArticleIdList")?
        .children()
        .find(|c| c.has_tag_name("ArticleId") && c.attribute("IdType") == Some(kind))
        .map(xml_text)
}

fn parse_pubmed_article(node: roxmltree::Node<'_, '_>) -> Option<PubmedArticle> {
    let citation = xml_child(node, "MedlineCitation")?;
    let article = xml_child(citation, "Article")?;
    let data = xml_child(node, "PubmedData");
    let doi = data.and_then(|d| pubmed_article_id(d, "doi")).or_else(|| {
        article
            .children()
            .find(|c| c.has_tag_name("ELocationID") && c.attribute("EIdType") == Some("doi"))
            .map(xml_text)
    });
    Some(PubmedArticle {
        pmid: xml_text(xml_child(citation, "PMID")?),
        title: xml_child(article, "ArticleTitle")
            .map(xml_text)
            .unwrap_or_default(),
        abstract_: pubmed_abstract(article),
        authors: pubmed_authors(article),
        journal: xml_path(article, &["Journal", "Title"])
            .map(xml_text)
            .unwrap_or_default(),
        publication_date: xml_child(article, "ArticleDate")
            .and_then(pubmed_date)
            .or_else(|| {
                xml_path(article, &["Journal", "JournalIssue", "PubDate"]).and_then(pubmed_date)
            }),
        doi,
        pmcid: data.and_then(|d| pubmed_article_id(d, "pmc")),
    })
}

fn parse_pubmed_book_article(node: roxmltree::Node<'_, '_>) -> Option<PubmedArticle> {
    let document = xml_child(node, "BookDocument")?;
    let book = xml_child(document, "Book");
    let book_title = book
        .and_then(|b| xml_child(b, "BookTitle"))
        .map(xml_text)
        .unwrap_or_default();
    Some(PubmedArticle {
        pmid: xml_text(xml_child(document, "PMID")?),
        title: xml_child(document, "ArticleTitle")
            .map(xml_text)
            .unwrap_or_else(|| book_title.clone()),
        abstract_: pubmed_abstract(document),
        authors: pubmed_authors(document),
        journal: book_title,
        publication_date: book
            .and_then(|b| xml_child(b, "PubDate"))
            .and_then(pubmed_date),
        doi: xml_child(node, "PubmedBookData").and_then(|d| pubmed_article_id(d, "doi")),
        pmcid: None,
    })
}

fn parse_pubmed_articles(xml: &str) -> Result<Vec<PubmedArticle>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, options)
        .map_err(|e| anyhow!("Could not parse the PubMed response: {e}"))?;
    Ok(doc
        .root_element()
        .children()
        .filter_map(|n| match n.tag_name().name() {
            "PubmedArticle" => parse_pubmed_article(n),
            "PubmedBookArticle" => parse_pubmed_book_article(n),
            _ => None,
        })
        .collect())
}
