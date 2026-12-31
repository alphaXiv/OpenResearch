use super::command::{Agent, Command, Cx};
use super::*;
use schemars::JsonSchema;

type Answer<T> = std::result::Result<T, ApiError>;

macro_rules! command {
    ($name:ident, $key:literal, $method:ident, $path:literal, $agent:expr, $params:ty, $input:ty, $output:ty, |$cx:pat_param, $p:pat_param, $i:pat_param| $body:expr) => {
        pub(crate) struct $name;

        impl Command for $name {
            const NAME: &'static str = $key;
            const METHOD: Option<Method> = Some(Method::$method);
            const PATH: &'static str = $path;
            const AGENT: Agent = $agent;
            type Path = $params;
            type Input = $input;
            type Output = $output;
            type Error = ApiError;
            type Cx = super::command::Cx;

            async fn handle($cx: Cx, $p: $params, $i: $input) -> Answer<$output> {
                $body
            }
        }
    };
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum OpenResearchSettings {
    SignedOut(SignedOut),
    SignedIn(SignedIn),
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedOut {
    #[schemars(schema_with = "system::schema::always_false")]
    logged_in: bool,
    api_url: Option<String>,
    orgs: Vec<String>,
    organizations: Option<Vec<account::openresearch::Org>>,
    ssh_key_status: &'static str,
    error: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedIn {
    #[schemars(schema_with = "system::schema::always_true")]
    logged_in: bool,
    api_url: String,
    orgs: Vec<String>,
    organizations: Option<Vec<account::openresearch::Org>>,
    ssh_key_status: &'static str,
    ssh_key_path: Option<String>,
    ssh_key_to_add: Option<KeyToAdd>,
    error: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct KeyToAdd {
    path: &'static str,
    fingerprint: Option<String>,
}

command!(
    GetOpenResearchSettings,
    "settings.openresearch",
    GET,
    "/api/settings/openresearch",
    Agent::CLI,
    (),
    (),
    OpenResearchSettings,
    |_, (), ()| openresearch_settings().await
);

command!(
    AddOpenResearchSshKey,
    "settings.addOpenresearchSshKey",
    POST,
    "/api/settings/openresearch/ssh-key",
    Agent::NO,
    (),
    (),
    OkReply,
    |_, (), ()| {
        let creds = account::credentials::load_credentials()
            .await?
            .ok_or_else(|| bad_request("Sign in to OpenResearch first."))?;
        crate::commands::ssh_key::ensure_default_registered(&creds).await?;
        Ok(OK)
    }
);

async fn openresearch_settings() -> Answer<OpenResearchSettings> {
    let signed_out = |error| {
        Ok(OpenResearchSettings::SignedOut(SignedOut {
            logged_in: false,
            api_url: None,
            orgs: Vec::new(),
            organizations: None,
            ssh_key_status: "unknown",
            error,
        }))
    };
    let creds = match account::credentials::load_credentials().await {
        Ok(Some(creds)) => creds,
        Ok(None) => return signed_out(None),
        Err(error) => return signed_out(Some(format!("{error:#}"))),
    };
    let mut error: Option<String> = None;
    let orgs = match account::openresearch::OpenResearch::new(&creds)
        .orgs()
        .await
    {
        Ok(o) => Some(o.orgs),
        Err(e) => {
            error = Some(e.to_string());
            None
        }
    };
    use compute::ssh_identity::{preferred_local, tilde, KeyStatus};
    let mut ssh_key_path: Option<String> = None;
    let mut note_key = |local: &[compute::ssh_identity::LocalKey]| {
        ssh_key_path = preferred_local(local)
            .and_then(|k| k.path.as_deref())
            .map(tilde);
    };
    let ssh_key_status = match compute::ssh_identity::check(&creds).await {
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
        "no_local_match" | "none_registered" => Some(KeyToAdd {
            path: crate::commands::ssh_key::DEFAULT_KEY,
            fingerprint: crate::commands::ssh_key::default_key_fingerprint().await,
        }),
        _ => None,
    };
    let org_names = orgs
        .as_ref()
        .map(|orgs| orgs.iter().map(|org| org.name.clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    Ok(OpenResearchSettings::SignedIn(SignedIn {
        logged_in: true,
        api_url: creds.api_url,
        orgs: org_names,
        organizations: orgs,
        ssh_key_status,
        ssh_key_path,
        ssh_key_to_add,
        error,
    }))
}

pub(super) async fn openresearch_settings_value() -> Answer<Value> {
    openresearch_settings()
        .await
        .and_then(|output| serde_json::to_value(output).map_err(|e| ApiError::from(anyhow!(e))))
}
