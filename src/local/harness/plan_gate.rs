use serde_json::{json, Value};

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

const READONLY_GLUE: &[&str] = &["echo", "true", ":"];

/// Programs a read-only producer may pipe into: pure stream consumers that
/// never write without a redirect (and redirects are rejected per-token).
/// Deliberately excluded: `tee` (writes files), `xargs` (spawns commands),
/// `sed`/`awk` (in-place edits, `w`/`system()` escape hatches).
const PURE_CONSUMERS: &[&str] = &[
    "head", "tail", "grep", "egrep", "fgrep", "wc", "cat", "sort", "uniq", "cut", "tr", "nl",
    "column",
];

const GIT_WHOLE_VERB_READS: &[&str] = &[
    "status",
    "log",
    "show",
    "diff",
    "grep",
    "ls-tree",
    "ls-files",
    "rev-parse",
    "rev-list",
    "cat-file",
    "blame",
    "shortlog",
    "describe",
    "name-rev",
    "merge-base",
    "show-ref",
    "for-each-ref",
    "count-objects",
    "diff-tree",
    "whatchanged",
];

/// Decide whether a `PreToolUse` hook payload describes a read-only command
/// that plan mode should let through. Returns the JSON to print on stdout (an
/// `allow`/`ask` decision) or `None` to stay silent and defer to plan mode's
/// default gating.
///
/// The payload shape is Claude Code's hook contract: `tool_name` names the tool
/// and `tool_input.command` carries the Bash command line.
///
/// ExitPlanMode gets an explicit `ask`: headless plan mode **self-approves**
/// the call otherwise ("User has approved exiting plan mode", nobody asked —
/// verified on claude 2.1.197), letting the model exit plan mode and edit
/// files without the user's say. `ask` routes it to the permission prompt tool
/// (the `orx mcp` bridge), which surfaces the plan card and blocks until
/// the user answers; without a bridge configured, `ask` in headless denies —
/// still strictly better than self-approval.
pub fn decide(payload: &Value) -> Option<Value> {
    let tool_name = payload.get("tool_name").and_then(Value::as_str)?;

    if tool_name == "ExitPlanMode" {
        return Some(json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "ask",
                "permissionDecisionReason":
                    "plan approval is the user's decision",
            }
        }));
    }

    if tool_name != "Bash" {
        return None;
    }
    let command = payload
        .pointer("/tool_input/command")
        .and_then(Value::as_str)?;

    if !command_is_readonly(command) {
        return None;
    }

    Some(json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "permissionDecisionReason":
                "read-only inspection is allowed during plan mode",
        }
    }))
}

pub fn command_is_readonly(command: &str) -> bool {
    let command = command.trim();

    if command.contains(['`', '<', '\n']) || command.contains("$(") {
        return false;
    }

    command
        .split("&&")
        .flat_map(|part| part.split(';'))
        .all(is_readonly_segment)
}

fn is_readonly_segment(segment: &str) -> bool {
    let segment = segment.trim();
    if segment.is_empty() {
        return true;
    }

    let mut stages = segment.split('|');
    let first = stages.next().unwrap_or_default();
    if !is_readonly_producer(first) {
        return false;
    }
    stages.all(|stage| match stage_tokens(stage) {
        Some(tokens) if !tokens.is_empty() => is_pure_consumer(&tokens),
        _ => false,
    })
}

fn stage_tokens(stage: &str) -> Option<Vec<&str>> {
    let mut tokens = Vec::new();
    for token in stage.split_whitespace() {
        if token == "2>&1" {
            continue;
        }
        if token.contains(['>', '&']) {
            return None;
        }
        tokens.push(token);
    }
    Some(tokens)
}

fn is_readonly_producer(stage: &str) -> bool {
    let Some(tokens) = stage_tokens(stage) else {
        return false;
    };
    let Some(&program) = tokens.first() else {
        return false;
    };
    if READONLY_GLUE.contains(&program) {
        return true;
    }
    if program == "orx" || program.ends_with("/orx") {
        return is_readonly_orx(&tokens, stage);
    }
    if program == "git" || program.ends_with("/git") {
        return is_readonly_git(&tokens);
    }
    is_pure_consumer(&tokens)
}

fn is_pure_consumer(tokens: &[&str]) -> bool {
    let Some((program, args)) = tokens.split_first() else {
        return false;
    };
    match *program {
        "sort" => !args.iter().any(|arg| {
            arg.starts_with("--o")
                || arg.starts_with("--co")
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('o'))
        }),
        "uniq" => args.iter().filter(|arg| !arg.starts_with('-')).count() <= 1,
        program => PURE_CONSUMERS.contains(&program),
    }
}

fn is_readonly_orx(tokens: &[&str], stage: &str) -> bool {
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

fn is_readonly_git(tokens: &[&str]) -> bool {
    // Global flags between `git` and the verb: only the harmless pager/cwd
    // ones. Anything else — `-c key=val`, `--exec-path`, `--git-dir`,
    // `--config-env`, … — can change what git *executes* (pager, alias, and
    // hook overrides are arbitrary-command vectors), so it gates.
    let mut i = 1;
    while i < tokens.len() && tokens[i].starts_with('-') {
        match tokens[i] {
            "-P" | "--no-pager" => i += 1,
            "-C" => i += 2,
            _ => return false,
        }
    }
    let Some(&verb) = tokens.get(i) else {
        return false;
    };
    let args = &tokens[i + 1..];

    if GIT_WHOLE_VERB_READS.contains(&verb) {
        return !args
            .iter()
            .any(|a| a.starts_with("--output") || a.starts_with("-O") || a.starts_with("--open-"));
    }

    let has_positional = |args: &[&str]| args.iter().any(|a| !a.starts_with('-'));
    let has_flag = |args: &[&str], flags: &[&str]| {
        args.iter().any(|a| {
            flags
                .iter()
                .any(|f| a == f || a.starts_with(&format!("{f}=")))
        })
    };

    match verb {
        "branch" => {
            const WRITES: &[&str] = &[
                "-d",
                "-D",
                "-m",
                "-M",
                "-c",
                "-C",
                "-f",
                "-u",
                "--delete",
                "--move",
                "--copy",
                "--force",
                "--edit-description",
                "--set-upstream-to",
                "--unset-upstream",
                "--create-reflog",
                "--track",
                "--no-track",
            ];
            const LISTS: &[&str] = &[
                "--list",
                "--show-current",
                "--contains",
                "--no-contains",
                "--merged",
                "--no-merged",
                "--points-at",
            ];
            !has_flag(args, WRITES) && (!has_positional(args) || has_flag(args, LISTS))
        }
        "tag" => {
            const WRITES: &[&str] = &[
                "-a",
                "-s",
                "-u",
                "-F",
                "-m",
                "-d",
                "-f",
                "-e",
                "--annotate",
                "--sign",
                "--file",
                "--message",
                "--delete",
                "--force",
                "--edit",
            ];
            const LISTS: &[&str] = &[
                "-l",
                "--list",
                "--contains",
                "--no-contains",
                "--merged",
                "--no-merged",
                "--points-at",
            ];
            !has_flag(args, WRITES) && (!has_positional(args) || has_flag(args, LISTS))
        }
        "stash" => matches!(subcommand(&mut args.iter().copied()), Some("list" | "show")),
        "remote" => matches!(
            subcommand(&mut args.iter().copied()),
            None | Some("show") | Some("get-url")
        ),
        "worktree" => matches!(subcommand(&mut args.iter().copied()), Some("list")),
        "reflog" => matches!(subcommand(&mut args.iter().copied()), None | Some("show")),

        _ => false,
    }
}

fn subcommand<'a>(tokens: &mut impl Iterator<Item = &'a str>) -> Option<&'a str> {
    tokens.find(|t| !t.starts_with('-'))
}
