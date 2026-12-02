//! Claude plan-mode gate for read-only shell commands.
//!
//! Claude Code's `--permission-mode plan` auto-approves its built-in read-only
//! tools (file reads, `grep`, …) but treats an arbitrary `Bash(orx …)` as a
//! write it must gate — and headless `--print` can't answer that prompt, so the
//! call just fails. That breaks planning, because the agent plans by
//! *inspecting* prior runs and logs via read-only `orx`
//! subcommands — and by reading experiment code that often lives only on git
//! branches (`git show <ref>:<file>`, `git ls-tree`), typically piped through
//! `head`/`grep` with a `2>&1`.
//!
//! The fix is a `PreToolUse` hook (wired only in plan mode — see
//! `claude::write_plan_settings`) that runs `orx plan-gate`: it reads the hook's
//! JSON off stdin, and if the tool is a Bash call invoking a *read-only*
//! command it prints an `"allow"` decision so the command runs. For anything
//! else — a write/launch `orx` verb (`exp run`, `instance`, `create-*`, …), a
//! git write, an unknown program, or an unparseable command — it stays silent
//! (exit 0, no stdout), so plan mode's normal gating applies and launches
//! remain blocked until the user approves the plan.
//!
//! Classification is deliberately *allowlist-only*: an unknown or ambiguous
//! command is treated as NOT read-only (gated), so a newly added write verb
//! can never leak through by default. The flip side is a maintenance
//! obligation: the `orx` allowlist is a hand-kept mirror of the read-only
//! verbs in `main.rs`'s `Command` enum. A newly added *read* verb stays gated
//! until it's added here — `readonly_verbs_are_real_commands` guards against a
//! rename silently un-gating nothing, but adding a new read verb is a manual
//! step (there's a pointer comment on the `Command` enum).

use serde_json::{json, Value};

/// Top-level `orx` verbs that never change the project in any form (no
/// subcommand can turn them into a write). Kept in lockstep with `main.rs`'s `Command`
/// enum; `readonly_verbs_are_real_commands` guards against a rename.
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
    // Posts a background report to the OpenResearch API; gating it would show an approval card.
    "feedback",
    // Writes only the status report orx keeps for the user, never the project.
    "milestone",
];

/// Shell no-ops allowed as glue between read-only segments in a batch —
/// separators and labels the planning agent prints, e.g. `echo ====`. They take
/// arbitrary args but can't have a side effect here (redirection/substitution
/// are rejected before we get this far), so a program-name match is enough.
const READONLY_GLUE: &[&str] = &["echo", "true", ":"];

/// Programs a read-only producer may pipe into: pure stream consumers that
/// never write without a redirect (and redirects are rejected per-token).
/// Deliberately excluded: `tee` (writes files), `xargs` (spawns commands),
/// `sed`/`awk` (in-place edits, `w`/`system()` escape hatches).
const PURE_CONSUMERS: &[&str] = &[
    "head", "tail", "grep", "egrep", "fgrep", "wc", "cat", "sort", "uniq", "cut", "tr", "nl",
    "column",
];

/// `git` verbs that are read-only in every arg form, subject to the argument
/// guards in [`is_readonly_git`] (`--output` writes a file from `log`/`show`/
/// `diff`; `-O`/`--open-files-in-pager` executes a pager from `grep`).
/// Verbs with mixed read/write forms (`branch`, `tag`, `stash`, `remote`,
/// `worktree`, `reflog`) are handled conditionally; `config` is excluded
/// entirely (its read/write grammar is too fiddly to classify safely).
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

    // Only Bash calls carry a shell command to inspect; every other tool defers.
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

/// True iff `command` is a read-only inspection that plan mode may run.
///
/// A single read-only invocation (`orx <read-verb>`, `git <read-verb>`, a pure
/// consumer, or glue) is allowed. So is a *sequence* of them joined by `;` or
/// `&&` — the batching the planning agent uses to fetch several nodes in one
/// call, e.g. `orx exp desc A; echo ====; orx exp desc B` — and a *pipeline*
/// whose first stage is a read-only producer and every later stage a pure
/// consumer, e.g. `git log --oneline | head -20` or `orx runs 2>&1 | grep err`.
/// The whole line is allowed only if **every** segment and **every** pipeline
/// stage independently passes; one unknown or write stage gates the entire
/// command (allowlist-only). This keeps the security property: a read-only
/// prefix can never smuggle a write through as a later segment or stage.
///
/// Only `;` and `&&` are recognized as separators and `|` as a pipe.
/// Redirection (`>`/`<`), backticks, `$(…)`, background `&`, and newlines are
/// rejected — with one carve-out: a standalone `2>&1` token (stderr-merge into
/// the pipe) is dropped before the check, since agents habitually write
/// `cmd 2>&1 | head` and the merge itself has no side effect.
///
/// The split is not quote-aware, so a separator *inside* a quoted argument
/// (e.g. `orx logs "name && status"`) is still treated as a separator
/// and gates the line. This over-gates rather than under-allows — it fails
/// safe — so such a command just falls back to plan mode's normal gate; run it
/// outside a batch to have it auto-allowed.
///
/// `pub` because the MCP permission bridge reuses the same classifier for its
/// auto-allow policy.
pub fn command_is_readonly(command: &str) -> bool {
    let command = command.trim();

    // Metacharacters no per-stage scan can make safe: command substitution can
    // run anything even inside an argument, `<` reads arbitrary files into a
    // command we didn't classify, and multi-line scripts defeat the splitter.
    if command.contains(['`', '<', '\n']) || command.contains("$(") {
        return false;
    }

    // Split on the two sequencing separators. Splitting on `&&` first, then `;`,
    // yields the individual segments; each must stand on its own as read-only.
    command
        .split("&&")
        .flat_map(|part| part.split(';'))
        .all(is_readonly_segment)
}

/// True iff a single command segment (no `;`/`&&` separators) is a read-only
/// pipeline: a read-only producer optionally piped through pure consumers.
/// Empty/whitespace segments (from a leading/trailing/doubled separator) are
/// shell no-ops and allowed, matching the shell's own tolerance for `orx runs;`.
fn is_readonly_segment(segment: &str) -> bool {
    let segment = segment.trim();
    if segment.is_empty() {
        return true;
    }

    let mut stages = segment.split('|');
    // `split` always yields at least one item.
    let first = stages.next().unwrap_or_default();
    if !is_readonly_producer(first) {
        return false;
    }
    // Every later stage must be a pure consumer. An empty stage means `||`,
    // `| |`, or a trailing pipe — never legitimate read-only batching.
    stages.all(|stage| match stage_tokens(stage) {
        Some(tokens) if !tokens.is_empty() => is_pure_consumer(&tokens),
        _ => false,
    })
}

/// Tokenize one pipeline stage. Drops standalone `2>&1` tokens (a harmless
/// stderr-merge), then rejects the stage (`None`) if any remaining token still
/// carries `>` or `&` — the segment split consumed every `&&`, so a surviving
/// `&` is background execution or a malformed `&&&`, and any `>` is
/// redirection.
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

/// True iff a pipeline's first stage is read-only: glue, a read-only `orx`
/// invocation, a read-only `git` invocation, or a pure consumer (so `wc -l f`
/// or `head -50 f` stand alone too).
fn is_readonly_producer(stage: &str) -> bool {
    let Some(tokens) = stage_tokens(stage) else {
        return false;
    };
    // The program is the first token. Reject a leading env-assignment or any
    // unlisted program.
    let Some(&program) = tokens.first() else {
        return false; // empty first stage: `| head` — not a real pipeline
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

/// True iff the stage runs one of the [`PURE_CONSUMERS`]. Args are arbitrary:
/// redirection/substitution/background were already rejected per-token, and
/// none of these programs writes without a redirect, bar the two that take an
/// output file as an argument.
fn is_pure_consumer(tokens: &[&str]) -> bool {
    let Some((program, args)) = tokens.split_first() else {
        return false;
    };
    match *program {
        // `-o`/`--output` writes a file and `--compress-program` runs one. Any
        // short cluster holding `o` and any `--o…`/`--co…` abbreviation gates.
        "sort" => !args.iter().any(|arg| {
            arg.starts_with("--o")
                || arg.starts_with("--co")
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('o'))
        }),
        // A second operand is the file it writes.
        "uniq" => args.iter().filter(|arg| !arg.starts_with('-')).count() <= 1,
        program => PURE_CONSUMERS.contains(&program),
    }
}

/// True iff a tokenized `orx …` invocation is read-only. `stage` is the raw
/// stage text, kept for the `--set`/`--stdin` substring scan (those flags only
/// appear on the write form of `exp desc`, so a whole-stage
/// scan is a sound discriminator).
fn is_readonly_orx(tokens: &[&str], stage: &str) -> bool {
    let mut rest = tokens.iter().skip(1).copied();

    // First non-flag token after the binary is the top-level verb.
    let Some(verb) = subcommand(&mut rest) else {
        // Bare `orx` (or only flags): prints usage — harmless and read-only.
        return true;
    };

    if WHOLE_VERB_READS.contains(&verb) {
        // No subcommand can turn these into a write.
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
        // Verbs with a write subcommand: allow only the read-only subcommand(s).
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
            // Pure reads.
            Some("status" | "wait") => true,
            // A view is read and checked against a run freely; saving one changes the node.
            Some("view") => matches!(subcommand(&mut rest), Some("get" | "show" | "check")),
            // `desc` views the node's notes, but writes them with
            // `--set`/`--stdin`. Allow only the read form.
            Some("desc") => !stage.contains("--set") && !stage.contains("--stdin"),
            _ => false,
        },

        // Everything else — create-*, instance, login/logout, install-skills,
        // update, serve, supervise, up, and any unrecognized future verb — is
        // gated. Allowlist-only: unknown ⇒ not read-only.
        _ => false,
    }
}

/// True iff a tokenized `git …` invocation is read-only. Allowlist-only, with
/// argument guards on the escape hatches a read verb can carry.
fn is_readonly_git(tokens: &[&str]) -> bool {
    // Global flags between `git` and the verb: only the harmless pager/cwd
    // ones. Anything else — `-c key=val`, `--exec-path`, `--git-dir`,
    // `--config-env`, … — can change what git *executes* (pager, alias, and
    // hook overrides are arbitrary-command vectors), so it gates.
    let mut i = 1;
    while i < tokens.len() && tokens[i].starts_with('-') {
        match tokens[i] {
            "-P" | "--no-pager" => i += 1,
            "-C" => i += 2, // consumes its <path> argument
            _ => return false,
        }
    }
    let Some(&verb) = tokens.get(i) else {
        // Bare `git` prints usage, but there's no reason to batch it — gate.
        return false;
    };
    let args = &tokens[i + 1..];

    if GIT_WHOLE_VERB_READS.contains(&verb) {
        // The write escapes a read verb can carry: `--output[=<file>]` writes a
        // file from log/show/diff, and grep's `-O`/`--open-files-in-pager`
        // executes an arbitrary pager.
        return !args
            .iter()
            .any(|a| a.starts_with("--output") || a.starts_with("-O") || a.starts_with("--open-"));
    }

    // A positional arg on `branch`/`tag` creates unless a list-query flag makes
    // positionals mean patterns; the write flags always gate.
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

        // Everything else — commit, push, checkout, fetch, config, … — gates.
        _ => false,
    }
}

/// The next non-flag token, read as a subcommand name.
fn subcommand<'a>(tokens: &mut impl Iterator<Item = &'a str>) -> Option<&'a str> {
    tokens.find(|t| !t.starts_with('-'))
}
