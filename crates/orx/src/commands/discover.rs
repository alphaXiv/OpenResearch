use crate::LitSource;
use account::papers::{
    discover_openalex, discover_papers_by_embedding, discover_papers_by_keyword, discover_pubmed,
    LitHit, OpenAlexDiscoveryOptions, PaperDiscoveryOptions, PubmedDiscoveryOptions,
    BIORXIV_SOURCE_ID,
};
use system::error::{anyhow, Result};

pub async fn run(args: crate::DiscoverArgs) -> Result<()> {
    let disabled = crate::local::disabled_lit_sources_here().await?;
    let results: Vec<LitHit> = match args.command {
        crate::DiscoverCommand::Keyword(args) => {
            ensure_source_enabled(LitSource::Alphaxiv, &disabled)?;
            discover_papers_by_keyword(&args.query, alphaxiv_options(&args))
                .await?
                .into_iter()
                .take(args.limit as usize)
                .map(LitHit::from)
                .collect()
        }
        crate::DiscoverCommand::Embedding(args) => {
            ensure_source_enabled(LitSource::Alphaxiv, &disabled)?;
            discover_papers_by_embedding(&args.query, alphaxiv_options(&args))
                .await?
                .into_iter()
                .take(args.limit as usize)
                .map(LitHit::from)
                .collect()
        }
        crate::DiscoverCommand::Openalex(args) => {
            ensure_source_enabled(LitSource::Openalex, &disabled)?;
            discover_openalex(&args.query, openalex_options(&args, None)).await?
        }
        crate::DiscoverCommand::Biorxiv(args) => {
            ensure_source_enabled(LitSource::Biorxiv, &disabled)?;
            discover_openalex(
                &args.query,
                openalex_options(&args, Some(BIORXIV_SOURCE_ID)),
            )
            .await?
        }
        crate::DiscoverCommand::Gigalean {
            query,
            domain,
            limit,
        } => {
            ensure_source_enabled(LitSource::Gigalean, &disabled)?;
            crate::gigalean::papers(&query, domain.as_deref(), limit)
                .await?
                .into_iter()
                .map(|paper| LitHit {
                    source: "gigalean".into(),
                    id: format!("gigalean:{}", paper.paper_id),
                    title: format!("{} ({})", paper.subarea, paper.repo),
                    abstract_: String::new(),
                    publication_date: None,
                    votes: None,
                    citations: None,
                    snippets: Vec::new(),
                    formalization: Some(paper),
                })
                .collect()
        }
        crate::DiscoverCommand::Pubmed(args) => {
            ensure_source_enabled(LitSource::Pubmed, &disabled)?;
            let (hits, feedback) = discover_pubmed(&args.query, pubmed_options(&args)).await?;
            for line in feedback {
                eprintln!("{line}");
            }
            hits
        }
    };

    println!("{}", serde_json::to_string_pretty(&results)?);
    Ok(())
}

fn alphaxiv_options(args: &crate::DiscoverySearchArgs) -> PaperDiscoveryOptions<'_> {
    PaperDiscoveryOptions {
        published_after: args.published_after.as_deref(),
        published_before: args.published_before.as_deref(),
        prioritize: args.prioritize.as_str(),
    }
}

fn openalex_options<'a>(
    args: &'a crate::DiscoverySearchArgs,
    source_filter: Option<&'a str>,
) -> OpenAlexDiscoveryOptions<'a> {
    OpenAlexDiscoveryOptions {
        limit: args.limit,
        published_after: args.published_after.as_deref(),
        published_before: args.published_before.as_deref(),
        prioritize: args.prioritize.as_str(),
        source_filter,
    }
}

fn pubmed_options(args: &crate::DiscoverySearchArgs) -> PubmedDiscoveryOptions<'_> {
    PubmedDiscoveryOptions {
        limit: args.limit,
        published_after: args.published_after.as_deref(),
        published_before: args.published_before.as_deref(),
        prioritize: args.prioritize.as_str(),
    }
}

fn ensure_source_enabled(source: LitSource, disabled: &[String]) -> Result<()> {
    if disabled.iter().any(|disabled| disabled == source.as_str()) {
        return Err(anyhow!(
            "{} is disabled by your OpenResearch literature-source configuration. Re-enable it to discover {} papers.",
            source.display_name(),
            source.display_name(),
        ));
    }
    Ok(())
}
