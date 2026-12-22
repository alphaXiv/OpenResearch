use std::io::Read;

use agents::{plan_gate_decide, plan_gate_subcommand as subcommand};
use system::error::Result;

pub async fn run() -> Result<()> {
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return Ok(());
    }
    if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&input) {
        if let Some(decision) = plan_gate_decide(&payload, readonly_orx) {
            println!("{decision}");
        }
    }
    Ok(())
}

const WHOLE_VERB_READS: &[&str] = &[
    "projects",
    "orgs",
    "runs",
    "logs",
    "tensorboard",
    "metrics",
    "discover",
    "paper",
    "skill",
    "version",
    "feedback",
    "milestone",
];

pub fn readonly_orx(tokens: &[&str], stage: &str) -> bool {
    let mut rest = tokens.iter().skip(1).copied();

    let Some(verb) = subcommand(&mut rest) else {
        return true;
    };

    if WHOLE_VERB_READS.contains(&verb) {
        return true;
    }

    match verb {
        "compute" => {
            use crate::commands::compute::{ComputeCommand, InstructionsCommand, SshConfigCommand};
            use clap::Parser;
            let parsed = crate::Cli::try_parse_from(tokens).map(|cli| cli.command);
            (stage
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '\t' | '-' | '_'))
                && matches!(
                    &parsed,
                    Err(error) if matches!(error.kind(), clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion)
                ))
                || matches!(
                    parsed,
                    Ok(Some(crate::Command::Compute(crate::ComputeArgs {
                        command: None
                            | Some(
                                ComputeCommand::Catalog(_)
                                    | ComputeCommand::Status
                                    | ComputeCommand::Show { .. }
                                    | ComputeCommand::Instructions {
                                        command: InstructionsCommand::Show
                                    }
                                    | ComputeCommand::SshConfig {
                                        command: SshConfigCommand::Show
                                    }
                            ),
                        ..
                    })))
                )
        }
        "agents" => matches!(
            <crate::Cli as clap::Parser>::try_parse_from(tokens).map(|cli| cli.command),
            Ok(Some(crate::Command::Agents(crate::AgentsArgs {
                command: None,
                ..
            })))
        ),
        "project" => matches!(subcommand(&mut rest), Some("view")),
        "research" => matches!(subcommand(&mut rest), Some("stop")),
        "instructions" => matches!(subcommand(&mut rest), None | Some("show")),
        "alphaxiv" => match subcommand(&mut rest) {
            Some("library" | "tools") => true,
            Some("call") => rest.next().is_some_and(|tool| {
                use crate::commands::alphaxiv_mcp::{LIBRARY_READ_TOOLS, RESEARCH_TOOLS};
                RESEARCH_TOOLS.contains(&tool) || LIBRARY_READ_TOOLS.contains(&tool)
            }),
            _ => false,
        },
        "exp" => match subcommand(&mut rest) {
            Some("run") => {
                use clap::Parser;
                matches!(crate::Cli::try_parse_from(tokens), Ok(crate::Cli {
                    command: Some(crate::Command::Exp(crate::ExpArgs {
                        command: crate::ExpCommand::Run(args),
                    })), ..
                }) if args.estimate)
            }
            Some("status" | "wait") => true,
            Some("view") => matches!(subcommand(&mut rest), Some("get" | "show" | "check")),
            Some("desc") => !stage.contains("--set") && !stage.contains("--stdin"),
            _ => false,
        },

        _ => false,
    }
}
