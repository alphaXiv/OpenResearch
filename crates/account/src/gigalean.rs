use std::sync::LazyLock;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use system::error::{anyhow, bail, Context, Result};

pub fn gigalean_api_url() -> String {
    std::env::var("GIGALEAN_API_URL").unwrap_or_else(|_| "https://api.gigalean.org".to_string())
}

pub static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let string = json!({"type": "string", "minLength": 1});
    let limit = json!({"type": "integer", "minimum": 1, "maximum": 100});
    let file = json!({"repo": string, "path": string});
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false
            },
            "annotations": {"readOnlyHint": true}
        })
    };
    vec![
        tool(
            "gigalean_stats",
            "Check GigaLean's current formal proof index coverage and active atomic snapshot_id.",
            json!({}),
            &[],
        ),
        tool(
            "gigalean_domains",
            "List GigaLean domain filters with formal file and repository counts.",
            json!({}),
            &[],
        ),
        tool(
            "gigalean_repos",
            "List tracked formal repositories with pinned commit SHAs, Lean toolchains, trust levels, tiers and file counts.",
            json!({
                "tier": string,
                "domain": string,
                "assistant": {"type": "string", "enum": ["lean4", "isabelle", "rocq", "metamath", "multi"]},
                "trust_level": {"type": "string", "enum": ["verified_core", "curated", "community"]},
                "verified_only": {"type": "boolean"},
                "exclude_flagged": {"type": "boolean"}
            }),
            &[],
        ),
        tool(
            "gigalean_search_papers",
            "Find public formalizations by arXiv ID, paper slug or topic.",
            json!({
                "query": string,
                "domain": string,
                "limit": limit
            }),
            &["query"],
        ),
        tool(
            "gigalean_search",
            "Find formal proof files in public repositories. Supports domain, repo, assistant, tier, trust_level, lean_version and commit_sha filters.",
            json!({
                "query": string,
                "repo": string,
                "domain": string,
                "limit": limit,
                "tier": string,
                "assistant": {"type": "string", "enum": ["lean4", "isabelle", "rocq", "metamath", "multi"]},
                "trust_level": {"type": "string", "enum": ["verified_core", "curated", "community"]},
                "verified_only": {"type": "boolean"},
                "exclude_flagged": {"type": "boolean"},
                "lean_version": string,
                "commit_sha": string
            }),
            &["query"],
        ),
        tool(
            "gigalean_hybrid_search",
            "Stage 1 hybrid retrieval across Lean 4 declarations (prefer_mathlib and exclude_private by default), repository modules and formalized papers in one call, partitioned into directly_callable (Mathlib/Lean core) vs external_reference.",
            json!({
                "query": string,
                "domain": string,
                "repo": string,
                "verified_only": {"type": "boolean"},
                "prefer_mathlib": {"type": "boolean"},
                "exclude_private": {"type": "boolean"},
                "sorry_free": {"type": "boolean"},
                "lean_version": string,
                "commit_sha": string,
                "snapshot_id": string,
                "limit": limit,
                "paper_limit": {"type": "integer", "minimum": 1, "maximum": 50}
            }),
            &["query"],
        ),
        tool(
            "gigalean_type_search",
            "Search indexed Lean 4 names, type signatures or conclusions (|- ...) via covering B-tree indexes. Returns inline source_header, is_private, is_mathlib_core, sorry_free, module, commit_sha, lean_toolchain and snapshot_id in one call; pass prefer_mathlib: true, exclude_private: true and sorry_free: true to prioritize callable Mathlib/Lean core lemmas.",
            json!({
                "query": string,
                "repo": string,
                "domain": string,
                "limit": limit,
                "kind": {"type": "string", "enum": ["theorem", "lemma", "def", "abbrev", "structure", "class", "inductive", "axiom", "opaque", "instance"]},
                "exclude_private": {"type": "boolean"},
                "prefer_mathlib": {"type": "boolean"},
                "sorry_free": {"type": "boolean"},
                "lean_version": string,
                "commit_sha": string
            }),
            &["query"],
        ),
        tool(
            "gigalean_type_search_batch",
            "Run up to 16 Lean 4 type-signature, name or conclusion (|- ...) queries in a single call with Mathlib-first ranking (prefer_mathlib and exclude_private by default) and deduplicated merged_hits.",
            json!({
                "queries": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 16,
                    "items": string
                },
                "repo": string,
                "domain": string,
                "kind": {"type": "string", "enum": ["theorem", "lemma", "def", "abbrev", "structure", "class", "inductive", "axiom", "opaque", "instance"]},
                "exclude_private": {"type": "boolean"},
                "prefer_mathlib": {"type": "boolean"},
                "sorry_free": {"type": "boolean"},
                "lean_version": string,
                "commit_sha": string,
                "snapshot_id": string,
                "limit_per_query": {"type": "integer", "minimum": 1, "maximum": 50},
                "merged_limit": limit
            }),
            &["queries"],
        ),
        tool(
            "gigalean_subgoal_retrieve",
            "Mid-proof P1 retrieval: extract up to 4 (max 16) missing-lemma queries from a failed Lean proof, compiler diagnostic and stuck goal statement, returning Mathlib-first sorry-free hits split into directly_callable vs external_reference. Only send public or non-sensitive statements and diagnostics.",
            json!({
                "goal_statement": string,
                "diagnostic": string,
                "failed_code": string,
                "queries": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 16,
                    "items": string
                },
                "max_queries": {"type": "integer", "minimum": 1, "maximum": 16},
                "repo": string,
                "domain": string,
                "kind": {"type": "string", "enum": ["theorem", "lemma", "def", "abbrev", "structure", "class", "inductive", "axiom", "opaque", "instance"]},
                "prefer_mathlib": {"type": "boolean"},
                "exclude_private": {"type": "boolean"},
                "sorry_free": {"type": "boolean"},
                "lean_version": string,
                "commit_sha": string,
                "snapshot_id": string,
                "limit_per_query": {"type": "integer", "minimum": 1, "maximum": 50},
                "merged_limit": limit
            }),
            &[],
        ),
        tool(
            "gigalean_get_decl",
            "Read a source-revalidated, proof-free declaration header at a pinned decl_id. Search again on stale_snapshot.",
            json!({"decl_id": string}),
            &["decl_id"],
        ),
        tool(
            "gigalean_get_decls_batch",
            "Resolve up to 256 (repo, qualified_name) pairs in a single B-tree lookup with inline source_header, is_private, module, commit_sha, lean_toolchain and snapshot_id.",
            json!({
                "snapshot_id": string,
                "exclude_private": {"type": "boolean"},
                "items": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 256,
                    "items": {
                        "type": "object",
                        "properties": {
                            "repo": string,
                            "qualified_name": string
                        },
                        "required": ["repo", "qualified_name"],
                        "additionalProperties": false
                    }
                }
            }),
            &["items"],
        ),
        tool(
            "gigalean_read_decls",
            "Read Lean headers in a public file. Continue with next_cursor while truncated, or pass after_id (line number) for keyset pagination.",
            json!({
                "repo": string,
                "path": string,
                "cursor": string,
                "after_id": {"type": "integer", "minimum": 0, "maximum": 10000000},
                "max_decls": {"type": "integer", "minimum": 1, "maximum": 1000}
            }),
            &["repo", "path"],
        ),
        tool(
            "gigalean_imports",
            "Resolve a public Lean file's imports to upstream repositories.",
            file.clone(),
            &["repo", "path"],
        ),
        tool(
            "gigalean_megatheorems",
            "Scan a public Lean file for axioms and @[megatheorem] assumptions. This is a syntactic check.",
            file,
            &["repo", "path"],
        ),
        tool(
            "gigalean_leaderboard",
            "Find missing lemmas and unproved assumptions by downstream impact.",
            json!({
                "query": string,
                "repo": string,
                "domain": string,
                "limit": limit,
                "kind": {"type": "string", "enum": ["sorry", "axiom", "megatheorem"]}
            }),
            &[],
        ),
        tool(
            "gigalean_vbm_get_block",
            "Read-only lookup returning a Verified Block Model (VBM) block's T0 cryptographic receipt and minimal pinned dependency slice for local -t0 verification.",
            json!({"block_id": string}),
            &["block_id"],
        ),
        tool(
            "gigalean_lean_to_english",
            "Deterministic zero-LLM Lean 4 to English mathematical statement reader (EST scientific English or STE separate sentences) from raw Lean source or a pinned (repo, path).",
            json!({
                "source": string,
                "repo": string,
                "path": string,
                "declaration": string,
                "register": {"type": "string", "enum": ["est", "ste"]},
                "mode": {"type": "string", "enum": ["declaration", "proposition"]},
                "max_decls": limit
            }),
            &[],
        ),
    ]
});

fn validate_value(value: &Value, schema: &Value) -> bool {
    let valid = match schema["type"].as_str() {
        Some("string") => value.as_str().is_some_and(|s| !s.trim().is_empty()),
        Some("boolean") => value.is_boolean(),
        Some("integer") => {
            let min = schema["minimum"].as_u64().unwrap_or(0);
            let max = schema["maximum"].as_u64().unwrap_or(u64::MAX);
            value.as_u64().is_some_and(|n| n >= min && n <= max)
        }
        Some("array") => {
            let min_items = schema["minItems"].as_u64().unwrap_or(0) as usize;
            let max_items = schema["maxItems"].as_u64().unwrap_or(usize::MAX as u64) as usize;
            let item_schema = &schema["items"];
            value.as_array().is_some_and(|arr| {
                arr.len() >= min_items
                    && arr.len() <= max_items
                    && arr.iter().all(|item| validate_value(item, item_schema))
            })
        }
        Some("object") => {
            let Some(obj) = value.as_object() else {
                return false;
            };
            if let Some(required) = schema["required"].as_array() {
                for req in required {
                    if let Some(k) = req.as_str() {
                        if !obj.contains_key(k) {
                            return false;
                        }
                    }
                }
            }
            let props = &schema["properties"];
            obj.iter()
                .all(|(k, v)| !props[k].is_null() && validate_value(v, &props[k]))
        }
        _ => false,
    };
    valid
        && !schema["enum"]
            .as_array()
            .is_some_and(|choices| !choices.contains(value))
}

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
        if field.is_null() || !validate_value(value, field) {
            bail!("Check the {key} argument for {name} against its tool schema.");
        }
    }
    if matches!(
        name,
        "gigalean_type_search"
            | "gigalean_type_search_batch"
            | "gigalean_hybrid_search"
            | "gigalean_subgoal_retrieve"
    ) {
        arguments.insert("include_upstream".into(), json!(false));
    }
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        system::net::remote_client()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client")
    });
    let message = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    });
    let response = CLIENT
        .post(format!(
            "{}/mcp/v1",
            gigalean_api_url().trim_end_matches('/')
        ))
        .timeout(Duration::from_secs(45))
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
    let reply = crate::alphaxiv::mcp_reply(response, &message, "GigaLean")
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
    let mut args = json!({"query": query, "limit": limit});
    if let Some(domain) = domain {
        args["domain"] = json!(domain);
    }
    let text = call("gigalean_search_papers", &args).await?;
    let mut papers: Vec<Paper> = serde_json::from_str(&text)
        .map_err(|error| anyhow!("Could not read GigaLean paper records: {error}"))?;
    papers.truncate(limit as usize);
    Ok(papers)
}
