use crate::client::{
    fetch_biorxiv, fetch_openalex_work, fetch_paper_github, fetch_paper_markdown, fetch_pubmed,
    versionless_id, BiorxivDetail, OpenAlexWork, PubmedArticle,
};
use crate::error::{anyhow, Result};
use crate::LitSource;

pub async fn run(args: crate::PaperArgs) -> Result<()> {
    let source = args.source.unwrap_or_else(|| detect_source(&args.id));
    ensure_source_enabled(source, &crate::local::disabled_lit_sources_here().await?)?;
    match source {
        LitSource::Alphaxiv => run_alphaxiv(&args).await,
        LitSource::Openalex => run_openalex(&args.id, args.full).await,
        LitSource::Biorxiv => run_biorxiv(&args.id, args.full).await,
        LitSource::Pubmed => run_pubmed(&args.id, args.full).await,
        LitSource::Gigalean => run_gigalean(&args.id, args.full).await,
    }
}

pub(super) fn ensure_source_enabled(source: LitSource, disabled: &[String]) -> Result<()> {
    if disabled.iter().any(|d| d == source.as_str()) {
        return Err(anyhow!(
            "{} is turned off in the chat's Data sources menu. Ask the user to turn it on there, or use another source.",
            source.display_name()
        ));
    }
    Ok(())
}

async fn run_alphaxiv(args: &crate::PaperArgs) -> Result<()> {
    let id = parse_paper_id(&args.id);
    let paper_url = alphaxiv_paper_url(&id);
    let kind = if args.full { "abs" } else { "overview" };

    let (primary, github) = tokio::join!(fetch_paper_markdown(kind, &id), fetch_paper_github(&id));
    let primary = primary?;
    let md = match fallback_markdown_kind(args.full, primary.is_some()) {
        Some(fallback_kind) => fetch_paper_markdown(fallback_kind, &id).await?,
        None => primary,
    };

    match md {
        Some(md) => {
            println!("alphaXiv: {paper_url}");
            if let Ok(Some(url)) = github {
                println!("GitHub: {url}");
            }
            println!();
            println!("{md}");
            Ok(())
        }
        None if args.full => Err(anyhow!(
            "No full text extracted for {id} yet. Open the paper on alphaXiv: {paper_url}"
        )),
        None => Err(anyhow!(
            "No report or extracted text available for {id} yet. Open the paper on alphaXiv: {paper_url}"
        )),
    }
}

fn fallback_markdown_kind(full: bool, primary_found: bool) -> Option<&'static str> {
    match (full, primary_found) {
        (false, false) => Some("abs"),
        _ => None,
    }
}

async fn run_openalex(raw: &str, full: bool) -> Result<()> {
    match fetch_openalex_work(raw).await? {
        Some(w) => {
            print_openalex(&w, full);
            Ok(())
        }
        None => Err(anyhow!(
            "No OpenAlex work found for {raw:?}. Check the id/DOI, or search with `orx discover openalex <query>`."
        )),
    }
}

async fn run_biorxiv(raw: &str, full: bool) -> Result<()> {
    let doi = biorxiv_doi(&extract_doi(raw).unwrap_or_else(|| raw.trim().to_string()));
    match fetch_biorxiv(&doi).await? {
        Some(d) => {
            print_biorxiv(&d, full);
            Ok(())
        }
        None => Err(anyhow!(
            "No bioRxiv preprint found for {doi}. If it's a medRxiv or non-bioRxiv DOI, try `orx paper {doi} --source openalex`; or search with `orx discover biorxiv <query>`."
        )),
    }
}

async fn run_gigalean(raw: &str, full: bool) -> Result<()> {
    let raw = raw.trim();
    let id = if raw.to_ascii_lowercase().starts_with("gigalean:") {
        raw[9..].trim()
    } else {
        raw
    };
    if id.is_empty() {
        return Err(anyhow!(
            "Pass a paper id from `orx discover gigalean <query>`."
        ));
    }
    let arxiv = parse_paper_id(id);
    let arxiv = versionless_id(&arxiv);
    let is_arxiv = id.starts_with("https://arxiv.org/")
        || id.starts_with("https://www.alphaxiv.org/")
        || id.to_ascii_lowercase().starts_with("arxiv:")
        || (versionless_id(id) == arxiv && crate::client::is_arxiv_id(arxiv));
    let query = if is_arxiv { arxiv } else { id };
    let papers = crate::gigalean::papers(query, None, 100).await?;
    let mut matches = papers
        .iter()
        .filter(|paper| {
            paper.paper_id.eq_ignore_ascii_case(id)
                || (is_arxiv
                    && versionless_id(strip_arxiv_citation_prefix(&paper.paper_id))
                        .eq_ignore_ascii_case(arxiv))
        })
        .peekable();
    let Some(first) = matches.peek() else {
        return Err(anyhow!("No exact GigaLean match for {id} in the returned results. Check the id with `orx discover gigalean <query>`."));
    };
    println!("# {}", first.paper_id);
    for paper in matches {
        println!("Repository: {}", paper.repo);
        println!("Formalization: {}", paper.url);
        println!("Domain: {} ({})", paper.primary_domain, paper.subarea);
        println!("Files: {}", paper.file_count);
        if let Some(path) = &paper.sample_path {
            println!("Sample path: {path}");
        }
        println!();
    }
    if full {
        println!("GigaLean provides formalization metadata and links only. Read the original publication for full text.");
    }
    Ok(())
}

async fn run_pubmed(raw: &str, full: bool) -> Result<()> {
    let pmid = pubmed_id(raw).ok_or_else(|| {
        anyhow!("{raw:?} is not a PubMed id. Pass a PMID such as 38308006, `pmid:38308006`, or a pubmed.ncbi.nlm.nih.gov URL.")
    })?;
    match fetch_pubmed(&pmid).await? {
        Some(a) => {
            print_pubmed(&a, full);
            Ok(())
        }
        None => Err(anyhow!(
            "No PubMed record found for PMID {pmid}. Check the id, or search with `orx discover pubmed <query>`."
        )),
    }
}

fn print_openalex(w: &OpenAlexWork, full: bool) {
    if let Some(t) = &w.title {
        println!("# {t}");
    }
    let authors = w.author_names();
    if !authors.is_empty() {
        println!("{}", format_authors(&authors));
    }
    let mut meta = Vec::new();
    if let Some(d) = &w.publication_date {
        meta.push(d.clone());
    }
    if let Some(c) = w.cited_by_count {
        meta.push(format!("{c} citations"));
    }
    if !meta.is_empty() {
        println!("{}", meta.join(" · "));
    }
    if let Some(doi) = w.doi_bare() {
        println!("DOI: https://doi.org/{doi}");
    }
    if let Some(pdf) = w.oa_url() {
        println!("PDF: {pdf}");
    }
    println!();
    let abs = w.abstract_text();
    if abs.is_empty() {
        println!("(No abstract available from OpenAlex.)");
    } else {
        println!("{abs}");
    }
    if full {
        eprintln!("OpenAlex has metadata + abstract only — open the PDF/DOI above for full text.");
    }
}

fn print_biorxiv(d: &BiorxivDetail, full: bool) {
    println!("# {}", d.title);
    if !d.authors.is_empty() {
        println!("{}", d.authors);
    }
    let mut meta = Vec::new();
    if !d.date.is_empty() {
        meta.push(d.date.clone());
    }
    if !d.category.is_empty() {
        meta.push(d.category.clone());
    }
    if !d.version.is_empty() {
        meta.push(format!("v{}", d.version));
    }
    if !meta.is_empty() {
        println!("{}", meta.join(" · "));
    }
    if !d.doi.is_empty() {
        println!("DOI: https://doi.org/{}", d.doi);
        let ver = if d.version.is_empty() {
            String::new()
        } else {
            format!("v{}", d.version)
        };
        println!(
            "Full text: https://www.biorxiv.org/content/{}{}.full",
            d.doi, ver
        );
    }
    if !d.published.is_empty() && d.published != "NA" {
        println!("Published: https://doi.org/{}", d.published);
    }
    println!();
    if d.abstract_.is_empty() {
        println!("(No abstract available from bioRxiv.)");
    } else {
        println!("{}", d.abstract_);
    }
    if full {
        eprintln!(
            "bioRxiv has metadata + abstract only — open the Full text link above for the PDF."
        );
    }
}

fn print_pubmed(a: &PubmedArticle, full: bool) {
    println!("# {}", a.title);
    if !a.authors.is_empty() {
        println!("{}", format_authors(&a.authors));
    }
    let meta: Vec<&str> = [a.publication_date.as_deref(), Some(a.journal.as_str())]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    if !meta.is_empty() {
        println!("{}", meta.join(" · "));
    }
    println!("PubMed: {}", pubmed_url(&a.pmid));
    if let Some(doi) = &a.doi {
        println!("DOI: https://doi.org/{doi}");
    }
    if let Some(pmcid) = &a.pmcid {
        println!("Full text: https://pmc.ncbi.nlm.nih.gov/articles/{pmcid}/");
    }
    println!();
    if a.abstract_.is_empty() {
        println!("(No abstract available from PubMed.)");
    } else {
        println!("{}", a.abstract_);
    }
    if full {
        eprintln!("PubMed has metadata + abstract only — open the DOI or PubMed Central link above for full text.");
    }
}

fn pubmed_url(pmid: &str) -> String {
    format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/")
}

fn format_authors(names: &[String]) -> String {
    const MAX: usize = 12;
    if names.len() <= MAX {
        names.join(", ")
    } else {
        format!(
            "{}, … (+{} more)",
            names[..MAX].join(", "),
            names.len() - MAX
        )
    }
}

fn detect_source(input: &str) -> LitSource {
    let lower = input.trim().to_ascii_lowercase();
    if lower.starts_with("gigalean:") {
        return LitSource::Gigalean;
    }
    if lower.contains("biorxiv.org") {
        return LitSource::Biorxiv;
    }
    if lower.contains("openalex.org") {
        return LitSource::Openalex;
    }
    if lower.contains("pubmed.ncbi.nlm.nih.gov")
        || lower.contains("ncbi.nlm.nih.gov/pubmed")
        || lower.starts_with("pmid:")
    {
        return LitSource::Pubmed;
    }
    if let Some(doi) = extract_doi(input) {
        return if doi.starts_with("10.1101/") {
            LitSource::Biorxiv
        } else {
            LitSource::Openalex
        };
    }
    let last = input.trim().rsplit('/').next().unwrap_or("");
    if is_openalex_id(last) {
        return LitSource::Openalex;
    }
    if is_pmid(input.trim()) {
        return LitSource::Pubmed;
    }
    LitSource::Alphaxiv
}

fn is_pmid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit())
}

fn pubmed_id(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s.split(['?', '#']).next().unwrap_or(s);
    let s = match s.get(..5) {
        Some(prefix) if prefix.eq_ignore_ascii_case("pmid:") => s[5..].trim(),
        _ => s.trim_end_matches('/').rsplit('/').next().unwrap_or(s),
    };
    is_pmid(s).then(|| s.to_string())
}

fn is_openalex_id(s: &str) -> bool {
    matches!(s.chars().next(), Some('W') | Some('w'))
        && s.len() > 1
        && s[1..].chars().all(|c| c.is_ascii_digit())
}

fn extract_doi(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s.split_once("doi.org/").map(|(_, r)| r).unwrap_or(s);
    let s = s.strip_prefix("doi:").unwrap_or(s);
    let idx = s.find("10.")?;
    let doi = s[idx..].split(['?', '#']).next().unwrap_or(&s[idx..]);
    let doi = doi.trim_end_matches('/');
    doi.contains('/').then(|| doi.to_string())
}

fn biorxiv_doi(doi: &str) -> String {
    match doi.rsplit_once('v') {
        Some((head, tail)) if tail.starts_with(|c: char| c.is_ascii_digit()) => head.to_string(),
        _ => doi.to_string(),
    }
}

pub(crate) fn parse_paper_id(input: &str) -> String {
    let s = input.trim();
    let s = s.split(['?', '#']).next().unwrap_or(s).trim();
    let s = strip_arxiv_citation_prefix(s);
    let s = strip_arxiv_category_tag(s);
    let s = s.trim_end_matches('/');
    let mut segments = s.rsplit('/');
    let last = segments.next().unwrap_or(s);
    let id = strip_arxiv_citation_prefix(
        last.trim_end_matches(".pdf")
            .trim_end_matches(".html")
            .trim_end_matches(".md"),
    );
    match segments.next() {
        Some(archive) if is_old_style_number(id) && is_archive(archive) => {
            format!("{archive}/{id}")
        }
        _ => id.to_string(),
    }
}

fn strip_arxiv_citation_prefix(s: &str) -> &str {
    s.get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("arxiv:"))
        .map(|_| s[6..].trim_start())
        .unwrap_or(s)
}

fn strip_arxiv_category_tag(s: &str) -> &str {
    s.split_once('[')
        .map(|(head, _)| head.trim_end())
        .unwrap_or(s)
}

fn is_old_style_number(s: &str) -> bool {
    let number = versionless_id(s);
    number.len() == 7 && number.bytes().all(|b| b.is_ascii_digit())
}

fn is_archive(s: &str) -> bool {
    s.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && s.bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'.')
}

pub(crate) fn alphaxiv_paper_url(id: &str) -> String {
    format!("https://www.alphaxiv.org/abs/{}", versionless_id(id))
}
