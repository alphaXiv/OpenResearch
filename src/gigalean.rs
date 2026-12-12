use std::sync::LazyLock;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{anyhow, bail, Context, Result};

pub static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let string = json!({"type": "string", "minLength": 1});
    let limit = json!({"type": "integer", "minimum": 1, "maximum": 100});
    let file = json!({"repo": string, "path": string});
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name, "description": description,
            "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
            "annotations": {"readOnlyHint": true}
        })
    };
    vec![
        tool("gigalean_stats", "Check GigaLean's current formal proof index coverage.", json!({}), &[]),
        tool("gigalean_domains", "List GigaLean domain filters with formal file and repository counts.", json!({}), &[]),
        tool("gigalean_search_papers", "Find public formalizations by arXiv ID, paper slug or topic.", json!({
            "query": string, "domain": string, "limit": limit
        }), &["query"]),
        tool("gigalean_search", "Find formal proof files in public repositories. Use repo and path to inspect a result.", json!({
            "query": string, "repo": string, "domain": string, "limit": limit,
            "assistant": {"type":"string", "enum":["lean4","isabelle","rocq","metamath","multi"]},
            "verified_only": {"type":"boolean"}, "exclude_flagged": {"type":"boolean"}
        }), &["query"]),
        tool("gigalean_type_search", "Search indexed Lean 4 names, type signatures or conclusions (|- ...). Pass a returned decl_id to gigalean_get_decl.", json!({
            "query": string, "repo": string, "domain": string, "limit": limit,
            "kind": {"type":"string","enum":["theorem","lemma","def","abbrev","structure","class","inductive","axiom","opaque","instance"]}
        }), &["query"]),
        tool("gigalean_get_decl", "Read a proof-free declaration header at a pinned decl_id. Search again on stale_snapshot.", json!({"decl_id":string}), &["decl_id"]),
        tool("gigalean_read_decls", "Read Lean headers in a public file. Continue with next_cursor while truncated.", json!({
            "repo":string, "path":string, "cursor":string, "max_decls":{"type":"integer","minimum":1,"maximum":1000}
        }), &["repo","path"]),
        tool("gigalean_imports", "Resolve a public Lean file's imports to upstream repositories.", file.clone(), &["repo","path"]),
        tool("gigalean_megatheorems", "Scan a public Lean file for axioms and @[megatheorem] assumptions. This is a syntactic check.", file, &["repo","path"]),
        tool("gigalean_leaderboard", "Find missing lemmas and unproved assumptions by downstream impact.", json!({
            "query":string, "repo":string, "domain":string, "limit":limit,
            "kind":{"type":"string","enum":["sorry","axiom","megatheorem"]}
        }), &[]),
    ]
});

pub async fn call(name: &str, args: &Value) -> Result<String> {
    let tool = TOOLS
        .iter()
        .find(|tool| tool["name"] == name)
        .ok_or_else(|| {
            anyhow!(
                "GigaLean tool {name} is unavailable. OpenResearch supports read-only discovery."
            )
        })?;
    let schema = &tool["inputSchema"];
    let mut arguments = args
        .as_object()
        .context("GigaLean arguments must be a JSON object.")?
        .clone();
    for key in schema["required"].as_array().unwrap() {
        let key = key.as_str().unwrap();
        if !arguments.contains_key(key) {
            bail!("{name} requires {key}.");
        }
    }
    for (key, value) in &arguments {
        let field = &schema["properties"][key];
        let valid = match field["type"].as_str() {
            Some("string") => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            Some("boolean") => value.is_boolean(),
            Some("integer") => value
                .as_u64()
                .is_some_and(|n| n >= 1 && n <= field["maximum"].as_u64().unwrap()),
            _ => false,
        };
        if !valid
            || field["enum"]
                .as_array()
                .is_some_and(|choices| !choices.contains(value))
        {
            bail!("Check the {key} argument for {name} against its tool schema.");
        }
    }
    if name == "gigalean_type_search" {
        arguments.insert("include_upstream".into(), json!(false));
    }
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        crate::net::remote_client()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client")
    });
    let message = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
    let timeout_secs = if name == "gigalean_type_search" {
        120
    } else {
        45
    };
    let response = CLIENT
        .post(format!(
            "{}/mcp/v1",
            crate::config::gigalean_api_url().trim_end_matches('/')
        ))
        .timeout(Duration::from_secs(timeout_secs))
        .header("Accept", "application/json, text/event-stream")
        .json(&message)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                anyhow!("GigaLean timed out for {name}. Try again later.")
            } else {
                anyhow!("Could not reach GigaLean for {name}: {error}")
            }
        })?;
    if !response.status().is_success() {
        bail!(
            "GigaLean returned HTTP {} for {name}. Try again later.",
            response.status()
        );
    }
    let reply = crate::net::mcp_reply(response, &message, "GigaLean")
        .await
        .map_err(|error| anyhow!("Could not read GigaLean's reply to {name}: {error}"))?;
    if reply["id"] != message["id"] {
        bail!("GigaLean returned a mismatched reply to {name}. Try again.");
    }
    if let Some(error) = reply.get("error") {
        bail!("GigaLean {name} failed: {error}");
    }
    let result = &reply["result"];
    let text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        bail!("GigaLean returned no text for {name}. Try again.");
    }
    if result["isError"] == true {
        bail!("GigaLean {name} failed: {text}");
    }
    if name == "gigalean_domains" {
        #[derive(Deserialize, serde::Serialize)]
        struct Domain {
            slug: String,
            label: String,
            formal_files: u64,
            repo_count: u64,
        }
        let domains: Vec<Domain> = serde_json::from_str(&text)
            .map_err(|error| anyhow!("Could not read GigaLean domains: {error}"))?;
        return Ok(serde_json::to_string(&domains)?);
    }
    Ok(text)
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct Paper {
    pub paper_id: String,
    pub repo: String,
    pub primary_domain: String,
    pub subarea: String,
    pub file_count: u64,
    pub sample_path: Option<String>,
    pub url: String,
}

pub async fn papers(query: &str, domain: Option<&str>, limit: u32) -> Result<Vec<Paper>> {
    let mut args = json!({"query":query,"limit":limit});
    if let Some(domain) = domain {
        args["domain"] = json!(domain);
    }
    let text = call("gigalean_search_papers", &args).await?;
    let mut papers: Vec<Paper> = serde_json::from_str(&text)
        .map_err(|error| anyhow!("Could not read GigaLean paper records: {error}"))?;
    papers.truncate(limit as usize);
    Ok(papers)
}
