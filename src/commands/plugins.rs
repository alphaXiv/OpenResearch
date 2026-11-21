use clap::Subcommand;
use serde_json::json;

use crate::error::Result;
use crate::local::plugins;
use crate::PluginsArgs;

#[derive(Subcommand, Debug)]
pub enum PluginsCommand {
    /// List installed and built-in plugins.
    List,
    /// Install or update a plugin from a local folder, a .zip archive, or a GitHub owner/repo.
    Add {
        /// Local folder path, .zip path, GitHub owner/repo, or HTTPS git URL (append #subdir for monorepos).
        source: String,
    },
    /// Enable a plugin across all agents and views.
    Enable { id: String },
    /// Disable a plugin without removing its files.
    Disable { id: String },
    /// Uninstall a user-installed plugin.
    Remove { id: String },
}

pub async fn run(args: PluginsArgs) -> Result<()> {
    match args.command.unwrap_or(PluginsCommand::List) {
        PluginsCommand::List => {
            let list = tokio::task::spawn_blocking(plugins::list)
                .await
                .map_err(|e| crate::error::anyhow!("plugin task failed: {e}"))?;
            if args.json {
                let rows: Vec<_> = list.iter().map(plugins::plugin_json).collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "plugins": rows }))?
                );
            } else if list.is_empty() {
                println!("No plugins installed.");
            } else {
                for p in list {
                    let state = if p.enabled { "on " } else { "off" };
                    let kind = if p.builtin { "builtin" } else { &p.source };
                    println!("[{state}] {:<20} {:<24} ({kind})", p.id, p.display_name);
                    if !p.description.is_empty() {
                        println!("      {}", p.description);
                    }
                }
            }
            Ok(())
        }
        PluginsCommand::Add { source } => {
            let (saved, replaced) =
                tokio::task::spawn_blocking(move || plugins::install_source(&source)).await??;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "plugin": plugins::plugin_json(&saved),
                        "replaced": replaced,
                    }))?
                );
            } else {
                println!(
                    "✓ {} plugin `{}` ({})",
                    if replaced { "Updated" } else { "Installed" },
                    saved.id,
                    saved.display_name
                );
            }
            Ok(())
        }
        PluginsCommand::Enable { id } => {
            let updated =
                tokio::task::spawn_blocking(move || plugins::set_enabled(&id, true)).await??;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&plugins::plugin_json(&updated))?
                );
            } else {
                println!("✓ Enabled plugin `{}`", updated.id);
            }
            Ok(())
        }
        PluginsCommand::Disable { id } => {
            let updated =
                tokio::task::spawn_blocking(move || plugins::set_enabled(&id, false)).await??;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&plugins::plugin_json(&updated))?
                );
            } else {
                println!("✓ Disabled plugin `{}`", updated.id);
            }
            Ok(())
        }
        PluginsCommand::Remove { id } => {
            let removed_id = id.clone();
            tokio::task::spawn_blocking(move || plugins::remove(&id)).await??;
            if args.json {
                println!("{}", json!({ "ok": true, "id": removed_id }));
            } else {
                println!("✓ Removed plugin `{removed_id}`");
            }
            Ok(())
        }
    }
}
