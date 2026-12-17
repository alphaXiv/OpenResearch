use super::*;
use chats::db::ChatsDb;
use chats::db::{SearchPage, SearchRequest};

pub(super) struct Search;

impl command::Command for Search {
    const NAME: &'static str = "search";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/search";
    type Path = ();
    type Input = SearchRequest;
    type Output = SearchPage;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        request: SearchRequest,
    ) -> std::result::Result<SearchPage, ApiError> {
        let query = request.prepare().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || {
            ChatsDb(&Store::open()?)
                .search_chat_messages(&query)
                .map_err(ApiError::from)
        })
        .await
        .map_err(|err| ApiError::from(anyhow!("Search task stopped: {err}")))?
    }
}
