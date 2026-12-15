use api::{ApiError, Command, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Cx;

fn alphaxiv_error(error: system::error::Error) -> ApiError {
    let status = if error.is::<crate::alphaxiv::NotConnected>() {
        StatusCode::UNAUTHORIZED
    } else if let Some(failure) = error.downcast_ref::<crate::alphaxiv::HttpFailure>() {
        failure.status
    } else {
        StatusCode::BAD_GATEWAY
    };
    ApiError(status, error.to_string())
}

pub struct AlphaXivMe;

impl Command for AlphaXivMe {
    const NAME: &'static str = "alphaxiv.me";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/me";
    type Path = ();
    type Input = ();
    type Output = crate::alphaxiv::Me;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<crate::alphaxiv::Me, ApiError> {
        crate::alphaxiv::me().await.map_err(alphaxiv_error)
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub struct AlphaXivFolderList(Value);

impl schemars::JsonSchema for AlphaXivFolderList {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AlphaXivFolders".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "parentId": { "type": ["string", "null"] },
                    "paperCount": { "type": "integer" },
                },
                "required": ["id", "name", "parentId", "paperCount"],
            },
        })
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub struct AlphaXivPage(Value);

impl schemars::JsonSchema for AlphaXivPage {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AlphaXivPage".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "papers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "paperGroupId": { "type": "string" },
                            "title": { "type": "string" },
                            "authors": { "type": "array", "items": { "type": "string" } },
                            "authorCount": { "type": "integer" },
                            "url": { "type": "string" },
                        },
                        "required": ["paperGroupId", "title", "authors", "authorCount", "url"],
                    },
                },
                "nextCursor": { "type": ["string", "null"] },
            },
            "required": ["papers", "nextCursor"],
        })
    }
}

pub async fn alphaxiv_folders() -> std::result::Result<AlphaXivFolderList, ApiError> {
    crate::alphaxiv::folders()
        .await
        .map(AlphaXivFolderList)
        .map_err(alphaxiv_error)
}

pub struct AlphaXivFolders;

impl Command for AlphaXivFolders {
    const NAME: &'static str = "alphaxiv.folders";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/folders";
    type Path = ();
    type Input = ();
    type Output = AlphaXivFolderList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<AlphaXivFolderList, ApiError> {
        alphaxiv_folders().await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct AlphaXivPapersQuery {
    folder: Option<String>,
    cursor: Option<String>,
    search: Option<String>,
}

pub async fn alphaxiv_papers(
    query: AlphaXivPapersQuery,
) -> std::result::Result<AlphaXivPage, ApiError> {
    crate::alphaxiv::papers(
        query.folder.as_deref(),
        query.cursor.as_deref(),
        query.search.as_deref(),
    )
    .await
    .map(AlphaXivPage)
    .map_err(alphaxiv_error)
}

pub struct AlphaXivPapers;

impl Command for AlphaXivPapers {
    const NAME: &'static str = "alphaxiv.papers";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/papers";
    type Path = ();
    type Input = AlphaXivPapersQuery;
    type Output = AlphaXivPage;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        query: AlphaXivPapersQuery,
    ) -> std::result::Result<AlphaXivPage, ApiError> {
        alphaxiv_papers(query).await
    }
}
