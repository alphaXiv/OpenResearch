use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/papers/search", get(search_papers_api))
        .route("/api/papers/resolve", get(resolve_paper_api))
}

#[derive(Deserialize)]
struct PaperSearchQ {
    q: String,
}

async fn search_papers_api(Query(q): Query<PaperSearchQ>) -> ApiResult {
    let query = q.q.trim();
    if query.is_empty() {
        return Ok(Json(json!({ "papers": [] })));
    }
    let papers = crate::client::search_papers_fast(query)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "papers": papers })))
}

#[derive(Deserialize)]
struct PaperResolveQ {
    id: String,
}

async fn resolve_paper_api(Query(q): Query<PaperResolveQ>) -> ApiResult {
    let id = super::paper::parse_paper_id(&q.id);
    if id.is_empty() {
        return Err(bad_request("paper id is required"));
    }
    let paper = crate::client::resolve_paper(&id)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "paper": paper })))
}
