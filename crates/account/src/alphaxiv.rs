use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine as _;
use futures::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};

use system::error::{anyhow, Result};

pub const RESEARCH_TOOLS: &[&str] = &[
    "answer_pdf_queries",
    "get_paper_content",
    "read_files_from_github_repository",
    "discover_papers",
    "find_researchers",
    "get_researcher",
    "get_researcher_papers",
    "resolve_researchers",
    "get_hot_feed",
];
pub const LIBRARY_READ_TOOLS: &[&str] =
    &["list_library", "list_annotated_papers", "get_paper_notes"];
pub const WRITE_TOOLS: &[&str] = &["save_papers_to_folder", "create_folder"];

const CLIENT_ID: &str = "openresearch-desktop";
const SCOPE: &str = "openid email profile";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const SLOW_DOWN: Duration = Duration::from_secs(5);

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const PROFILE_TTL: Duration = Duration::from_secs(60 * 60);
const MAX_PROFILE_AREAS: usize = 20;
const FORWARDED_MIN_LIFE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug)]
pub enum NotConnected {
    SignedOut,
    ForwardedLapsed,
}
impl std::fmt::Display for NotConnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::SignedOut => "alphaXiv isn't connected. Run `orx login --alphaxiv` to connect it.",
            Self::ForwardedLapsed => "The alphaXiv sign-in your laptop shared with this computer has expired. Reconnect to this computer from OpenResearch on your laptop, with the laptop online, or run `orx login --alphaxiv` here.",
        })
    }
}
impl std::error::Error for NotConnected {}

#[derive(Debug)]
pub struct HttpFailure {
    pub status: reqwest::StatusCode,
    pub message: String,
}
impl std::fmt::Display for HttpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for HttpFailure {}

#[derive(Debug)]
struct Refused {
    status: reqwest::StatusCode,
    error: Option<String>,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.error.as_deref() {
            Some("invalid_grant") => f.write_str("alphaXiv didn't accept the sign-in. Try again."),
            Some(error) => write!(f, "alphaXiv sign-in failed ({}: {error}).", self.status),
            None => write!(f, "alphaXiv sign-in failed ({}).", self.status),
        }
    }
}
impl std::error::Error for Refused {}

fn refusal(error: &system::error::Error) -> Option<&str> {
    error.downcast_ref::<Refused>()?.error.as_deref()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    api_url: String,
    access_token: String,
    refresh_token: String,
    expires_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    me: Option<Me>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    id_token: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    api_url: String,
    access_token: String,
    expires_at_ms: i64,
}

impl From<Tokens> for Access {
    fn from(tokens: Tokens) -> Self {
        Self {
            api_url: tokens.api_url,
            access_token: tokens.access_token,
            expires_at_ms: tokens.expires_at_ms,
        }
    }
}

impl Tokens {
    fn issued(api_url: &str, response: TokenResponse) -> Self {
        Self {
            api_url: api_url.to_string(),
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_at_ms: system::now_ms() + response.expires_in * 1000,
            me: None,
        }
    }
}

pub struct Authorization {
    pub url: String,
    pub state: String,
    api_url: String,
    redirect_uri: String,
    verifier: String,
    nonce: String,
}

impl Authorization {
    pub fn new(port: u16) -> Result<Self> {
        let api_url = crate::credentials::alphaxiv_api_url();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let verifier = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let challenge =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let state = uuid::Uuid::new_v4().to_string();
        let nonce = uuid::Uuid::new_v4().to_string();
        let url = url::Url::parse_with_params(
            &format!("{api_url}/auth/oauth2/authorize"),
            [
                ("response_type", "code"),
                ("client_id", CLIENT_ID),
                ("redirect_uri", redirect_uri.as_str()),
                ("scope", SCOPE),
                ("state", state.as_str()),
                ("nonce", nonce.as_str()),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("prompt", "select_account"),
            ],
        )?
        .to_string();
        Ok(Self {
            url,
            state,
            api_url,
            redirect_uri,
            verifier,
            nonce,
        })
    }

    pub async fn redeem(&self, code: &str) -> Result<(Tokens, String)> {
        let mut response = token_request(
            &self.api_url,
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.redirect_uri.as_str()),
                ("code_verifier", self.verifier.as_str()),
            ],
        )
        .await?;
        let id_token = response
            .id_token
            .take()
            .filter(|token| id_token_nonce(token).as_deref() == Some(self.nonce.as_str()))
            .ok_or_else(|| anyhow!("alphaXiv's sign-in didn't match this request. Try again."))?;
        Ok((Tokens::issued(&self.api_url, response), id_token))
    }
}

pub struct DeviceAuthorization {
    pub url: String,
    pub code: String,
    api_url: String,
    device_code: String,
    interval: Duration,
    expires_in: Duration,
}

#[derive(Deserialize)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: u64,
    interval: Option<u64>,
}

impl DeviceAuthorization {
    pub async fn start() -> Result<Self> {
        let api_url = crate::credentials::alphaxiv_api_url();
        let resource = format!("{api_url}/mcp/v1");
        let response = crate::openresearch::http()
            .post(format!("{api_url}/auth/device/code"))
            .form(&[
                ("client_id", CLIENT_ID),
                ("scope", SCOPE),
                ("resource", resource.as_str()),
            ])
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| crate::openresearch::transport_error(&api_url, e.without_url()))?;

        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(anyhow!(
                "alphaXiv at {api_url} doesn't support signing in from another device yet. Sign in with a browser on the computer running orx."
            ));
        }
        if !status.is_success() {
            let error = response
                .json::<Value>()
                .await
                .ok()
                .and_then(|body| body.get("error")?.as_str().map(str::to_owned));
            return Err(Refused { status, error }.into());
        }
        let issued = response
            .json::<DeviceCode>()
            .await
            .ok()
            .filter(|issued| {
                !issued.user_code.is_empty()
                    && issued
                        .user_code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            .ok_or_else(|| anyhow!("alphaXiv returned an incorrect sign-in code."))?;

        let site = url::Url::parse(&crate::credentials::alphaxiv_web_url())?;
        let bare = |url: &url::Url| {
            url.host_str()
                .map(|host| host.trim_start_matches("www.").to_owned())
        };
        let link = issued
            .verification_uri_complete
            .as_deref()
            .unwrap_or(&issued.verification_uri);
        let url = url::Url::parse(link)
            .ok()
            .filter(|url| url.scheme() == site.scheme() && bare(url) == bare(&site))
            .ok_or_else(|| anyhow!("alphaXiv sent a sign-in link that isn't on {site}."))?;

        Ok(Self {
            url: url.to_string(),
            code: issued.user_code,
            api_url,
            device_code: issued.device_code,
            interval: Duration::from_secs(issued.interval.unwrap_or(5)),
            expires_in: Duration::from_secs(issued.expires_in),
        })
    }

    pub async fn redeem(&self) -> Result<(Tokens, String)> {
        let expired = || {
            anyhow!("The sign-in code expired before it was approved. Try again for a new code.")
        };
        let deadline = tokio::time::Instant::now() + system::clock::paced(self.expires_in);
        let mut interval = self.interval;
        loop {
            tokio::time::sleep(system::clock::paced(interval)).await;
            let grant = [
                ("grant_type", DEVICE_GRANT),
                ("device_code", self.device_code.as_str()),
            ];
            let error = match token_request(&self.api_url, &grant).await {
                Ok(mut response) => {
                    let id_token = response.id_token.take().ok_or_else(|| {
                        anyhow!("alphaXiv's sign-in didn't say who signed in. Try again.")
                    })?;
                    return Ok((Tokens::issued(&self.api_url, response), id_token));
                }
                Err(error) => error,
            };
            match refusal(&error) {
                Some("authorization_pending" | "slow_down")
                    if tokio::time::Instant::now() >= deadline =>
                {
                    return Err(expired())
                }
                Some("authorization_pending") => {}
                Some("slow_down") => interval += SLOW_DOWN,
                Some("access_denied") => {
                    return Err(anyhow!(
                        "The sign-in was denied on alphaXiv. Try again to sign in."
                    ))
                }
                Some("expired_token") => return Err(expired()),
                _ => return Err(error),
            }
        }
    }
}

fn id_token_nonce(id_token: &str) -> Option<String> {
    jwt_claim(id_token, "nonce")
}

pub fn jwt_claim(token: &str, name: &str) -> Option<String> {
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token.split('.').nth(1)?)
        .ok()?;
    let claims = serde_json::from_slice::<Value>(&payload).ok()?;
    claims.get(name)?.as_str().map(str::to_owned)
}

async fn token_request(api_url: &str, grant: &[(&str, &str)]) -> Result<TokenResponse> {
    // alphaXiv's library routes take only access tokens bound to its API
    // resource, which it names after its MCP endpoint.
    let resource = format!("{api_url}/mcp/v1");
    let mut form = grant.to_vec();
    form.extend([("client_id", CLIENT_ID), ("resource", resource.as_str())]);
    let response = crate::openresearch::http()
        .post(format!("{api_url}/auth/oauth2/token"))
        .form(&form)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| crate::openresearch::transport_error(api_url, e.without_url()))?;

    let status = response.status();
    if status.is_success() {
        return response
            .json()
            .await
            .map_err(|_| anyhow!("alphaXiv returned an incorrect token response."));
    }
    let error = response
        .json::<Value>()
        .await
        .ok()
        .and_then(|body| body.get("error")?.as_str().map(str::to_owned));
    Err(Refused { status, error }.into())
}

fn tokens_path() -> PathBuf {
    system::paths::config_dir().join("alphaxiv.json")
}

fn forwarded_path() -> PathBuf {
    system::paths::config_dir().join("alphaxiv-forwarded.json")
}

pub fn signed_in() -> bool {
    signed_in_checked().unwrap_or(false)
}

pub(crate) fn signed_in_checked() -> std::io::Result<bool> {
    Ok(tokens_path().try_exists()? || forwarded_path().try_exists()?)
}

fn load() -> Option<Tokens> {
    serde_json::from_str(&std::fs::read_to_string(tokens_path()).ok()?).ok()
}

fn save(tokens: &Tokens) -> Result<()> {
    std::fs::create_dir_all(system::paths::config_dir())?;
    let body = format!("{}\n", serde_json::to_string_pretty(tokens)?);
    system::paths::atomic_write_with_mode(&tokens_path(), body.as_bytes(), Some(0o600))
}

fn remove(path: PathBuf) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Held until dropped, across threads and processes: reusing a rotated refresh
/// token makes alphaXiv revoke this user's desktop sign-ins everywhere.
async fn lock() -> Result<system::lock::FileLock> {
    std::fs::create_dir_all(system::paths::config_dir())?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(system::paths::config_dir().join("alphaxiv.lock"))?;
    Ok(
        tokio::task::spawn_blocking(move || {
            file.lock().map(|()| system::lock::FileLock::new(file))
        })
        .await??,
    )
}

pub async fn store(
    tokens: &Tokens,
    credentials: Option<&crate::credentials::Credentials>,
) -> Result<()> {
    let lock = lock().await?;
    let previous = load();
    save(tokens)?;
    if let Some(credentials) = credentials {
        if let Err(error) = crate::credentials::save_credentials(credentials).await {
            let _ = previous
                .as_ref()
                .map_or_else(|| remove(tokens_path()), save);
            return Err(error);
        }
    }
    drop(lock);

    if let Some(previous) = previous {
        revoke(&previous).await;
    }
    Ok(())
}

pub async fn revoke(tokens: &Tokens) {
    let _ = crate::openresearch::http()
        .post(format!("{}/auth/oauth2/revoke", tokens.api_url))
        .form(&[
            ("token", tokens.refresh_token.as_str()),
            ("token_type_hint", "refresh_token"),
            ("client_id", CLIENT_ID),
        ])
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await;
}

pub async fn sign_out() -> Result<()> {
    if !tokens_path().exists() {
        return Ok(());
    }
    let _lock = lock().await?;
    if let Some(tokens) = load() {
        revoke(&tokens).await;
    }
    remove(tokens_path())
}

pub fn keep_forwarded(body: &[u8]) -> Result<()> {
    let rejected = |message: String| HttpFailure {
        status: reqwest::StatusCode::BAD_REQUEST,
        message,
    };
    let access = serde_json::from_slice::<Access>(body)
        .ok()
        .filter(|access| {
            !access.access_token.is_empty()
                && access.access_token.bytes().all(|b| b.is_ascii_graphic())
        })
        .ok_or_else(|| rejected("The forwarded alphaXiv sign-in is malformed.".into()))?;
    let here = crate::credentials::alphaxiv_api_url();
    if access.api_url != here {
        return Err(rejected(format!(
            "This computer uses alphaXiv at {here}, not {}.",
            access.api_url
        ))
        .into());
    }
    std::fs::create_dir_all(system::paths::config_dir())?;
    system::paths::atomic_write_with_mode(&forwarded_path(), body, Some(0o600))
}

pub fn forget_forwarded() -> Result<()> {
    remove(forwarded_path())
}

pub async fn forwardable() -> Result<Option<Access>> {
    let min_life_ms = system::clock::paced(FORWARDED_MIN_LIFE).as_millis() as i64;
    match fresh_tokens(None, min_life_ms).await {
        Ok(tokens) => Ok(Some(tokens.into())),
        Err(error) if error.is::<NotConnected>() => Ok(None),
        Err(error) => Err(error),
    }
}

async fn access(rejected: Option<String>) -> Result<Access> {
    if tokens_path().exists() {
        return Ok(fresh_tokens(rejected, 60_000).await?.into());
    }
    let path = forwarded_path();
    let body = match std::fs::read(&path) {
        Ok(body) => body,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(NotConnected::SignedOut.into())
        }
        Err(error) => {
            return Err(anyhow!("Could not read {}: {error}", path.display()));
        }
    };
    let forwarded: Access = serde_json::from_slice(&body).map_err(|error| {
        anyhow!(
            "{} is damaged ({error}). Delete it, or run `orx login --alphaxiv` here.",
            path.display()
        )
    })?;
    if Some(&forwarded.access_token) == rejected.as_ref()
        || forwarded.expires_at_ms <= system::now_ms()
    {
        return Err(NotConnected::ForwardedLapsed.into());
    }
    Ok(forwarded)
}

async fn fresh_tokens(rejected: Option<String>, min_life_ms: i64) -> Result<Tokens> {
    tokio::spawn(async move {
        let fresh = |tokens: &Tokens| {
            Some(&tokens.access_token) != rejected.as_ref()
                && tokens.expires_at_ms > system::now_ms() + min_life_ms
        };
        let tokens = load().ok_or(NotConnected::SignedOut)?;
        if fresh(&tokens) {
            return Ok(tokens);
        }

        let _lock = lock().await?;
        let tokens = load().ok_or(NotConnected::SignedOut)?;
        if fresh(&tokens) {
            return Ok(tokens);
        }
        let grant = [
            ("grant_type", "refresh_token"),
            ("refresh_token", tokens.refresh_token.as_str()),
        ];
        let refreshed = match token_request(&tokens.api_url, &grant).await {
            Ok(response) => Tokens {
                me: tokens.me,
                ..Tokens::issued(&tokens.api_url, response)
            },
            Err(error) if refusal(&error) == Some("invalid_grant") => {
                remove(tokens_path())?;
                return Err(NotConnected::SignedOut.into());
            }
            Err(error) => return Err(error),
        };
        save(&refreshed)?;
        Ok(refreshed)
    })
    .await?
}

pub async fn send(request: impl Fn(&str) -> reqwest::RequestBuilder) -> Result<reqwest::Response> {
    let attempt = |access: &Access| {
        let api_url = access.api_url.clone();
        let sent = request(&api_url).bearer_auth(&access.access_token).send();
        async move {
            sent.await
                .map_err(|e| crate::openresearch::transport_error(&api_url, e.without_url()))
        }
    };
    let first = access(None).await?;
    let mut response = attempt(&first).await?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        response = attempt(&access(Some(first.access_token)).await?).await?;
    }

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(NotConnected::SignedOut.into());
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        return Err(HttpFailure {
            status,
            message: "alphaXiv denied this request.".into(),
        }
        .into());
    }
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or(text);
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(HttpFailure {
                status,
                message: format!("alphaXiv: {message}"),
            }
            .into());
        }
        return Err(anyhow!("alphaXiv request failed ({status})."));
    }
    Ok(response)
}

async fn get(path: &str, query: &[(&str, &str)]) -> Result<Value> {
    send(|api| {
        crate::openresearch::http()
            .get(format!("{api}{path}"))
            .query(query)
            .timeout(REQUEST_TIMEOUT)
    })
    .await?
    .json()
    .await
    .map_err(|_| anyhow!("alphaXiv returned an unexpected response."))
}

pub async fn folders() -> Result<Value> {
    let mut folders = get("/folders/v3", &[]).await?;
    if let Some(items) = folders.as_array_mut() {
        for folder in items {
            let count = folder
                .get("papers")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if let Some(object) = folder.as_object_mut() {
                object.remove("papers");
                object.insert("paperCount".into(), count.into());
            }
        }
    }
    Ok(folders)
}

pub async fn papers(
    folder: Option<&str>,
    cursor: Option<&str>,
    search: Option<&str>,
) -> Result<Value> {
    let mut query = vec![("scope", if folder.is_some() { "folder" } else { "all" })];
    if let Some(folder) = folder {
        query.push(("folder", folder));
    }
    if let Some(cursor) = cursor {
        query.push(("cursor", cursor));
    }
    if let Some(search) = search {
        query.push(("search", search));
    }
    let mut page = get("/folders/v4/papers", &query).await?;
    if let Some(papers) = page.get_mut("papers").and_then(Value::as_array_mut) {
        for paper in papers {
            if let Some(id) = paper.get("universalId").and_then(Value::as_str) {
                let url = format!(
                    "{}/abs/{}",
                    crate::credentials::alphaxiv_web_url().trim_end_matches('/'),
                    id
                );
                paper["url"] = url.into();
            }
        }
    }
    Ok(page)
}

pub fn user_id_on_disk() -> Option<String> {
    let token = match load() {
        Some(tokens) => tokens.access_token,
        None => {
            let body = std::fs::read(forwarded_path()).ok()?;
            let lent = serde_json::from_slice::<Access>(&body).ok()?;
            if lent.expires_at_ms <= system::now_ms() {
                return None;
            }
            lent.access_token
        }
    };
    jwt_claim(&token, "sub")
}

async fn user_id() -> Result<String> {
    let access = access(None).await?;
    jwt_claim(&access.access_token, "sub")
        .ok_or_else(|| anyhow!("alphaXiv sent an access token without a user."))
}

fn researcher_slug(user: &Value) -> Option<&str> {
    user.get("researcherSlug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| {
            !slug.is_empty()
                && slug
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

#[derive(Clone)]
struct Profile {
    user: Value,
    card: Option<Value>,
}

async fn profile(id: &str) -> Result<Profile> {
    type Memo = Option<(String, std::time::Instant, Profile)>;
    static MEMO: tokio::sync::Mutex<Memo> = tokio::sync::Mutex::const_new(None);
    let mut memo = MEMO.lock().await;
    if let Some((_, _, profile)) = memo
        .as_ref()
        .filter(|(user, at, _)| user == id && at.elapsed() < PROFILE_TTL)
    {
        return Ok(profile.clone());
    }

    let user = get(&format!("/users/v3/{id}"), &[]).await?;
    let slug = researcher_slug(&user).map(str::to_owned);
    let card = match &slug {
        Some(slug) => get(&format!("/researchers/v1/cards/{slug}"), &[])
            .await
            .ok(),
        None => None,
    };
    let profile = Profile { user, card };

    if slug.is_none() || profile.card.is_some() {
        *memo = Some((id.to_owned(), std::time::Instant::now(), profile.clone()));
    }
    Ok(profile)
}

#[derive(Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    name: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    avatar_url: Option<String>,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub async fn me() -> Result<Me> {
    let Some(kept) = load().and_then(|tokens| tokens.me) else {
        return fetch_me().await;
    };
    tokio::spawn(async {
        if let Err(error) = fetch_me().await {
            eprintln!("orx up: could not refresh the alphaXiv profile: {error:#}");
        }
    });
    Ok(kept)
}

async fn fetch_me() -> Result<Me> {
    let id = user_id().await?;
    let Profile { user, card } = profile(&id).await?;

    let name = card
        .as_ref()
        .and_then(|card| text(card, "name"))
        .or_else(|| text(&user, "realName"));

    let photo = card
        .as_ref()
        .filter(|card| card.get("takenDown").and_then(Value::as_bool) != Some(true))
        .and_then(|card| card.get("photoUrl")?.as_str())
        .filter(|url| !url.is_empty());

    let avatars = user.get("avatar").and_then(Value::as_array);
    let url = |kind: &str| {
        avatars?
            .iter()
            .find(|avatar| avatar.get("type").and_then(Value::as_str) == Some(kind))?
            .get("url")?
            .as_str()
    };
    let avatar_url = photo
        .or_else(|| url("thumbnail"))
        .or_else(|| url("full_size"));
    let me = Me {
        name: name.map(str::to_owned),
        avatar_url: avatar_url.map(str::to_owned),
    };
    if researcher_slug(&user).is_some() && card.is_none() {
        return Ok(me);
    }

    let kept = async {
        let _lock = lock().await?;
        let signed_in = load().filter(|tokens| {
            jwt_claim(&tokens.access_token, "sub").as_deref() == Some(id.as_str())
        });
        if let Some(mut tokens) = signed_in.filter(|tokens| tokens.me.as_ref() != Some(&me)) {
            tokens.me = Some(me.clone());
            save(&tokens)?;
        }
        Ok::<(), system::error::Error>(())
    };
    if let Err(error) = kept.await {
        eprintln!("orx up: could not keep the alphaXiv profile: {error:#}");
    }
    Ok(me)
}

pub async fn research_profile() -> Result<system::settings::ResearchProfile> {
    type Memo = Option<(
        String,
        std::time::Instant,
        system::settings::ResearchProfile,
    )>;
    static MEMO: std::sync::Mutex<Memo> = std::sync::Mutex::new(None);
    let id = user_id().await?;
    let cached = MEMO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|(user, at, _)| *user == id && at.elapsed() < PROFILE_TTL)
        .map(|(_, _, profile)| profile.clone());
    if let Some(profile) = cached {
        return Ok(profile);
    }
    let topics_path = format!("/users/v3/{id}/following/topics");
    let (profile, topics) = tokio::join!(profile(&id), get(&topics_path, &[]));
    let Profile { user, card } = profile?;
    let complete = topics.is_ok() && (researcher_slug(&user).is_none() || card.is_some());
    let areas = card
        .as_ref()
        .and_then(|card| card.get("researchAreas"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let followed = topics.ok();
    let followed = followed
        .as_ref()
        .and_then(|topics| topics.get("topics"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|topic| topic.get("topic")?.as_str());
    let mut research_areas = Vec::<String>::new();
    for area in areas.chain(followed) {
        if research_areas.len() < MAX_PROFILE_AREAS && !research_areas.iter().any(|a| a == area) {
            research_areas.push(area.to_owned());
        }
    }
    let card_text = |key| card.as_ref().and_then(|card| text(card, key));
    let background = [
        card_text("headline"),
        text(&user, "institution").or_else(|| card_text("affiliation")),
        text(&user, "biography").or_else(|| card_text("bio")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n");
    let profile = system::settings::ResearchProfile {
        research_areas,
        background: (!background.is_empty()).then_some(background),
        ..Default::default()
    };
    if complete {
        *MEMO
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((id, std::time::Instant::now(), profile.clone()));
    }
    Ok(profile)
}

pub async fn print_library(json: bool) -> Result<()> {
    let mut folders = folders().await?;
    let items = folders
        .as_array_mut()
        .ok_or_else(|| anyhow!("alphaXiv returned an incorrect folder list."))?;
    for folder in items {
        let id = folder
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("alphaXiv returned an incorrect folder."))?
            .to_string();
        let mut all = Vec::new();
        let mut cursor = None;
        loop {
            let page = papers(Some(&id), cursor.as_deref(), None).await?;
            all.extend(
                page.get("papers")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow!("alphaXiv returned an incorrect paper list."))?
                    .iter()
                    .cloned(),
            );
            cursor = page
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        folder["papers"] = all.into();
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&folders)?);
    } else if let Some(items) = folders.as_array() {
        for folder in items {
            println!(
                "{} ({})",
                folder["name"].as_str().unwrap_or(""),
                folder["paperCount"]
            );
            if let Some(papers) = folder["papers"].as_array() {
                for paper in papers {
                    let authors = paper["authors"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    println!(
                        "  {} — {} · {}\n    {}",
                        paper["title"].as_str().unwrap_or(""),
                        authors,
                        paper["publishedAt"].as_str().unwrap_or(""),
                        paper["url"].as_str().unwrap_or("")
                    );
                }
            }
        }
    }
    Ok(())
}

pub async fn forward_mcp(message: &Value, signed_in: bool) -> Result<Value> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        system::net::remote_client()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("http client")
    });
    let request = |api: &str, path: &str| {
        client
            .post(format!("{api}{path}"))
            .header("Accept", "application/json, text/event-stream")
            .json(message)
    };
    let response = if signed_in {
        send(|api| request(api, "/mcp/v1")).await?
    } else {
        request(&crate::credentials::alphaxiv_api_url(), "/mcp/v1/anonymous")
            .send()
            .await?
            .error_for_status()?
    };
    mcp_reply(response, message, "alphaXiv").await
}

pub async fn mcp_reply(
    response: reqwest::Response,
    message: &Value,
    service: &str,
) -> Result<Value> {
    if !response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"))
    {
        return Ok(response.json().await?);
    }
    let stream = response.bytes_stream().map_err(std::io::Error::other);
    let mut lines = BufReader::new(tokio_util::io::StreamReader::new(stream)).lines();
    let mut data = String::new();
    while let Some(line) = lines.next_line().await? {
        if line.is_empty() {
            if !data.is_empty() {
                let reply: Value = serde_json::from_str(&data)?;
                if reply.get("id") == message.get("id") {
                    return Ok(reply);
                }
                data.clear();
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            data.push('\n');
        }
    }
    Err(anyhow!("{service} closed the stream before replying."))
}
