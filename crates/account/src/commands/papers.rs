use api::{bad_request, ApiError, Command, Method};
use serde::{Deserialize, Serialize};

use super::Cx;

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PaperSearchQ {
    q: String,
}

pub struct SearchPapers;

#[derive(Serialize, schemars::JsonSchema)]
pub struct PaperHits {
    papers: Vec<crate::papers::FastPaperHit>,
}

impl Command for SearchPapers {
    const NAME: &'static str = "papers.search";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/papers/search";
    type Path = ();
    type Input = PaperSearchQ;
    type Output = PaperHits;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), q: PaperSearchQ) -> std::result::Result<PaperHits, ApiError> {
        let query = q.q.trim();
        if query.is_empty() {
            return Ok(PaperHits { papers: Vec::new() });
        }
        let papers = crate::papers::search_papers_fast(query)
            .await
            .map_err(bad_request)?;
        Ok(PaperHits { papers })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PaperResolveQ {
    id: String,
}

pub struct ResolvePaper;

#[derive(Serialize, schemars::JsonSchema)]
pub struct ResolvedPaperOutput {
    paper: crate::papers::ResolvedPaper,
}

impl Command for ResolvePaper {
    const NAME: &'static str = "papers.resolve";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/papers/resolve";
    type Path = ();
    type Input = PaperResolveQ;
    type Output = ResolvedPaperOutput;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        q: PaperResolveQ,
    ) -> std::result::Result<ResolvedPaperOutput, ApiError> {
        let id = crate::papers::parse_paper_id(&q.id);
        if id.is_empty() {
            return Err(bad_request("paper id is required"));
        }
        let paper = crate::papers::resolve_paper(&id)
            .await
            .map_err(bad_request)?;
        Ok(ResolvedPaperOutput { paper })
    }
}
