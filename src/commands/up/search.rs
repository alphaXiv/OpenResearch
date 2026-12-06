use super::*;
use crate::store::search::SearchRequest;

pub(super) async fn search(Query(request): Query<SearchRequest>) -> ApiResult {
    let query = request.prepare().map_err(bad_request)?;
    tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        Ok(Json(json!(store.search_chat_messages(&query)?)))
    })
    .await
    .map_err(|err| ApiError::from(anyhow!("Search task stopped: {err}")))?
}
