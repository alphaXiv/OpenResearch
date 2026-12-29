use std::collections::HashMap;
use std::sync::OnceLock;

use reqwest::{Client, Method};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::credentials::Credentials;
use system::error::{anyhow, Result};

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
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

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CurrentUser {
    pub id: String,
    pub email: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub first_name: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub last_name: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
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

pub(crate) fn transport_error(base: &str, err: reqwest::Error) -> system::error::Error {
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

pub fn http() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| system::net::remote_client().build().expect("http client"))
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
pub(crate) struct ApiTransportError(pub String);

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
    let base = creds.map_or_else(crate::credentials::default_api_url, |c| c.api_url.clone());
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

const MAX_PUBLISHED_PROJECT_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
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

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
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
    system::clock::paced(std::time::Duration::from_secs(60))
}

pub trait PublishedSummary: Sync {
    fn name(&self) -> &str;
    fn paper_id(&self) -> Option<&str>;
    fn experiments(&self) -> usize;
    fn runs(&self) -> usize;
    fn chats(&self) -> usize;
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
                system::output::human_bytes(MAX_PUBLISHED_PROJECT_BYTES)
            ));
        }
        file.write_all(&chunk).await?;
        on_progress(received, total);
    }
    file.flush().await?;
    Ok(())
}

pub struct OpenResearch<'a>(&'a Credentials);

impl<'a> OpenResearch<'a> {
    pub fn new(creds: &'a Credentials) -> Self {
        Self(creds)
    }

    pub async fn current_user(&self) -> Result<CurrentUserResponse> {
        let creds = self.0;
        tokio::time::timeout(ACCOUNT_TIMEOUT, api_get(creds, "/users/me"))
            .await
            .map_err(|_| {
                ApiTransportError(format!(
                    "Could not reach the API at {}: timed out",
                    creds.api_url
                ))
            })?
    }

    pub async fn link_alphaxiv(&self, id_token: &str) -> Result<()> {
        let creds = self.0;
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

    pub async fn orgs(&self) -> Result<ListOrgs> {
        let creds = self.0;
        api_get(creds, "/orgs").await
    }

    pub async fn catalog(&self) -> Result<ListCatalog> {
        let creds = self.0;
        api_get(creds, "/compute/catalog").await
    }

    pub async fn cpu_catalog(&self) -> Result<ListCpuCatalog> {
        let creds = self.0;
        api_get(creds, "/compute/catalog/cpu").await
    }

    pub async fn create_sandbox(&self, body: &CreateSandboxBody) -> Result<SandboxEnvelope> {
        let creds = self.0;
        let body = serde_json::to_value(body)?;
        api_post(creds, "/sandboxes", body).await
    }

    pub async fn sandbox(&self, sandbox_id: &str) -> Result<SandboxEnvelope> {
        let creds = self.0;
        api_get(creds, &format!("/sandboxes/{sandbox_id}")).await
    }

    pub async fn delete_sandbox(&self, sandbox_id: &str) -> Result<()> {
        let creds = self.0;
        request_no_content(
            creds,
            Method::DELETE,
            &format!("/sandboxes/{sandbox_id}"),
            None,
        )
        .await
    }

    pub async fn sandboxes(&self, org_id: &str) -> Result<ListSandboxes> {
        let creds = self.0;
        api_get(creds, &format!("/sandboxes?organizationId={org_id}")).await
    }

    pub async fn ssh_keys(&self) -> Result<ListSshKeys> {
        let creds = self.0;
        api_get(creds, "/ssh-keys").await
    }

    pub async fn create_ssh_key(&self, name: &str, public_key: &str) -> Result<SshKeyEnvelope> {
        let creds = self.0;
        api_post(
            creds,
            "/ssh-keys",
            serde_json::json!({ "name": name, "publicKey": public_key }),
        )
        .await
    }

    pub async fn publish_project(
        &self,
        source_project_id: &str,
        manifest: &impl PublishedSummary,
        file: &std::path::Path,
        mut on_progress: impl FnMut(u64, u64) + Send + 'static,
    ) -> Result<PublishedProject> {
        let creds = self.0;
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
            tokio::task::spawn_blocking(move || system::paths::digest_file(&digest_path))
                .await
                .map_err(|error| anyhow!("hashing the project failed: {error}"))??;
        if byte_size > MAX_PUBLISHED_PROJECT_BYTES {
            return Err(anyhow!(
            "This project is {} as a .orx file; published projects can be at most {}. Leave out logs or artifacts and try again.",
            system::output::human_bytes(byte_size),
            system::output::human_bytes(MAX_PUBLISHED_PROJECT_BYTES)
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
                "name": manifest.name().trim().chars().take(200).collect::<String>(),
                "paperId": manifest.paper_id(),
                "summary": {
                    "experiments": manifest.experiments(),
                    "runs": manifest.runs(),
                    "chats": manifest.chats(),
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
        let body =
            futures::StreamExt::inspect(tokio_util::io::ReaderStream::new(body), move |chunk| {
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
        &self,
        project_id: &str,
    ) -> Result<Option<PublishedProject>> {
        let creds = self.0;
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

    pub async fn delete_published_project(&self, id: &str) -> Result<()> {
        let creds = self.0;
        shared_projects_request(
            creds,
            Method::DELETE,
            &format!("/shared-projects/{id}"),
            None,
        )
        .await?;
        Ok(())
    }
}
