use clap::Subcommand;
use serde_json::{json, Value};

use crate::commands::up;
use crate::plane::local_plane::ApiClient;
use agents::commands::models::{Connect, Probe};
use agents::profiles::Edit;
use system::error::{anyhow, bail, Result};
use system::output::print_table;

#[derive(Subcommand, Debug)]
pub enum AgentsCommand {
    /// Name a row or pin a logo on it. KEY is a row's key from `orx agents`.
    Label {
        key: String,
        /// The name Settings and the model picker show.
        #[arg(long, conflicts_with = "clear_name")]
        name: Option<String>,
        /// A logo slug from the dashboard's set, such as `openai` or `thinkingmachines`.
        #[arg(long, conflicts_with = "clear_logo")]
        logo: Option<String>,
        /// An emoji for the row's icon.
        #[arg(long)]
        emoji: Option<String>,
        /// The icon's color: gray, red, orange, amber, green, teal, blue, indigo, purple or pink.
        #[arg(long, requires = "emoji")]
        color: Option<String>,
        /// Go back to the row's own name; only agents and providers found on this computer have one.
        #[arg(long)]
        clear_name: bool,
        /// Remove the pinned logo.
        #[arg(long)]
        clear_logo: bool,
    },
    /// Add an OpenAI-compatible endpoint, on this computer or over HTTPS, for OpenCode to run.
    AddEndpoint {
        #[arg(long)]
        name: String,
        /// The address ending in /v1, such as https://example.com/v1 or http://127.0.0.1:1234/v1.
        #[arg(long)]
        url: String,
        /// A model the endpoint lists at /models.
        #[arg(long)]
        model: String,
        /// The model's context window in tokens.
        #[arg(long, default_value_t = 32768)]
        context: usize,
        /// The most tokens the model may output per response, if the endpoint rejects OpenCode's default. 0 goes back to the default.
        #[arg(long)]
        output: Option<usize>,
        /// The endpoint's API key.
        #[arg(long, conflicts_with = "key_env")]
        key: Option<String>,
        /// The environment variable holding the endpoint's API key.
        #[arg(long)]
        key_env: Option<String>,
        /// A logo slug to pin on the new row.
        #[arg(long)]
        logo: Option<String>,
    },
}

pub async fn run(args: crate::AgentsArgs) -> Result<()> {
    let client = ApiClient::discover().await?;
    match args.command {
        None => {
            let rows = rows(&client).await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                print_rows(&rows);
            }
        }
        Some(AgentsCommand::Label {
            key,
            name,
            logo,
            emoji,
            color,
            clear_name,
            clear_logo,
        }) => {
            let edit = Edit {
                name: name.map(Some).or(clear_name.then_some(None)),
                logo: logo.map(Some).or(clear_logo.then_some(None)),
                icon: emoji.map(|emoji| {
                    let mut icon = json!({"emoji": emoji});
                    if let Some(color) = color {
                        icon["color"] = json!(color);
                    }
                    Some(icon)
                }),
            };
            let row = label(&client, &key, edit).await?;
            show(&row, args.json)?;
        }
        Some(AgentsCommand::AddEndpoint {
            name,
            url,
            model,
            context,
            output,
            key,
            key_env,
            logo,
        }) => {
            let key = match key_env {
                Some(var) => std::env::var(&var).map_err(|_| {
                    anyhow!("`{var}` is not set in this environment. Set it, or pass the key with --key.")
                })?,
                None => key.unwrap_or_default(),
            };
            let request = Connect {
                name,
                icon: None,
                probe: Probe {
                    base_url: url,
                    api_key: key,
                },
                model,
                context_window: context,
                output_limit: output,
            };
            let row = add_endpoint(&client, request, logo).await?;
            show(&row, args.json)?;
        }
    }
    Ok(())
}

async fn rows(client: &ApiClient) -> Result<Vec<Value>> {
    let (harnesses, providers, endpoints, ui) = tokio::try_join!(
        client.relay::<agents::commands::ListHarnesses>(
            &(),
            &agents::commands::HarnessQuery {
                refresh: None,
                retry: None,
                harness: None,
            }
        ),
        client.relay::<agents::commands::opencode::ListOpenCodeProviders>(&(), &()),
        client.relay::<agents::commands::models::ListLocalModels>(&(), &()),
        client.relay::<up::ui_state::GetUiState>(&(), &()),
    )?;
    let harness_of = |entry: &Value| {
        entry["id"]
            .as_str()
            .and_then(|id| id.parse::<agents::Harness>().ok())
    };
    let harnesses = harnesses["harnesses"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let opencode = harnesses.iter().find(|entry| {
        harness_of(entry) == Some(agents::Harness::OpenCode) && entry["profile"].is_null()
    });
    let off_providers: Vec<String> = opencode
        .and_then(|entry| serde_json::from_value(entry["offProviders"].clone()).ok())
        .unwrap_or_default();
    let opencode_on = !off_providers
        .iter()
        .any(|off| off == agents::models::routes::FREE_PROVIDER);
    let provider_on =
        |id: &Value| opencode_on && !off_providers.iter().any(|off| id == off.as_str());

    let mut rows = Vec::new();
    for entry in &harnesses {
        let id = entry["id"].as_str().unwrap_or_default();
        let on = entry["off"] != true;
        if let Some(profile) = entry.get("profile") {
            rows.push(row(
                &profile["id"],
                "account",
                &profile["name"],
                on,
                true,
                &profile["logo"],
            ));
        } else if harness_of(entry) == Some(agents::Harness::OpenCode) {
            let name = entry["label"]["name"]
                .as_str()
                .unwrap_or("OpenCode free models");
            let free = opencode_on && ui["opencodeFreeModels"] != false;
            rows.push(row(
                &json!(id),
                "free-models",
                &json!(name),
                free,
                false,
                &entry["label"]["logo"],
            ));
            for found in entry["foundProviders"].as_array().into_iter().flatten() {
                let name = found["label"]["name"]
                    .as_str()
                    .or(found["name"].as_str())
                    .or(found["id"].as_str());
                let mut found_row = row(
                    &json!(format!(
                        "opencode:{}",
                        found["id"].as_str().unwrap_or_default()
                    )),
                    "found-provider",
                    &json!(name),
                    provider_on(&found["id"]),
                    found["removable"] == true,
                    &found["label"]["logo"],
                );
                for field in ["baseUrl", "npm", "sources"] {
                    if !found[field].is_null() {
                        found_row[field] = found[field].clone();
                    }
                }
                rows.push(found_row);
            }
        } else if entry["installed"] == true {
            let name = entry["label"]["name"].as_str().or(entry["name"].as_str());
            let removable = entry["managed"] == true
                && !matches!(
                    harness_of(entry),
                    Some(
                        agents::Harness::ClaudeCode
                            | agents::Harness::Codex
                            | agents::Harness::OpenCode
                    )
                );
            rows.push(row(
                &json!(id),
                "agent",
                &json!(name),
                on,
                removable,
                &entry["label"]["logo"],
            ));
        }
    }
    for provider in providers.as_array().into_iter().flatten() {
        let key = json!(format!(
            "opencode:{}",
            provider["id"].as_str().unwrap_or_default()
        ));
        rows.push(row(
            &key,
            "provider",
            &provider["name"],
            provider_on(&provider["id"]),
            true,
            &provider["logo"],
        ));
    }
    for endpoint in endpoints.as_array().into_iter().flatten() {
        let key = json!(format!(
            "opencode:{}",
            endpoint["id"].as_str().unwrap_or_default()
        ));
        let mut endpoint_row = row(
            &key,
            "endpoint",
            &endpoint["name"],
            provider_on(&endpoint["id"]),
            true,
            &endpoint["logo"],
        );
        endpoint_row["baseUrl"] = endpoint["baseUrl"].clone();
        rows.push(endpoint_row);
    }
    Ok(rows)
}

fn row(key: &Value, kind: &str, name: &Value, on: bool, removable: bool, logo: &Value) -> Value {
    let mut row = json!({"key": key, "name": name, "kind": kind, "on": on, "removable": removable});
    if !logo.is_null() {
        row["logo"] = logo.clone();
    }
    row
}

async fn find(client: &ApiClient, key: &str) -> Result<Value> {
    rows(client)
        .await?
        .into_iter()
        .find(|row| row["key"] == key)
        .ok_or_else(|| anyhow!("No row `{key}`. Run `orx agents` for the keys."))
}

async fn label(client: &ApiClient, key: &str, edit: Edit) -> Result<Value> {
    if edit.name.is_none() && edit.logo.is_none() && edit.icon.is_none() {
        bail!("Pass --name, --logo, --emoji, --clear-name or --clear-logo.");
    }
    client
        .relay::<agents::commands::profiles::EditAgent>(
            &agents::commands::profiles::AgentKeyPath {
                key: key.to_owned(),
            },
            &edit,
        )
        .await?;
    find(client, key).await
}

async fn add_endpoint(client: &ApiClient, request: Connect, logo: Option<String>) -> Result<Value> {
    let added = client
        .invoke::<agents::commands::models::ConnectLocalModel>(&(), &request)
        .await?;
    let id = added
        .model
        .split_once('/')
        .map(|(id, _)| id)
        .ok_or_else(|| {
            anyhow!(
                "The dashboard did not say which endpoint it added. Run `orx agents` to find it."
            )
        })?;
    let key = format!("opencode:{id}");
    match logo {
        Some(logo) => {
            label(
                client,
                &key,
                Edit {
                    logo: Some(Some(logo)),
                    ..Edit::default()
                },
            )
            .await
        }
        None => find(client, &key).await,
    }
}

fn show(row: &Value, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(row)?);
    } else {
        print_rows(std::slice::from_ref(row));
    }
    Ok(())
}

fn print_rows(rows: &[Value]) {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let table: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let detail = match row["baseUrl"].as_str() {
                Some(url) => url.to_string(),
                None => row["sources"]
                    .as_array()
                    .map(|sources| sources.iter().map(text).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default(),
            };
            vec![
                text(&row["key"]),
                text(&row["kind"]),
                if row["on"] == true { "on" } else { "off" }.to_string(),
                text(&row["name"]),
                text(&row["logo"]),
                detail,
            ]
        })
        .collect();
    print_table(&["KEY", "KIND", "ON", "NAME", "LOGO", "DETAIL"], &table);
}
