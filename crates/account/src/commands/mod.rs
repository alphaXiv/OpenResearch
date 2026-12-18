pub mod alphaxiv;
pub mod announcement;
pub mod papers;

use api::{Acknowledged, ApiError, Command, Method};
use serde::Serialize;

pub struct Cx;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum OpenResearchAccount {
    #[serde(rename_all = "camelCase")]
    Session {
        logged_in: bool,
        #[schemars(schema_with = "system::schema::nullable::<String>")]
        api_url: Option<String>,
        #[schemars(schema_with = "system::schema::nullable::<crate::openresearch::CurrentUser>")]
        user: Option<crate::openresearch::CurrentUser>,
    },
    Failure {
        failure: AccountFailure,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountFailure {
    kind: AccountFailureKind,
    api_url: String,
    status: Option<u16>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AccountFailureKind {
    Offline,
    Server,
}

pub async fn openresearch_account() -> std::result::Result<OpenResearchAccount, ApiError> {
    let signed_out = OpenResearchAccount::Session {
        logged_in: false,
        api_url: None,
        user: None,
    };
    let Some(creds) = crate::credentials::load_credentials().await? else {
        return Ok(signed_out);
    };
    match crate::openresearch::OpenResearch::new(&creds)
        .current_user()
        .await
    {
        Ok(response) => Ok(OpenResearchAccount::Session {
            logged_in: true,
            api_url: Some(creds.api_url),
            user: Some(response.user),
        }),
        Err(error) if error.is::<crate::openresearch::Unauthorized>() => Ok(signed_out),
        Err(error) => {
            let kind = if error.is::<crate::openresearch::ApiTransportError>() {
                AccountFailureKind::Offline
            } else {
                AccountFailureKind::Server
            };
            let status = error
                .downcast_ref::<crate::openresearch::ApiResponseError>()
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

pub struct GetOpenResearchAccount;

impl Command for GetOpenResearchAccount {
    const NAME: &'static str = "account.openresearch";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/account/openresearch";
    type Path = ();
    type Input = ();
    type Output = OpenResearchAccount;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<OpenResearchAccount, ApiError> {
        openresearch_account().await
    }
}

pub async fn openresearch_logout() -> std::result::Result<Acknowledged, ApiError> {
    crate::credentials::clear_credentials().await?;
    crate::alphaxiv::sign_out().await?;
    Ok(Acknowledged { ok: true })
}

pub struct LogoutOpenResearch;

impl Command for LogoutOpenResearch {
    const NAME: &'static str = "account.openresearch.logout";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/openresearch/logout";
    type Path = ();
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<Acknowledged, ApiError> {
        openresearch_logout().await
    }
}

pub struct GetBuildNotes;

impl Command for GetBuildNotes {
    const NAME: &'static str = "update.notes";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/update/notes";
    type Path = ();
    type Input = ();
    type Output = Option<crate::updates::BuildNotes>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Option<crate::updates::BuildNotes>, ApiError> {
        Ok(crate::updates::fetch_build_notes().await?)
    }
}
