use super::*;
use std::collections::BTreeMap;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HfSettings {
    configured: bool,
    source: Option<&'static str>,
    masked_token: Option<String>,
    validation_status: &'static str,
    validation_error: Option<String>,
    username: Option<String>,
    jobs_write: Option<bool>,
    source_staging: Option<bool>,
    source_staging_error: Option<String>,
    namespace: Option<String>,
    namespace_source: Option<&'static str>,
    namespace_error: Option<String>,
    orgs: Vec<crate::jobs::huggingface::OrgSummary>,
}

pub(super) fn mask_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() < 8 {
        return "…".to_string();
    }
    format!(
        "{}…{}",
        chars[..3].iter().collect::<String>(),
        chars[chars.len() - 4..].iter().collect::<String>()
    )
}

pub(super) async fn hf_token_status() -> HfSettings {
    let Ok((token, source)) = crate::jobs::huggingface::resolve_token_with_source() else {
        return hf_missing();
    };
    let who = crate::jobs::huggingface::who(&token).await;
    hf_status(&token, source, who).await
}

fn hf_missing() -> HfSettings {
    HfSettings {
        configured: false,
        source: None,
        masked_token: None,
        validation_status: "missing",
        validation_error: None,
        username: None,
        jobs_write: None,
        source_staging: None,
        source_staging_error: None,
        namespace: None,
        namespace_source: None,
        namespace_error: None,
        orgs: Vec::new(),
    }
}

async fn hf_status(
    token: &str,
    source: crate::jobs::huggingface::TokenSource,
    who: Result<crate::jobs::huggingface::WhoAmI>,
) -> HfSettings {
    use crate::jobs::huggingface::{self, TokenSource};
    let saved = huggingface::saved_namespace();
    let namespace_source = saved.as_ref().map(|(_, source)| *source);
    let source = match source {
        TokenSource::Env => "env",
        TokenSource::OpenresearchEnv => "openresearchEnv",
        TokenSource::HfCache => "hfCache",
    };
    match who {
        Ok(who) => {
            let (namespace, namespace_error) =
                match huggingface::pick_namespace(&who, saved.as_ref().map(|(n, _)| n.as_str())) {
                    Ok(namespace) => (Some(namespace), None),
                    Err(refused) => (None, Some(refused.to_string())),
                };
            let (source_staging, source_staging_error) = match &namespace {
                None => (None, None),
                Some(namespace) => match huggingface::can_stage_source(token, namespace).await {
                    Ok(true) => (Some(true), None),
                    Ok(false) => (Some(false), Some(huggingface::staging_forbidden(namespace))),
                    Err(error) => (None, Some(error.to_string())),
                },
            };
            HfSettings {
                configured: true,
                source: Some(source),
                masked_token: Some(mask_token(token)),
                validation_status: "valid",
                validation_error: None,
                jobs_write: namespace.as_deref().and_then(|ns| who.jobs_write(ns)),
                username: Some(who.name),
                source_staging,
                source_staging_error,
                namespace,
                namespace_source,
                namespace_error,
                orgs: who.orgs,
            }
        }
        Err(error) => {
            let validation_status = if error
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|error| error.status() == Some(reqwest::StatusCode::UNAUTHORIZED))
            {
                "invalid"
            } else {
                "unreachable"
            };
            HfSettings {
                configured: true,
                source: Some(source),
                masked_token: Some(mask_token(token)),
                validation_status,
                validation_error: Some(error.to_string()),
                username: None,
                jobs_write: None,
                source_staging: None,
                source_staging_error: None,
                namespace: None,
                namespace_source,
                namespace_error: None,
                orgs: Vec::new(),
            }
        }
    }
}

pub(super) async fn hf_settings() -> Json<Value> {
    Json(json!(hf_token_status().await))
}

pub(super) async fn tinker_settings() -> ApiResult {
    use crate::jobs::tinker;
    let Ok((key, source)) = tinker::resolve_api_key_with_source() else {
        return Ok(Json(
            json!({ "validationStatus": tinker::KeyStatus::Missing, "processEnv": false, "maskedKey": null }),
        ));
    };
    let status = tinker::validate_api_key(&key).await.map_err(bad_request)?;
    Ok(Json(json!({
        "validationStatus": status,
        "processEnv": source == tinker::ApiKeySource::Env,
        "maskedKey": mask_token(&key),
    })))
}

#[derive(Deserialize)]
pub(super) struct SetTinkerKeyReq {
    key: String,
}

pub(super) async fn set_tinker_key(Json(req): Json<SetTinkerKeyReq>) -> ApiResult {
    use crate::jobs::tinker;
    let key = req.key.trim().to_string();
    if key.is_empty() {
        return Err(bad_request("API key is required"));
    }
    let status = tinker::validate_api_key(&key).await.map_err(bad_request)?;
    if status == tinker::KeyStatus::Invalid {
        return Err(bad_request(
            "Invalid Tinker API key. The existing key was not changed.",
        ));
    }
    let process_key = std::env::var(tinker::API_KEY_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let effective_status = if let Some(ref process_key) = process_key {
        if process_key.trim() == key {
            status
        } else {
            tinker::validate_api_key(process_key.trim())
                .await
                .map_err(bad_request)?
        }
    } else {
        status
    };
    let masked_key = mask_token(process_key.as_deref().map(str::trim).unwrap_or(&key));
    tokio::task::spawn_blocking(move || {
        crate::config::write_synced_env_var(tinker::API_KEY_ENV, &key)
    })
    .await
    .map_err(|e| anyhow!("env write task failed: {e}"))??;
    Ok(Json(
        json!({ "validationStatus": effective_status, "processEnv": process_key.is_some(), "maskedKey": masked_key }),
    ))
}

#[derive(Deserialize)]
pub(super) struct SetHfTokenReq {
    token: String,
}

pub(super) async fn set_hf_token(Json(req): Json<SetHfTokenReq>) -> ApiResult {
    configure_hf(Some(req.token), None).await
}

#[derive(Deserialize)]
pub(super) struct SetHfNamespaceReq {
    namespace: Option<String>,
}

pub(super) async fn set_hf_namespace(Json(req): Json<SetHfNamespaceReq>) -> ApiResult {
    configure_hf(None, Some(req.namespace)).await
}

#[derive(Default)]
struct HfIdentities(Vec<(String, crate::jobs::huggingface::WhoAmI)>);

impl HfIdentities {
    async fn get(&mut self, token: &str) -> Result<crate::jobs::huggingface::WhoAmI> {
        if let Some((_, who)) = self.0.iter().find(|(known, _)| known == token) {
            return Ok(who.clone());
        }
        let who = crate::jobs::huggingface::who(token).await?;
        self.0.push((token.to_string(), who.clone()));
        Ok(who)
    }
}

async fn configure_hf(token: Option<String>, namespace: Option<Option<String>>) -> ApiResult {
    use crate::jobs::huggingface;
    let token = match token.map(|t| t.trim().to_string()) {
        Some(t) if t.is_empty() => return Err(bad_request("token is required")),
        other => other,
    };
    let namespace = namespace.map(hf_namespace_choice);
    if namespace.is_some() {
        hf_namespace_locked()?;
    }
    let mut identities = HfIdentities::default();
    if let Some(token) = &token {
        identities.get(token).await.map_err(bad_request)?;
    }
    if let Some(Some(namespace)) = &namespace {
        let effective = match (process_hf_token(), &token) {
            (Some(process), _) => process,
            (None, Some(token)) => token.clone(),
            (None, None) => huggingface::resolve_token().map_err(bad_request)?,
        };
        let who = identities.get(&effective).await.map_err(bad_request)?;
        who.check_member(namespace)
            .map_err(|refused| bad_request(refused.to_string()))?;
    }
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut writes = Vec::new();
        if let Some(token) = &token {
            writes.push(("HF_TOKEN", token.as_str()));
        }
        if let Some(Some(namespace)) = &namespace {
            writes.push((huggingface::NAMESPACE, namespace.as_str()));
        }
        if !writes.is_empty() {
            crate::config::write_synced_env_vars(&writes)?;
        }
        if let Some(None) = namespace {
            crate::config::remove_synced_env_var(huggingface::NAMESPACE)?;
        }
        Ok(())
    })
    .await
    .map_err(|e| anyhow!("env write task failed: {e}"))??;
    let Ok((token, source)) = huggingface::resolve_token_with_source() else {
        return Ok(Json(json!(hf_missing())));
    };
    let who = identities.get(&token).await;
    Ok(Json(json!(hf_status(&token, source, who).await)))
}

fn process_hf_token() -> Option<String> {
    std::env::var("HF_TOKEN")
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn hf_namespace_locked() -> Result<(), ApiError> {
    use crate::jobs::huggingface;
    if matches!(huggingface::saved_namespace(), Some((_, "env"))) {
        return Err(bad_request(format!(
            "{} is set in the process environment. Remove it there to choose where Hugging Face \
             Jobs launch here.",
            huggingface::NAMESPACE
        )));
    }
    Ok(())
}

fn hf_namespace_choice(namespace: Option<String>) -> Option<String> {
    namespace
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
}

use crate::jobs::vercel;

fn vercel_process_env() -> bool {
    [
        vercel::OIDC_TOKEN,
        vercel::TOKEN,
        vercel::TEAM_ID,
        vercel::PROJECT_ID,
    ]
    .iter()
    .any(|key| matches!(vercel::credential(key), Some((_, "env"))))
}

async fn vercel_scopes(token: &str, team_id: Option<String>) -> system::error::Result<Value> {
    let api = vercel::Api::new(token)?;
    let teams = api.teams().await?;
    if teams.is_empty() {
        return Err(anyhow!(
            "This token can't see any Vercel team. Create a token with access to a team."
        ));
    }
    let known = |id: &String| teams.iter().any(|team| &team.id == id);
    let saved = vercel::credential(vercel::TEAM_ID).map(|(id, _)| id);
    let team_id = match team_id.filter(known).or(saved.filter(known)) {
        Some(id) => id,
        None => api
            .default_team_id()
            .await
            .ok()
            .flatten()
            .filter(known)
            .unwrap_or_else(|| teams[0].id.clone()),
    };
    let projects = api.projects(&team_id).await?;
    Ok(json!({ "teams": teams, "teamId": team_id, "projects": projects }))
}

pub(super) async fn vercel_settings_json() -> Value {
    let token = vercel::credential(vercel::TOKEN);
    let scopes = match &token {
        Some((token, _)) => Some(vercel_scopes(token, None).await),
        None => None,
    };
    json!({
        "configured": vercel::token_source().is_some(),
        "processEnv": vercel_process_env(),
        "oidc": vercel::credential(vercel::OIDC_TOKEN).is_some(),
        "maskedToken": token.as_ref().map(|(token, _)| mask_token(token)),
        "projectId": vercel::credential(vercel::PROJECT_ID).map(|(id, _)| id),
        "scopes": scopes.as_ref().and_then(|scopes| scopes.as_ref().ok()),
        "error": scopes.and_then(std::result::Result::err).map(|error| error.to_string()),
    })
}

pub(super) async fn vercel_settings() -> ApiResult {
    Ok(Json(vercel_settings_json().await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VercelScopesReq {
    token: Option<String>,
    team_id: Option<String>,
}

fn vercel_request_token(token: Option<String>) -> Result<String, ApiError> {
    token
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
        .or_else(|| vercel::credential(vercel::TOKEN).map(|(token, _)| token))
        .ok_or_else(|| bad_request("Enter a Vercel access token."))
}

pub(super) async fn vercel_scopes_route(Json(req): Json<VercelScopesReq>) -> ApiResult {
    let token = vercel_request_token(req.token)?;
    Ok(Json(
        vercel_scopes(&token, req.team_id)
            .await
            .map_err(bad_request)?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetVercelReq {
    token: Option<String>,
    team_id: String,
    project_id: Option<String>,
    new_project: Option<String>,
}

pub(super) async fn set_vercel(Json(req): Json<SetVercelReq>) -> ApiResult {
    if vercel_process_env() {
        return Err(bad_request(
            "Vercel credentials are set in the process environment. Remove them there to set up \
             Vercel here.",
        ));
    }
    let token = vercel_request_token(req.token)?;
    let api = vercel::Api::new(&token).map_err(bad_request)?;
    let teams = api.teams().await.map_err(bad_request)?;
    if !teams.iter().any(|team| team.id == req.team_id) {
        return Err(bad_request("This token can't use that Vercel team."));
    }
    let project_id = match (req.project_id, req.new_project) {
        (_, Some(name)) => {
            api.create_project(&req.team_id, name.trim())
                .await
                .map_err(bad_request)?
                .id
        }
        (Some(id), None) => {
            let projects = api.projects(&req.team_id).await.map_err(bad_request)?;
            if !projects.iter().any(|project| project.id == id) {
                return Err(bad_request("That project isn't in the chosen Vercel team."));
            }
            id
        }
        (None, None) => return Err(bad_request("Choose a Vercel project.")),
    };
    let team_id = req.team_id;
    tokio::task::spawn_blocking(move || {
        crate::config::write_synced_env_vars(&[
            (vercel::TOKEN, &token),
            (vercel::TEAM_ID, &team_id),
            (vercel::PROJECT_ID, &project_id),
        ])?;
        crate::config::remove_synced_env_var(vercel::OIDC_TOKEN)
    })
    .await
    .map_err(|e| anyhow!("env write task failed: {e}"))??;
    Ok(Json(vercel_settings_json().await))
}

use crate::jobs::modal;

pub(super) fn modal_settings_json() -> system::error::Result<Value> {
    let token = modal::resolve_token()?;
    Ok(json!({
        "tokenConfigured": token.is_some(),
        "tokenSource": token.as_ref().map(|token| token.source),
        "maskedTokenId": token.as_ref().map(|token| mask_token(&token.id)),
        "maskedTokenSecret": token.as_ref().map(|token| mask_token(&token.secret)),
        "processEnv": std::env::var_os("MODAL_TOKEN_ID").is_some() || std::env::var_os("MODAL_TOKEN_SECRET").is_some(),
    }))
}

pub(super) async fn modal_settings() -> ApiResult {
    Ok(Json(modal_settings_json().map_err(bad_request)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetModalTokenReq {
    token_id: String,
    token_secret: String,
}

pub(super) async fn set_modal_token(Json(req): Json<SetModalTokenReq>) -> ApiResult {
    let id = req.token_id.trim().to_string();
    let secret = req.token_secret.trim().to_string();
    if id.is_empty() || secret.is_empty() {
        return Err(bad_request(
            "Both the Modal token ID and secret are required.",
        ));
    }
    if std::env::var_os("MODAL_TOKEN_ID").is_some()
        || std::env::var_os("MODAL_TOKEN_SECRET").is_some()
    {
        return Err(bad_request("Modal credentials are overridden by the process environment. Remove those overrides before replacing the token here."));
    }
    modal::resolve_token().map_err(bad_request)?;
    let masked_id = mask_token(&id);
    let masked_secret = mask_token(&secret);
    tokio::task::spawn_blocking(move || {
        crate::config::write_synced_env_vars(&[
            ("MODAL_TOKEN_ID", &id),
            ("MODAL_TOKEN_SECRET", &secret),
        ])
    })
    .await
    .map_err(|e| anyhow!("env write task failed: {e}"))??;
    Ok(Json(json!({
        "tokenConfigured": true, "tokenSource": "syncedEnv", "processEnv": false,
        "maskedTokenId": masked_id, "maskedTokenSecret": masked_secret,
    })))
}

use crate::jobs::kubernetes as k8s;

pub(super) async fn k8s_settings_json() -> Value {
    let settings = k8s::load_settings().ok().flatten();
    let configured = settings.is_some();
    let settings = settings.unwrap_or_default();
    let (contexts, current) = k8s::list_contexts().await.unwrap_or((Vec::new(), None));
    let preflight = k8s::preflight(settings.context.as_deref(), &settings.namespace).await;
    json!({
        "configured": configured,
        "contexts": contexts,
        "currentContext": current,
        "context": settings.context,
        "namespace": settings.namespace,
        "preflight": preflight,
    })
}

pub(super) async fn k8s_settings() -> ApiResult {
    Ok(Json(k8s_settings_json().await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetK8sSettingsReq {
    context: Option<String>,
    namespace: Option<String>,
}

pub(super) async fn set_k8s_settings(Json(req): Json<SetK8sSettingsReq>) -> ApiResult {
    let mut settings = k8s::load_settings()?.unwrap_or_default();
    if let Some(ctx) = req.context {
        settings.context = Some(ctx.trim().to_string()).filter(|c| !c.is_empty());
    }
    if let Some(ns) = req.namespace {
        let ns = ns.trim().to_string();
        settings.namespace = if ns.is_empty() {
            "default".to_string()
        } else {
            ns
        };
    }
    k8s::save_settings(&settings)?;
    Ok(Json(k8s_settings_json().await))
}

pub(super) fn list_ssh_hosts() -> Vec<Value> {
    let Some(home) = system::config::home_dir() else {
        return Vec::new();
    };
    ssh_hosts_in(&home)
}

pub(super) fn list_remote_hosts() -> Vec<Value> {
    let home = system::config::home_dir().unwrap_or_default();
    let mut reader = SshHostReader::new(&home);
    reader.read_file(&remote::ssh::hosts::List::Remotes.path());
    let commands: std::collections::HashMap<String, String> =
        remote::ssh::hosts::read(remote::ssh::hosts::List::Remotes)
            .unwrap_or_else(|error| {
                eprintln!("orx up: {error:#}");
                Vec::new()
            })
            .into_iter()
            .map(|block| {
                let command = block.to_command();
                (block.host, command)
            })
            .collect();
    for entry in &mut reader.hosts {
        if let Some(host) = entry.get("host").and_then(Value::as_str) {
            if let Some(command) = commands.get(host) {
                entry["command"] = json!(command);
            }
        }
    }
    reader.hosts
}

const SSH_INCLUDE_MAX_DEPTH: usize = 16;

fn ssh_hosts_in(home: &std::path::Path) -> Vec<Value> {
    let mut reader = SshHostReader::new(home);
    reader.read_file(&remote::ssh::hosts::List::Compute.path());
    for host in &mut reader.hosts {
        host["saved"] = json!(true);
    }
    reader.read_file(&home.join(".ssh").join("config"));
    reader.hosts
}

struct SshHostReader<'a> {
    home: &'a std::path::Path,
    hosts: Vec<Value>,
    current: Vec<usize>,
    stack: Vec<std::path::PathBuf>,
}

impl<'a> SshHostReader<'a> {
    fn new(home: &'a std::path::Path) -> Self {
        Self {
            home,
            hosts: Vec::new(),
            current: Vec::new(),
            stack: Vec::new(),
        }
    }

    fn read_file(&mut self, path: &std::path::Path) {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.stack.len() > SSH_INCLUDE_MAX_DEPTH || self.stack.contains(&key) {
            return;
        }
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        self.stack.push(key);
        let enclosing = self.current.clone();
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (key, value) = match line.split_once([' ', '\t', '=']) {
                Some((k, v)) => (
                    k.trim().to_ascii_lowercase(),
                    v.trim().trim_start_matches('=').trim(),
                ),
                None => continue,
            };
            let args = remote::ssh::hosts::config_args(value);
            if args.is_empty() {
                continue;
            }
            match key.as_str() {
                "host" => {
                    let current = args
                        .into_iter()
                        .filter(|name| !name.contains(['*', '?', '!']))
                        .map(|name| self.host_index(&name))
                        .collect();
                    self.current = current;
                    continue;
                }
                "match" => {
                    self.current.clear();
                    continue;
                }
                "include" => {
                    for pattern in args {
                        for file in expand_ssh_include(self.home, &pattern) {
                            self.read_file(&file);
                        }
                    }
                    continue;
                }
                _ => {}
            }
            let field = match key.as_str() {
                "hostname" => "hostname",
                "user" => "user",
                "port" => "port",
                "identityfile" => "identityFile",
                _ => continue,
            };
            let value = args.join(" ");
            for &i in &self.current {
                if self.hosts[i].get(field).is_none() {
                    self.hosts[i][field] = json!(value);
                }
            }
        }
        self.current = enclosing;
        self.stack.pop();
    }

    fn host_index(&mut self, name: &str) -> usize {
        if let Some(i) = self
            .hosts
            .iter()
            .position(|h| h.get("host").and_then(Value::as_str) == Some(name))
        {
            return i;
        }
        self.hosts.push(json!({ "host": name }));
        self.hosts.len() - 1
    }
}

fn expand_ssh_include(home: &std::path::Path, pattern: &str) -> Vec<std::path::PathBuf> {
    use std::path::Path;
    let pattern = if let Some(rest) = pattern.strip_prefix('~') {
        let (user, rest) = rest.split_once(['/', '\\']).unwrap_or((rest, ""));
        let home = if user.is_empty() {
            home.to_path_buf()
        } else if let Some(home) = ssh_user_home(user) {
            home
        } else {
            return Vec::new();
        };
        let home = glob::Pattern::escape(&home.to_string_lossy());
        if rest.is_empty() {
            home
        } else {
            format!("{home}/{rest}")
        }
    } else if Path::new(pattern).is_absolute() || pattern.starts_with(['/', '\\']) {
        pattern.to_string()
    } else {
        format!(
            "{}/{pattern}",
            glob::Pattern::escape(&home.join(".ssh").to_string_lossy())
        )
    };
    let pattern = ssh_include_glob(&pattern);
    let Ok(matcher) = glob::Pattern::new(&pattern) else {
        return Vec::new();
    };
    let options = glob::MatchOptions {
        case_sensitive: !cfg!(windows),
        require_literal_separator: true,
        require_literal_leading_dot: true,
    };
    // glob's directory filter drops even explicit dot patterns and panics on
    // non-UTF-8 names. Apply the literal-dot rule to safe full-path matches.
    let scan_options = glob::MatchOptions {
        require_literal_leading_dot: false,
        ..options
    };
    glob::glob_with(&pattern, scan_options)
        .map(|paths| {
            paths
                .flatten()
                .filter(|path| matcher.matches_path_with(path, options))
                .collect()
        })
        .unwrap_or_default()
}

fn ssh_include_glob(pattern: &str) -> String {
    let mut result = String::new();
    let mut in_class = false;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && !cfg!(windows) && !in_class {
            let Some(literal) = chars.next() else {
                result.push(c);
                break;
            };
            result.push_str(&glob::Pattern::escape(&literal.to_string()));
            continue;
        }
        result.push(c);
        match c {
            '[' => in_class = true,
            ']' => in_class = false,
            '*' if !in_class => {
                while chars.peek() == Some(&'*') {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    result
}

#[cfg(unix)]
fn ssh_user_home(user: &str) -> Option<std::path::PathBuf> {
    use std::ffi::{CStr, CString, OsStr};
    use std::os::unix::ffi::OsStrExt;

    let user = CString::new(user).ok()?;
    let mut buffer = vec![0u8; 16384];
    loop {
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        // SAFETY: the input and writable buffers remain valid throughout the call.
        let error = unsafe {
            libc::getpwnam_r(
                user.as_ptr(),
                entry.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            )
        };
        if error == libc::ERANGE && buffer.len() < 1024 * 1024 {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if error != 0 || result.is_null() {
            return None;
        }
        // SAFETY: success initializes the entry and its string lives in buffer.
        let directory = unsafe { CStr::from_ptr(entry.assume_init().pw_dir) };
        return Some(OsStr::from_bytes(directory.to_bytes()).into());
    }
}

#[cfg(windows)]
fn ssh_user_home(user: &str) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_INSUFFICIENT_BUFFER};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::LookupAccountNameW;

    let name: Vec<u16> = user.encode_utf16().chain(Some(0)).collect();
    let (mut sid, mut domain) = (Vec::<u8>::new(), Vec::<u16>::new());
    loop {
        let (mut sid_bytes, mut domain_chars, mut kind) =
            (sid.len() as u32, domain.len() as u32, 0);
        // SAFETY: the name is NUL-terminated and each length is its buffer's size.
        let found = unsafe {
            LookupAccountNameW(
                std::ptr::null(),
                name.as_ptr(),
                sid.as_mut_ptr().cast(),
                &mut sid_bytes,
                domain.as_mut_ptr(),
                &mut domain_chars,
                &mut kind,
            )
        };
        if found != 0 {
            break;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
        {
            return None;
        }
        sid.resize(sid.len().max(sid_bytes as usize), 0);
        domain.resize(domain.len().max(domain_chars as usize), 0);
    }

    let mut text = std::ptr::null_mut();
    // SAFETY: `sid` holds the SID just looked up; `text` is freed below.
    if unsafe { ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut text) } == 0 {
        return None;
    }
    // SAFETY: the conversion returned a NUL-terminated string, read before it is freed.
    let sid_text = unsafe {
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        sid_text
    };

    let path = system::shell_env::machine_registry_string(
        &format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid_text}"),
        "ProfileImagePath",
    )
    .or_else(|| std::env::var_os("SystemRoot"))?;
    (!path.is_empty()).then(|| path.into())
}

pub(super) async fn ssh_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| {
        let mut hosts = list_ssh_hosts();
        let settings = crate::config::ssh_settings()?;
        for host in &mut hosts {
            let options = host
                .get("host")
                .and_then(Value::as_str)
                .and_then(|host| settings.hosts.get(host))
                .cloned()
                .unwrap_or_default();
            host["container"] = json!(options.container);
            host["remoteRoot"] = json!(options.remote_root);
            host["keepRemoteRuns"] = json!(options.keep_remote_runs);
            host["masterRunning"] = json!(host["host"].as_str().map(master_running));
        }
        let tests: HashMap<String, SshHostTest> = Store::open()
            .and_then(|s| s.host_tests())
            .unwrap_or_else(|e| {
                eprintln!("orx up: could not load ssh test history: {e}");
                Vec::new()
            })
            .into_iter()
            .map(|t| (t.host.clone(), t))
            .collect();
        for h in &mut hosts {
            let Some(t) = h
                .get("host")
                .and_then(Value::as_str)
                .and_then(|a| tests.get(a))
            else {
                continue;
            };
            h["lastTest"] = json!(t);
        }
        Ok(Json(
            json!({ "hosts": hosts, "defaultHost": settings.default_host }),
        ))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("ssh task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SaveSshSettingsReq {
    host: String,
    container: Option<String>,
    remote_root: Option<String>,
    keep_remote_runs: Option<bool>,
}

pub(super) async fn save_ssh_settings(Json(req): Json<SaveSshSettingsReq>) -> ApiResult {
    let host = req.host.trim().to_string();
    require_configured_ssh_host(&host).await?;
    blocking_api(move || {
        let saved = crate::config::ssh_settings()?
            .hosts
            .get(&host)
            .cloned()
            .unwrap_or_default();
        let options = system::settings::SshHostSettings {
            container: req.container,
            remote_root: match req.remote_root {
                Some(root) => Some(root.trim().to_string()).filter(|root| !root.is_empty()),
                None => saved.remote_root,
            },
            keep_remote_runs: req.keep_remote_runs.unwrap_or(saved.keep_remote_runs),
            ..Default::default()
        };
        system::settings::validate_host_options(&options).map_err(bad_request)?;
        crate::config::set_ssh_host(host, options)?;
        Ok(Json(json!({"ok": true})))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct SaveSshDefaultReq {
    host: Option<String>,
}

pub(super) async fn save_ssh_default(Json(req): Json<SaveSshDefaultReq>) -> ApiResult {
    let host = req.host.map(|host| host.trim().to_string());
    if let Some(host) = &host {
        require_configured_ssh_host(host).await?;
    }
    blocking_api(move || {
        crate::config::set_ssh_default(host)?;
        Ok(Json(json!({"ok": true})))
    })
    .await
}

pub(super) fn ssh_config_path() -> Result<std::path::PathBuf> {
    Ok(system::config::home_dir()
        .ok_or_else(|| anyhow!("no home directory"))?
        .join(".ssh")
        .join("config"))
}

pub(super) async fn ssh_config() -> ApiResult {
    blocking_api(move || {
        let path = ssh_config_path()?;
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(ApiError::from(anyhow!(
                    "could not read SSH config: {error}"
                )))
            }
        };
        Ok(Json(json!({ "path": "~/.ssh/config", "content": content })))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveSshConfigReq {
    content: String,
    previous_content: String,
}

pub(super) async fn save_ssh_config(Json(req): Json<SaveSshConfigReq>) -> ApiResult {
    blocking_api(move || {
        if req.content.len() as u64 > FILE_WRITE_LIMIT {
            return Err(bad_request("SSH config is too large to save"));
        }
        let path = ssh_config_path()?;
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("SSH config has no parent"))?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent).map_err(anyhow::Error::from)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(parent.join(".orx-config.lock"))
            .map_err(anyhow::Error::from)?;
        let mut lock = fd_lock::RwLock::new(file);
        let _guard = lock.write().map_err(anyhow::Error::from)?;
        let current = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(ApiError::from(anyhow!(
                    "could not read SSH config: {error}"
                )))
            }
        };
        if current != req.previous_content {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "SSH config changed on disk. Reload it before saving.".into(),
            ));
        }

        system::atomic_write_with_mode(&path, req.content.as_bytes(), Some(0o600))
            .map_err(|error| ApiError::from(anyhow!("could not save SSH config: {error}")))?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct SshPreflightReq {
    pub(super) host: String,
    pub(super) container: Option<String>,
}

pub(super) async fn ssh_master_status(Query(req): Query<SshPreflightReq>) -> ApiResult {
    let host = req.host.trim();
    if host.is_empty() {
        return Err(bad_request("host is required"));
    }
    Ok(Json(json!({ "running": master_running(host) })))
}

fn master_running(host: &str) -> bool {
    super::api_v2::host_states(host).is_ok_and(|states| {
        states
            .iter()
            .any(|(_, state)| state.status == remote::transport::Status::Live)
    })
}

pub(super) async fn ssh_preflight(Json(req): Json<SshPreflightReq>) -> ApiResult {
    let host = req.host.trim().to_string();
    if host.is_empty() {
        return Err(bad_request("host is required"));
    }
    if let Err(error) = require_configured_ssh_host(&host).await {
        require_saved_remote(&host).await.map_err(|_| error)?;
    }
    if let Some(reference) = &req.container {
        system::settings::validate_container_reference(reference).map_err(bad_request)?;
    }
    let test = run_ssh_host_preflight(host.clone()).await;
    let container = if let Some(reference) = req.container {
        let result = match super::api_v2::host_target(&host, false) {
            Ok(target) => remote::ssh::resolve_container(&target, &reference).await,
            Err(error) => Err(error),
        };
        Some(
            json!({"reference": reference, "ready": result.is_ok(), "error": result.err().map(|error| error.to_string())}),
        )
    } else {
        None
    };
    let mut result =
        serde_json::to_value(test).map_err(|error| ApiError::from(anyhow!("{error}")))?;
    result["container"] = json!(container);
    Ok(Json(result))
}

#[derive(Deserialize)]
pub(super) struct AddSshHostReq {
    command: String,
}

fn add_saved_host(list: remote::ssh::hosts::List, command: &str) -> ApiResult {
    let block = remote::ssh::hosts::parse(command).map_err(bad_request)?;
    remote::ssh::hosts::add(list, &block)?
        .map_err(|message| ApiError(StatusCode::CONFLICT, message))?;
    Ok(Json(json!({ "host": block.host })))
}

fn remove_saved_host(list: remote::ssh::hosts::List, host: &str) -> ApiResult {
    if !remote::ssh::hosts::remove(list, host)? {
        return Err(not_found(host));
    }
    let known = list_ssh_hosts()
        .into_iter()
        .chain(list_remote_hosts())
        .any(|entry| entry.get("host").and_then(Value::as_str) == Some(host));
    if !known {
        if let Err(error) = system::keychain::save(host, &Default::default()) {
            eprintln!("orx up: {error:#}");
        }
    }
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn add_compute_host(Json(req): Json<AddSshHostReq>) -> ApiResult {
    blocking_api(move || add_saved_host(remote::ssh::hosts::List::Compute, &req.command)).await
}

pub(super) async fn remove_compute_host(Path(host): Path<String>) -> ApiResult {
    blocking_api(move || remove_saved_host(remote::ssh::hosts::List::Compute, &host)).await
}

pub(super) async fn remote_hosts() -> ApiResult {
    blocking_api(|| Ok(Json(json!({ "hosts": list_remote_hosts() })))).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AddRemoteHostReq {
    command: String,
    keep_matched: bool,
}

pub(super) async fn add_remote_host(Json(req): Json<AddRemoteHostReq>) -> ApiResult {
    blocking_api(move || {
        let added = add_saved_host(remote::ssh::hosts::List::Remotes, &req.command)?;
        if let Some(host) = added.get("host").and_then(Value::as_str) {
            remote::gateway::set_keeps_matched(host, req.keep_matched)?;
        }
        Ok(added)
    })
    .await
}

pub(super) async fn update_remote_host(
    State(state): State<AppState>,
    Path(host): Path<String>,
    Json(req): Json<AddSshHostReq>,
) -> ApiResult {
    let existing = host.clone();
    let command = req.command;
    let (next_host, changed) =
        tokio::task::spawn_blocking(move || -> Result<(String, bool), ApiError> {
            let block = remote::ssh::hosts::parse(&command).map_err(bad_request)?;
            match remote::ssh::hosts::update(remote::ssh::hosts::List::Remotes, &existing, &block)?
            {
                remote::ssh::hosts::UpdateOutcome::Updated { changed } => {
                    if changed && block.host != existing {
                        let keep = system::settings::load_settings()
                            .is_some_and(|settings| settings.matched_remotes.contains(&existing));
                        remote::gateway::set_keeps_matched(&existing, false)?;
                        remote::gateway::set_keeps_matched(&block.host, keep)?;
                        let known =
                            list_ssh_hosts()
                                .into_iter()
                                .chain(list_remote_hosts())
                                .any(|entry| {
                                    entry.get("host").and_then(Value::as_str) == Some(&existing)
                                });
                        if !known {
                            if let Err(error) =
                                system::keychain::save(&existing, &Default::default())
                            {
                                eprintln!("orx up: {error:#}");
                            }
                        }
                    }
                    Ok((block.host, changed))
                }
                remote::ssh::hosts::UpdateOutcome::NotFound => Err(not_found(&existing)),
                remote::ssh::hosts::UpdateOutcome::Conflict(message) => {
                    Err(ApiError(StatusCode::CONFLICT, message))
                }
            }
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("ssh host update task failed: {error}")))??;
    if changed {
        state.remote_sessions.forget(&host).await?;
    }
    Ok(Json(json!({ "host": next_host, "changed": changed })))
}

pub(super) async fn remove_remote_host(
    State(state): State<AppState>,
    Path(host): Path<String>,
) -> ApiResult {
    let saved = host.clone();
    let removed = blocking_api(move || {
        let removed = remove_saved_host(remote::ssh::hosts::List::Remotes, &saved)?;
        remote::gateway::set_keeps_matched(&saved, false)?;
        Ok(removed)
    })
    .await?;
    state.remote_sessions.forget(&host).await?;
    Ok(removed)
}

pub(super) async fn require_saved_remote(host: &str) -> Result<(), ApiError> {
    let host = host.to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        list_remote_hosts()
            .iter()
            .any(|candidate| candidate.get("host").and_then(Value::as_str) == Some(&host))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("ssh task failed: {e}")))?;
    if saved {
        Ok(())
    } else {
        Err(bad_request("Add this host in Connect to remote first."))
    }
}

pub(super) async fn require_configured_ssh_host(host: &str) -> Result<(), ApiError> {
    let hosts = tokio::task::spawn_blocking(list_ssh_hosts)
        .await
        .map_err(|e| ApiError::from(anyhow!("ssh task failed: {e}")))?;
    if hosts
        .iter()
        .any(|candidate| candidate.get("host").and_then(Value::as_str) == Some(host))
    {
        Ok(())
    } else {
        Err(bad_request(
            "Add this host under Compute, or choose one from ~/.ssh/config.",
        ))
    }
}

pub(super) async fn run_ssh_host_preflight(host: String) -> SshHostTest {
    let test = probe_ssh_host_preflight(host).await;
    record_ssh_host_test(&test).await;
    test
}

pub(super) async fn probe_ssh_host_preflight(host: String) -> SshHostTest {
    let p = match super::api_v2::host_target(&host, false) {
        Ok(target) => remote::ssh::preflight(&target).await,
        Err(error) => remote::ssh::SshPreflight {
            reachable: false,
            tools_found: false,
            missing_tools: Vec::new(),
            error: Some(error.to_string()),
        },
    };
    SshHostTest {
        host,
        reachable: p.reachable,
        tools_found: p.tools_found,
        missing_tools: p.missing_tools,
        error: p.error,
        tested_at: now_ms(),
    }
}

pub(super) async fn record_ssh_host_test(test: &SshHostTest) {
    let record = test.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || Store::open()?.save_host_test(&record))
        .await
        .map_err(|e| anyhow!("ssh task failed: {e}"))
        .and_then(|r| r)
    {
        eprintln!("orx up: could not record ssh test for {}: {e}", test.host);
    }
}

use crate::jobs::slurm;

pub(super) fn slurm_settings_json() -> Value {
    let settings = slurm::load_settings().ok().flatten().unwrap_or_default();
    json!({
        "host": settings.host,
        "partition": settings.partition,
        "account": settings.account,
        "qos": settings.qos,
        "timeLimit": settings.time_limit,
        "cpusPerTask": settings.cpus_per_task,
        "mem": settings.mem,
        "remoteRoot": settings.remote_root,
        "keepRemoteRuns": settings.keep_remote_runs,
        "sbatchArgs": settings.sbatch_args,
        "requestOneTask": settings.request_one_task != Some(false),
        "hosts": list_ssh_hosts(),
    })
}

pub(super) async fn slurm_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(slurm_settings_json())))
        .await
        .map_err(|e| ApiError::from(anyhow!("slurm task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetSlurmSettingsReq {
    host: Option<String>,
    partition: Option<String>,
    account: Option<String>,
    qos: Option<String>,
    time_limit: Option<String>,
    cpus_per_task: Option<u32>,
    mem: Option<String>,
    remote_root: Option<String>,
    keep_remote_runs: Option<bool>,
    sbatch_args: Option<Vec<String>>,
    request_one_task: Option<bool>,
}

#[derive(Debug)]
pub(super) enum SlurmSaveError {
    Fields(BTreeMap<&'static str, Vec<String>>),
    Api(ApiError),
}

fn joined(fields: &BTreeMap<&'static str, Vec<String>>) -> String {
    fields
        .values()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

impl From<SlurmSaveError> for ApiError {
    fn from(error: SlurmSaveError) -> Self {
        match error {
            SlurmSaveError::Fields(fields) => bad_request(joined(&fields)),
            SlurmSaveError::Api(error) => error,
        }
    }
}

impl From<system::error::Error> for SlurmSaveError {
    fn from(error: system::error::Error) -> Self {
        Self::Api(error.into())
    }
}

impl IntoResponse for SlurmSaveError {
    fn into_response(self) -> Response {
        super::command::error_response(self.status(), self.detail())
    }
}

impl super::command::ErrorBody for SlurmSaveError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Fields(_) => StatusCode::BAD_REQUEST,
            Self::Api(error) => error.status(),
        }
    }

    fn detail(self) -> super::command::ErrorDetail {
        match self {
            Self::Fields(fields) => super::command::ErrorDetail::Fields {
                error: joined(&fields),
                fields,
            },
            Self::Api(error) => error.detail(),
        }
    }
}

pub(super) async fn set_slurm_settings(
    Json(req): Json<SetSlurmSettingsReq>,
) -> std::result::Result<Json<Value>, SlurmSaveError> {
    tokio::task::spawn_blocking(move || {
        let mut settings = slurm::load_settings()?.unwrap_or_default();
        let mut errors: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
        let mut reject = |field, error: system::error::Error| {
            errors.entry(field).or_default().push(error.to_string())
        };
        let norm = |v: String| Some(v.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(h) = req.host {
            settings.host = norm(h);
        }
        if let Some(p) = req.partition {
            settings.partition = norm(p);
        }
        if let Some(a) = req.account {
            settings.account = norm(a);
        }
        if let Some(q) = req.qos {
            settings.qos = norm(q);
            if let Some(Err(error)) = settings
                .qos
                .as_deref()
                .map(|q| slurm::parse_value("QoS", q))
            {
                reject("qos", error);
            }
        }
        if let Some(t) = req.time_limit {
            settings.time_limit = norm(t);
            let parsed = settings
                .time_limit
                .as_deref()
                .map(crate::jobs::huggingface::parse_timeout);
            if let Some(Err(error)) = parsed {
                reject("timeLimit", error);
            }
        }
        if let Some(c) = req.cpus_per_task {
            settings.cpus_per_task = Some(c).filter(|c| *c > 0);
        }
        if let Some(m) = req.mem {
            settings.mem = match norm(m).map(|m| slurm::parse_mem(&m)).transpose() {
                Ok(mem) => mem,
                Err(error) => {
                    reject("mem", error);
                    None
                }
            };
        }
        if let Some(root) = req.remote_root {
            settings.remote_root = norm(root);
            if let Some(Err(error)) = settings
                .remote_root
                .as_deref()
                .map(system::settings::validate_remote_root)
            {
                reject("remoteRoot", error);
            }
        }
        if let Some(keep) = req.keep_remote_runs {
            settings.keep_remote_runs = keep;
        }
        if let Some(one_task) = req.request_one_task {
            settings.request_one_task = (!one_task).then_some(false);
        }
        if let Some(args) = req.sbatch_args {
            settings.sbatch_args = args
                .iter()
                .filter(|arg| !arg.trim().is_empty())
                .filter_map(|arg| {
                    slurm::parse_sbatch_arg(arg)
                        .map_err(|e| reject("sbatchArgs", e))
                        .ok()
                })
                .collect();
        }

        let written = [
            (
                "ntasks",
                settings.request_one_task != Some(false),
                "Request one task",
            ),
            ("time", settings.time_limit.is_some(), "Time limit"),
            ("partition", settings.partition.is_some(), "Partition"),
            ("account", settings.account.is_some(), "Account"),
            ("qos", settings.qos.is_some(), "QoS"),
            (
                "cpus-per-task",
                settings.cpus_per_task.is_some(),
                "CPUs per job",
            ),
            ("mem", settings.mem.is_some(), "Memory"),
        ];
        let written_lines = written
            .iter()
            .filter(|(_, set, _)| *set)
            .map(|(line, ..)| *line);
        for arg in &settings.sbatch_args {
            let Some(line) = slurm::repeated_line(arg, written_lines.clone()) else {
                continue;
            };
            let (.., field) = written.iter().find(|(name, ..)| *name == line).unwrap();
            let fix = if line == "ntasks" {
                format!(
                    "which OpenResearch sets to 1 while {field} is on. Turn it off to use your own"
                )
            } else {
                format!("which {field} already sets. Remove that line or clear {field}")
            };
            reject("sbatchArgs", anyhow!("{arg} sets --{line}, {fix}."));
        }

        if !errors.is_empty() {
            return Err(SlurmSaveError::Fields(errors));
        }
        slurm::save_settings(&settings)?;
        Ok(Json(slurm_settings_json()))
    })
    .await
    .map_err(|e| SlurmSaveError::from(anyhow!("slurm task failed: {e}")))?
}

#[derive(Deserialize)]
pub(super) struct SlurmPreflightReq {
    host: String,
}

pub(super) async fn slurm_preflight(Json(req): Json<SlurmPreflightReq>) -> ApiResult {
    let host = req.host.trim().to_string();
    if host.is_empty() {
        return Err(bad_request("host is required"));
    }
    let target = super::api_v2::host_target(&host, true).map_err(bad_request)?;
    Ok(Json(slurm_preflight_value(
        &slurm::preflight(&target).await,
    )))
}

pub(super) fn slurm_preflight_value(p: &slurm::SlurmPreflight) -> Value {
    json!({
        "reachable": p.reachable,
        "slurmFound": p.slurm_found,
        "toolsFound": p.tools_found,
        "partitions": p.partitions,
        "error": p.error,
    })
}

use crate::jobs::ray;

pub(super) fn ray_settings_json() -> Value {
    let settings = ray::load_settings().ok().flatten().unwrap_or_default();
    let (resolved, source) = ray::resolve_address_with_source();
    let source_label = match source {
        ray::AddressSource::Settings => "settings",
        ray::AddressSource::AstroaiEnv => "ASTROAI_RAY_JOBS_ADDRESS",
        ray::AddressSource::RayEnv => "RAY_DASHBOARD_URL",
        ray::AddressSource::Default => "default",
    };
    json!({
        "address": settings.address,
        "resolvedAddress": resolved,
        "source": source_label,
    })
}

pub(super) async fn ray_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(ray_settings_json())))
        .await
        .map_err(|e| ApiError::from(anyhow!("ray task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetRaySettingsReq {
    address: Option<String>,
}

pub(super) async fn set_ray_settings(Json(req): Json<SetRaySettingsReq>) -> ApiResult {
    tokio::task::spawn_blocking(move || {
        let mut settings = ray::load_settings()?.unwrap_or_default();
        if let Some(a) = req.address {
            let a = Some(a.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(a) = &a {
                let url = reqwest::Url::parse(a)
                    .map_err(|e| bad_request(anyhow!("Invalid Jobs URL {a:?}: {e}")))?;
                if !matches!(url.scheme(), "http" | "https") {
                    return Err(bad_request(anyhow!(
                        "The Jobs URL must be http(s), e.g. http://127.0.0.1:8265 (got {a:?})."
                    )));
                }
            }
            settings.address = a;
        }
        ray::save_settings(&settings)?;
        Ok(Json(ray_settings_json()))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("ray task failed: {e}")))?
}

#[derive(Deserialize)]
pub(super) struct RayPreflightReq {
    address: Option<String>,
}

pub(super) async fn ray_preflight(Json(req): Json<RayPreflightReq>) -> ApiResult {
    let address = ray::resolve_address(req.address.as_deref());
    match ray::preflight(&address).await {
        Ok(ray_version) => Ok(Json(json!({
            "reachable": true,
            "address": address,
            "rayVersion": ray_version,
            "error": null,
        }))),
        Err(e) => Ok(Json(json!({
            "reachable": false,
            "address": address,
            "rayVersion": null,
            "error": e.to_string(),
        }))),
    }
}

pub(super) struct TrackioProjectRuns;
pub(super) struct TrackioRunMetrics;
pub(super) struct TrackioMetrics;
pub(super) struct TrackioPreflight;

impl command::Command for TrackioProjectRuns {
    const NAME: &'static str = "trackio.projectRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/trackio/projects/{id}/runs";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = crate::local::trackio::ProjectRuns;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<crate::local::trackio::ProjectRuns, ApiError> {
        let project = {
            let store = Store::open()?;
            let project = crate::local::resolve::resolve_project(&store, &id)?;
            crate::local::trackio::project_for(&store, project)?
        };
        let mut runs = crate::local::trackio::project_runs(&cx.state.trackio, project)
            .await
            .map_err(|error| ApiError(StatusCode::BAD_GATEWAY, error))?;
        if cx.state.remote_instance_id.is_some()
            && runs
                .dashboard_url
                .as_deref()
                .is_some_and(crate::local::trackio::is_local_only)
        {
            runs.dashboard_url = None;
        }
        Ok(runs)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct TrackioRunPath {
    id: String,
    run: String,
}

impl command::Command for TrackioRunMetrics {
    const NAME: &'static str = "trackio.runMetrics";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/trackio/projects/{id}/runs/{run}/metrics";
    type Path = TrackioRunPath;
    type Input = ();
    type Output = crate::local::trackio::RunMetrics;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        TrackioRunPath { id, run }: TrackioRunPath,
        (): (),
    ) -> std::result::Result<crate::local::trackio::RunMetrics, ApiError> {
        let project = {
            let store = Store::open()?;
            let project = crate::local::resolve::resolve_project(&store, &id)?;
            crate::local::trackio::project_for(&store, project)?
        };
        Ok(crate::local::trackio::run_metrics(&cx.state.trackio, &project, run, &[], 48).await)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct MetricsRequest {
    runs: Vec<String>,
    metrics: Vec<String>,
    points: usize,
}

impl command::Command for TrackioMetrics {
    const NAME: &'static str = "trackio.metrics";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/trackio/metrics";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = MetricsRequest;
    type Output = crate::commands::metrics::Answer;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        request: MetricsRequest,
    ) -> std::result::Result<crate::commands::metrics::Answer, ApiError> {
        let state = cx.state;
        let MetricsRequest {
            runs: ids,
            metrics,
            points,
        } = request;
        let trackers = blocking_api(move || {
            let store = Store::open()?;
            let mut trackers = Vec::new();
            for id in &ids {
                let run = crate::local::resolve::resolve_run(&store, id)?;
                let project = crate::local::resolve::resolve_project(&store, &run.project_id)?;
                trackers.push((run.id, crate::local::trackio::project_for(&store, project)?));
            }
            Ok(trackers)
        })
        .await?;
        let mut runs = Vec::new();
        for (run, tracker) in trackers {
            let report =
                crate::local::trackio::run_metrics(&state.trackio, &tracker, run, &metrics, points)
                    .await;
            runs.push(crate::commands::metrics::RunReport {
                report,
                target: tracker.target,
            });
        }
        Ok(crate::commands::metrics::Answer { runs })
    }
}

impl command::Command for TrackioPreflight {
    const NAME: &'static str = "trackio.preflight";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/trackio/preflight";
    type Path = ();
    type Input = ();
    type Output = crate::local::trackio::Preflight;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<crate::local::trackio::Preflight, ApiError> {
        crate::local::trackio::check().await.map_err(bad_request)
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum SshReadiness {
    Ready,
    NoUsableKey,
    Unverified { reason: String },
}

pub(super) async fn openresearch_ssh_readiness() -> SshReadiness {
    use crate::local::ssh_identity::KeyStatus;
    let Ok(Some(creds)) = account::credentials::load_credentials().await else {
        return SshReadiness::NoUsableKey;
    };
    match crate::local::ssh_identity::check(&creds).await {
        KeyStatus::Matched { .. } => SshReadiness::Ready,
        KeyStatus::NoLocalMatch { .. } | KeyStatus::NoneRegistered { .. } => {
            SshReadiness::NoUsableKey
        }
        KeyStatus::Unknown { reason } => SshReadiness::Unverified { reason },
    }
}

pub(super) fn openresearch_summary(logged_in: bool, ssh: &SshReadiness) -> String {
    if !logged_in {
        return "Not signed in — run orx login".to_string();
    }
    match ssh {
        SshReadiness::Ready => "Signed in — ephemeral boxes billed to your org".to_string(),
        SshReadiness::NoUsableKey => "Signed in — add this computer's SSH key".to_string(),
        SshReadiness::Unverified { reason } => {
            format!("Signed in — couldn't check your SSH key ({reason})")
        }
    }
}

pub(super) fn compute_settings_json(ssh: SshReadiness) -> Value {
    let default = crate::config::compute_default();
    let (default_backend, default_flavor) = match &default {
        Some((b, f)) => (Some(b.as_str()), f.as_deref()),
        None => (None, None),
    };

    let hf = crate::jobs::huggingface::resolve_token_with_source().ok();
    let tinker = crate::jobs::tinker::resolve_api_key_with_source().ok();
    let modal_source = crate::jobs::modal::token_source();
    let vercel_source = crate::jobs::vercel::token_source();
    let k8s_settings = k8s::load_settings().ok().flatten();
    let ssh_hosts = list_ssh_hosts().len();
    let slurm_settings = crate::jobs::slurm::load_settings().ok().flatten();
    let slurm_host = slurm_settings.as_ref().and_then(|s| s.host.clone());
    let (ray_resolved, ray_source) = crate::jobs::ray::resolve_address_with_source();
    let ray_configured = !matches!(ray_source, crate::jobs::ray::AddressSource::Default);
    let ray_source_label = match ray_source {
        crate::jobs::ray::AddressSource::Settings => "Saved address",
        crate::jobs::ray::AddressSource::AstroaiEnv => "ASTROAI_RAY_JOBS_ADDRESS",
        crate::jobs::ray::AddressSource::RayEnv => "RAY_DASHBOARD_URL",
        crate::jobs::ray::AddressSource::Default => "Default localhost:8265",
    };
    let or_logged_in = account::credentials::credentials_present().unwrap_or(false);

    let source_label = |s: &crate::jobs::huggingface::TokenSource| match s {
        crate::jobs::huggingface::TokenSource::Env => "HF_TOKEN env var",
        crate::jobs::huggingface::TokenSource::OpenresearchEnv => "Token from Environment tab",
        crate::jobs::huggingface::TokenSource::HfCache => "Token from ~/.cache/huggingface/token",
    };
    let mut targets = json!([
        {
            "id": "local",
            "configured": true,
            "summary": "Runs as a detached process on this machine",
        },
        {
            "id": "ssh",
            "configured": ssh_hosts > 0,
            "summary": match ssh_hosts {
                0 => "No hosts in ~/.ssh/config".to_string(),
                1 => "1 host in ~/.ssh/config".to_string(),
                n => format!("{n} hosts in ~/.ssh/config"),
            },
        },
        {
            "id": "tinker",
            "configured": tinker.is_some(),
            "fromEnvironmentTab": matches!(tinker.as_ref().map(|(_, source)| source), Some(crate::jobs::tinker::ApiKeySource::OpenresearchEnv)),
            "summary": match tinker.map(|(_, source)| source) {
                Some(crate::jobs::tinker::ApiKeySource::Env) => "TINKER_API_KEY env var",
                Some(crate::jobs::tinker::ApiKeySource::OpenresearchEnv) => "Key from Environment tab",
                None => "No API key",
            },
        },
        {
            "id": "hf",
            "configured": hf.is_some(),
            "fromEnvironmentTab": matches!(hf.as_ref().map(|(_, source)| source), Some(crate::jobs::huggingface::TokenSource::OpenresearchEnv)),
            "summary": hf.as_ref().map_or_else(
                || "No token".to_string(),
                |(_, s)| source_label(s).to_string(),
            ),
        },
        {
            "id": "modal",
            "configured": modal_source.is_some(),
            "fromEnvironmentTab": modal_source == Some("syncedEnv"),
            "summary": match modal_source {
                Some("env") => "MODAL_TOKEN_ID + MODAL_TOKEN_SECRET env vars",
                Some("syncedEnv") => "Token from Environment tab",
                Some("modalToml") => "Token from ~/.modal.toml",
                _ => "No token",
            },
        },
        {
            "id": "k8s",
            "configured": k8s_settings.is_some(),
            "summary": k8s_settings.as_ref().map_or_else(
                || "No context selected".to_string(),
                |s| format!(
                    "Context {} / namespace {}",
                    s.context.as_deref().unwrap_or("(kubectl default)"),
                    s.namespace,
                ),
            ),
        },
        {
            "id": "slurm",
            "configured": slurm_host.is_some(),
            "summary": slurm_host.as_ref().map_or_else(
                || "No login node configured".to_string(),
                |h| match slurm_settings.as_ref().and_then(|s| s.partition.as_deref()) {
                    Some(partition) => format!("Login node {h} / partition {partition}"),
                    None => format!("Login node {h}"),
                },
            ),
        },
        {
            "id": "ray",
            "configured": ray_configured,
            "summary": if ray_configured {
                format!("{ray_source_label} ({ray_resolved})")
            } else {
                ray_source_label.to_string()
            },
        },
        {
            "id": "vercel",
            "configured": vercel_source.is_some(),
            "fromEnvironmentTab": vercel_source == Some("syncedEnv"),
            "summary": match vercel_source {
                Some("env") => "VERCEL_* env vars",
                Some("syncedEnv") => "Token from Environment tab",
                _ => "No token",
            },
        },
        {
            "id": "openresearch",
            "configured": or_logged_in && ssh == SshReadiness::Ready,
            "unverified": or_logged_in && matches!(ssh, SshReadiness::Unverified { .. }),
            "signedIn": or_logged_in,
            "summary": openresearch_summary(or_logged_in, &ssh),
        },
    ]);
    if let Some(targets) = targets.as_array_mut() {
        for target in targets {
            if let Some(target) = target.as_object_mut() {
                target.insert("enabled".to_string(), Value::Bool(true));
                target.insert("disabledReason".to_string(), Value::Null);
            }
        }
    }
    json!({
        "defaultBackend": default_backend.unwrap_or("local"),
        "defaultFlavor": default_flavor,
        "configuredDefaultBackend": default_backend,
        "configuredDefaultFlavor": default_flavor,
        "targets": targets,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ComputeSettingsQuery {
    project_id: Option<String>,
}

fn requested_project(
    caller: &caller::Caller,
    id: Option<&str>,
) -> std::result::Result<Option<(Store, store::LocalProject)>, ApiError> {
    let Some(id) = id else {
        return Ok(None);
    };
    let store = Store::open()?;
    let project = if id == crate::local::resolve::CURRENT_PROJECT {
        crate::local::resolve::current_project(&store, caller)?
    } else {
        Some(crate::local::resolve::resolve_project(&store, id)?)
    };
    Ok(project.map(|project| (store, project)))
}

fn with_project(payload: &mut Value, store: &Store, project: &store::LocalProject) -> Result<()> {
    let own = store.project_settings(&project.id)?;
    payload["projectDefault"] = json!(own.compute);
    payload["projectSlurm"] = json!(own.slurm);
    payload["projectK8sNamespace"] = json!(own.k8s_namespace);
    payload["project"] = json!({"id": project.id, "name": project.name});
    Ok(())
}

pub(super) async fn compute_settings(
    caller: caller::Caller,
    Query(query): Query<ComputeSettingsQuery>,
) -> ApiResult {
    let ssh = openresearch_ssh_readiness().await;
    blocking_api(move || {
        let mut payload = compute_settings_json(ssh);
        if let Some((store, project)) = requested_project(&caller, query.project_id.as_deref())? {
            with_project(&mut payload, &store, &project)?;
        }
        Ok(Json(payload))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetComputeDefaultReq {
    backend: Option<String>,
    flavor: Option<String>,
    project_id: Option<String>,
}

pub(super) async fn set_compute_default(
    caller: caller::Caller,
    Json(req): Json<SetComputeDefaultReq>,
) -> ApiResult {
    let backend = req
        .backend
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    let flavor = req
        .flavor
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty());
    if let Some(b) = &backend {
        local::validate_compute_default(b, flavor.as_deref()).map_err(bad_request)?;
    }
    let ssh = openresearch_ssh_readiness().await;
    blocking_api(move || {
        let Some((store, project)) = requested_project(&caller, req.project_id.as_deref())? else {
            crate::config::set_compute_default(backend, flavor)?;
            return Ok(Json(compute_settings_json(ssh)));
        };
        let target = backend.map(|backend| store::ComputeDefault { backend, flavor });
        store.update_project_settings(&project.id, |settings| settings.compute = target)?;
        let mut payload = compute_settings_json(ssh);
        with_project(&mut payload, &store, &project)?;
        Ok(Json(payload))
    })
    .await
}

pub(super) async fn local_machine_settings() -> ApiResult {
    let hw = tokio::task::spawn_blocking(crate::jobs::localbox::hardware_info)
        .await
        .map_err(|e| ApiError::from(anyhow!("hardware probe task failed: {e}")))?;
    Ok(Json(json!(hw)))
}

pub(super) async fn openresearch_settings() -> ApiResult {
    let Some(creds) = account::credentials::load_credentials().await? else {
        return Ok(Json(json!({
            "loggedIn": false,
            "apiUrl": null,
            "orgs": [],
            "organizations": null,
            "sshKeyStatus": "unknown",
            "error": null,
        })));
    };
    let mut error: Option<String> = None;
    let orgs = match account::openresearch::list_orgs(&creds).await {
        Ok(o) => Some(o.orgs),
        Err(e) => {
            error = Some(e.to_string());
            None
        }
    };
    use crate::local::ssh_identity::{preferred_local, tilde, KeyStatus};
    let mut ssh_key_path: Option<String> = None;
    let mut note_key = |local: &[crate::local::ssh_identity::LocalKey]| {
        ssh_key_path = preferred_local(local)
            .and_then(|k| k.path.as_deref())
            .map(tilde);
    };
    let ssh_key_status = match crate::local::ssh_identity::check(&creds).await {
        KeyStatus::Matched { .. } => "matched",
        KeyStatus::NoLocalMatch { local, .. } => {
            note_key(&local);
            "no_local_match"
        }
        KeyStatus::NoneRegistered { local } => {
            note_key(&local);
            "none_registered"
        }
        KeyStatus::Unknown { reason } => {
            error.get_or_insert(reason);
            "unknown"
        }
    };
    let ssh_key_to_add = match ssh_key_status {
        "no_local_match" | "none_registered" => json!({
            "path": crate::commands::ssh_key::DEFAULT_KEY,
            "fingerprint": crate::commands::ssh_key::default_key_fingerprint().await,
        }),
        _ => Value::Null,
    };
    let org_names = orgs
        .as_ref()
        .map(|orgs| orgs.iter().map(|org| &org.name).collect::<Vec<_>>())
        .unwrap_or_default();
    Ok(Json(json!({
        "loggedIn": true,
        "apiUrl": creds.api_url,
        "orgs": org_names,
        "organizations": orgs,
        "sshKeyStatus": ssh_key_status,
        "sshKeyPath": ssh_key_path,
        "sshKeyToAdd": ssh_key_to_add,
        "error": error,
    })))
}

pub(super) async fn add_openresearch_ssh_key() -> ApiResult {
    let creds = account::credentials::load_credentials()
        .await?
        .ok_or_else(|| bad_request("Sign in to OpenResearch first."))?;
    crate::commands::ssh_key::ensure_default_registered(&creds).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum OpenResearchAccount {
    #[serde(rename_all = "camelCase")]
    Session {
        logged_in: bool,
        api_url: Option<String>,
        user: Option<account::openresearch::CurrentUser>,
    },
    Failure {
        failure: AccountFailure,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountFailure {
    kind: AccountFailureKind,
    api_url: String,
    status: Option<u16>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AccountFailureKind {
    Offline,
    Server,
}

pub(crate) async fn openresearch_account() -> std::result::Result<OpenResearchAccount, ApiError> {
    let signed_out = OpenResearchAccount::Session {
        logged_in: false,
        api_url: None,
        user: None,
    };
    let Some(creds) = account::credentials::load_credentials().await? else {
        return Ok(signed_out);
    };
    match account::openresearch::current_user(&creds).await {
        Ok(response) => Ok(OpenResearchAccount::Session {
            logged_in: true,
            api_url: Some(creds.api_url),
            user: Some(response.user),
        }),
        Err(error) if error.is::<account::openresearch::Unauthorized>() => Ok(signed_out),
        Err(error) => {
            let kind = if error.is::<account::openresearch::ApiTransportError>() {
                AccountFailureKind::Offline
            } else {
                AccountFailureKind::Server
            };
            let status = error
                .downcast_ref::<account::openresearch::ApiResponseError>()
                .map(|e| e.0);
            Ok(OpenResearchAccount::Failure {
                failure: AccountFailure {
                    kind,
                    api_url: creds.api_url,
                    status,
                },
            })
        }
    }
}

pub(super) struct GetOpenResearchAccount;

impl command::Command for GetOpenResearchAccount {
    const NAME: &'static str = "account.openresearch";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/account/openresearch";
    type Path = ();
    type Input = ();
    type Output = OpenResearchAccount;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<OpenResearchAccount, ApiError> {
        openresearch_account().await
    }
}

pub(crate) async fn openresearch_logout() -> std::result::Result<Acknowledged, ApiError> {
    account::credentials::clear_credentials().await?;
    account::alphaxiv::sign_out().await?;
    Ok(Acknowledged { ok: true })
}

pub(super) struct LogoutOpenResearch;

impl command::Command for LogoutOpenResearch {
    const NAME: &'static str = "account.openresearch.logout";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/openresearch/logout";
    type Path = ();
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Acknowledged, ApiError> {
        openresearch_logout().await
    }
}

fn cli_result(result: ApiResult) -> Result<Value> {
    result
        .map(|Json(value)| value)
        .map_err(|ApiError(_, message)| anyhow!(message))
}

async fn show(backend: &str) -> ApiResult {
    match backend {
        "local" => local_machine_settings().await,
        "ssh" => ssh_settings().await,
        "slurm" => slurm_settings().await,
        "ray" => ray_settings().await,
        "hf" => Ok(hf_settings().await),
        "modal" => modal_settings().await,
        "vercel" => vercel_settings().await,
        "tinker" => tinker_settings().await,
        "k8s" => k8s_settings().await,
        "openresearch" => openresearch_settings().await,
        _ => Err(bad_request(format!("Unknown compute backend: {backend}"))),
    }
}

pub(super) async fn configure(Path(backend): Path<String>, Json(body): Json<Value>) -> ApiResult {
    let backend = backend.as_str();
    fn parsed<T: serde::de::DeserializeOwned>(body: Value) -> std::result::Result<T, ApiError> {
        serde_json::from_value(body).map_err(bad_request)
    }
    if body.get("clearCredentials") == Some(&Value::Bool(true)) {
        let keys: &[&str] = match backend {
            "hf" => &["HF_TOKEN"],
            "tinker" => &["TINKER_API_KEY"],
            "modal" => &["MODAL_TOKEN_ID", "MODAL_TOKEN_SECRET"],
            _ => return Err(bad_request(format!("No saved credentials for {backend}."))),
        };
        for key in keys {
            crate::config::remove_synced_env_var(key)?;
        }
        let mut value = show(backend).await.map_or_else(
            |ApiError(_, error)| json!({"error": error}),
            |Json(value)| value,
        );
        value["clearedSavedCredentials"] = json!(true);
        return Ok(Json(value));
    }
    match backend {
        "ssh" => {
            if let Some(host) = body.get("defaultHost").and_then(Value::as_str) {
                require_configured_ssh_host(host).await?;
            }
            if ["container", "remoteRoot", "keepRemoteRuns"]
                .iter()
                .any(|key| body.get(*key).is_some())
            {
                let container = match body.get("container") {
                    Some(container) => container.clone(),
                    None => {
                        let host = body["host"].as_str().unwrap_or_default().trim();
                        json!(crate::config::ssh_settings()?
                            .hosts
                            .get(host)
                            .and_then(|saved| saved.container.clone()))
                    }
                };
                let mut req = json!({"host": body["host"], "container": container});
                for key in ["remoteRoot", "keepRemoteRuns"] {
                    if let Some(value) = body.get(key) {
                        req[key] = value.clone();
                    }
                }
                let Json(_) = save_ssh_settings(Json(parsed(req)?)).await?;
            }
            if let Some(host) = body.get("defaultHost") {
                let Json(_) = save_ssh_default(Json(SaveSshDefaultReq {
                    host: parsed(host.clone())?,
                }))
                .await?;
            }
            ssh_settings().await
        }
        "slurm" => Ok(set_slurm_settings(Json(parsed(body)?)).await?),
        "ray" => set_ray_settings(Json(parsed(body)?)).await,
        "k8s" => set_k8s_settings(Json(parsed(body)?)).await,
        "hf" => {
            let namespace = body
                .get("namespace")
                .map(|namespace| namespace.as_str().map(str::to_string));
            let token = body["token"].as_str().map(str::to_string);
            configure_hf(token, namespace).await
        }
        "modal" => set_modal_token(Json(parsed(body)?)).await,
        "tinker" => set_tinker_key(Json(parsed(body)?)).await,
        _ => Err(bad_request(format!(
            "{backend} has no saved configuration; use compute connect or default set."
        ))),
    }
}

pub(crate) async fn check(
    backend: &str,
    host: Option<String>,
    container: Option<String>,
    no_container: bool,
    address: Option<String>,
    caller_python_overrides: &std::collections::BTreeMap<String, String>,
) -> Result<Value> {
    let mut value = match backend {
        "ssh" => {
            let settings = crate::config::ssh_settings()?;
            let host = host
                .or(settings.default_host)
                .ok_or_else(|| anyhow!("Pass --host or configure a default SSH host."))?;
            let container = if no_container {
                None
            } else {
                container.or_else(|| settings.hosts.get(&host).and_then(|s| s.container.clone()))
            };
            cli_result(ssh_preflight(Json(SshPreflightReq { host, container })).await)?
        }
        "slurm" => {
            let host = host
                .or(slurm::load_settings()?.unwrap_or_default().host)
                .ok_or_else(|| anyhow!("Pass --host or configure a Slurm host."))?;
            cli_result(slurm_preflight(Json(SlurmPreflightReq { host })).await)?
        }
        "ray" => cli_result(ray_preflight(Json(RayPreflightReq { address })).await)?,
        "modal" => match modal::preflight(caller_python_overrides).await {
            Ok(()) => json!({"ready": true}),
            Err(error) => json!({"ready": false, "error": error.to_string()}),
        },
        "vercel" => match vercel::preflight(caller_python_overrides).await {
            Ok(()) => json!({"ready": true}),
            Err(error) => json!({"ready": false, "error": error.to_string()}),
        },
        _ => show(backend)
            .await
            .map(|Json(value)| value)
            .unwrap_or_else(|ApiError(_, error)| json!({"error": error})),
    };
    let ready = match backend {
        "local" => true,
        "ssh" => {
            value["reachable"] == true
                && value["toolsFound"] == true
                && (value["container"].is_null() || value["container"]["ready"] == true)
        }
        "slurm" => {
            value["reachable"] == true && value["toolsFound"] == true && value["slurmFound"] == true
        }
        "ray" => value["reachable"] == true,
        "k8s" => {
            value["preflight"]["reachable"] == true
                && value["preflight"]["canCreateJobs"] == true
                && value["preflight"]["canPatchJobs"] == true
        }
        "hf" => {
            value["validationStatus"] == "valid"
                && value["jobsWrite"] != false
                && value["sourceStaging"] == true
        }
        "tinker" => value["validationStatus"] == "valid",
        "openresearch" => {
            value["loggedIn"] == true
                && value["sshKeyStatus"] == "matched"
                && value["error"].is_null()
        }
        "modal" | "vercel" => value["ready"] == true,
        _ => false,
    };
    value["ready"] = json!(ready);
    Ok(value)
}
