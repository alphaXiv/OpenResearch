use clap::ValueEnum;

pub const HARNESS_IDS: [&str; 5] = ["claude-code", "codex", "opencode", "cursor", "antigravity"];

pub struct HarnessId;

impl schemars::JsonSchema for HarnessId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "HarnessId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "anyOf": [
                { "type": "string", "enum": HARNESS_IDS },
                { "type": "string", "pattern": "^acp:" },
            ],
        })
    }
}

pub const BACKENDS: &[&str] = &[
    "local",
    "tinker",
    "hf",
    "modal",
    "k8s",
    "ssh",
    "slurm",
    "ray",
    "vercel",
    "openresearch",
];

pub struct ComputeTargetId;

impl schemars::JsonSchema for ComputeTargetId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ComputeTargetId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "enum": BACKENDS })
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[value(rename_all = "lower")]
#[serde(rename_all = "lowercase")]
pub enum LitSource {
    /// alphaXiv (arXiv corpus: CS, math, physics, stats — the default).
    Alphaxiv,
    /// OpenAlex (general scholarly graph across all disciplines).
    Openalex,
    /// bioRxiv biology preprints (searched via OpenAlex, fetched via bioRxiv).
    Biorxiv,
    /// PubMed biomedical literature (NCBI E-utilities).
    Pubmed,
}

impl LitSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            LitSource::Alphaxiv => "alphaxiv",
            LitSource::Openalex => "openalex",
            LitSource::Biorxiv => "biorxiv",
            LitSource::Pubmed => "pubmed",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            LitSource::Alphaxiv => "alphaXiv",
            LitSource::Openalex => "OpenAlex",
            LitSource::Biorxiv => "bioRxiv",
            LitSource::Pubmed => "PubMed",
        }
    }
}

pub fn lit_sources(mut names: Vec<String>) -> anyhow::Result<Vec<String>> {
    if let Some(unknown) = names.iter().find(|name| {
        !<LitSource as clap::ValueEnum>::value_variants()
            .iter()
            .any(|source| source.as_str() == name.as_str())
    }) {
        return Err(anyhow::anyhow!("Unknown literature source '{unknown}'."));
    }
    names.sort();
    names.dedup();
    Ok(names)
}
