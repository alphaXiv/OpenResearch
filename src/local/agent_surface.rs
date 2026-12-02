//! `orx agent-surface FILE`: everything orx gives agents (the playbook, skills, slash
//! prompts, fixed prompts, the CLI and MCP tools) as JSON, for `scripts/agent-surface.mjs`.

use anyhow::Context;
use clap::CommandFactory;
use serde_json::{json, Value};

use super::agent_skills::{self, SkillSet};
use super::model::LocalProject;
use super::opencode::{playbook_md, ProjectState};

fn sample_project() -> LocalProject {
    LocalProject {
        id: "proj_test".into(),
        name: "Test Project".into(),
        slug: "test-project".into(),
        github_owner: "acme".into(),
        github_repo: "widget".into(),
        github_sync_enabled: true,
        baseline_branch: "main".into(),
        repo_path: "/tmp/nonexistent".into(),
        run_command: None,
        paper_id: None,
        icon: None,
        proposal: None,
        created_at: 0,
        updated_at: 0,
    }
}

/// Prompts sent or installed as written.
fn fixed_prompts() -> Vec<(String, String)> {
    [
        ("chat-format.md", super::opencode::CHAT_FORMAT),
        ("orx skill", crate::commands::skill::SKILL_MD),
        ("global orx skill", super::harness::CLAUDE_SKILL),
        ("Codex /orx prompt", super::harness::CODEX_PROMPT),
        (
            "alphaXiv MCP instructions",
            crate::commands::alphaxiv_mcp::INSTRUCTIONS,
        ),
        (
            "compaction system prompt",
            super::chat::COMPACT_SYSTEM_PROMPT,
        ),
        ("starter system prompt", super::starter::SYSTEM_PROMPT),
    ]
    .map(|(label, text)| (label.into(), text.into()))
    .into()
}

const PLACEHOLDER: &str = "PLACEHOLDER";

/// What follows `orx` in each code span and line that runs it.
fn orx_spans(text: &str) -> impl Iterator<Item = &str> {
    text.split('`')
        .chain(text.lines())
        .filter_map(|s| s.trim().strip_prefix("orx"))
        .filter(|span| span.is_empty() || span.starts_with(char::is_whitespace))
}

/// Expands a documented command line into concrete argument vectors: `<placeholder>`
/// becomes one argument, each `[optional]` or `(choice)` group is included, a
/// `|` inside a group or a `move/archive` word yields one variant per choice,
/// and a trailing `# comment`, `> redirect` or `\` continuation is dropped.
fn command_variants(span: &str) -> Vec<Vec<String>> {
    let mut line = String::new();
    let mut in_placeholder = false;
    for c in span
        .replace("\\|", "|")
        .replace("...", "")
        .replace('…', "")
        .chars()
    {
        match c {
            '<' if !in_placeholder => {
                in_placeholder = true;
                line.push_str(PLACEHOLDER);
            }
            '>' if in_placeholder => in_placeholder = false,
            _ if !in_placeholder => line.push(c),
            _ => {}
        }
    }
    let line = line.split(" #").next().unwrap();
    let line = line.split(" >").next().unwrap();
    let line = line.trim().trim_end_matches('\\');

    let mut variants = vec![line.to_owned()];
    while let Some(open) = variants[0].rfind(['[', '(']) {
        variants = variants
            .iter()
            .flat_map(|v| {
                let close = open + v[open..].find([']', ')']).expect("unclosed group");
                let (head, tail) = (&v[..open], &v[close + 1..]);
                v[open + 1..close]
                    .split('|')
                    .map(move |choice| format!("{head}{}{tail}", choice.trim()))
                    .collect::<Vec<_>>()
            })
            .collect();
    }

    variants
        .iter()
        .flat_map(|v| {
            let words = shell_words(v);
            let alternatives = words.iter().position(|w| {
                w.contains('/')
                    && w.split('/')
                        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase()))
            });
            match alternatives {
                Some(i) => words[i]
                    .split('/')
                    .map(|choice| {
                        let mut words = words.clone();
                        words[i] = choice.to_owned();
                        words
                    })
                    .collect(),
                None => vec![words],
            }
        })
        .collect()
}

fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// Writes what agents are given as JSON to `path`.
pub(crate) fn write(path: &std::path::Path) -> anyhow::Result<()> {
    use crate::commands::alphaxiv_mcp::{LIBRARY_READ_TOOLS, RESEARCH_TOOLS, WRITE_TOOLS};
    use crate::commands::up::agent_tools;

    let tools = agent_tools::tools("claude");
    let alphaxiv: Vec<Value> = [
        ("research", RESEARCH_TOOLS),
        ("library", LIBRARY_READ_TOOLS),
        ("write", WRITE_TOOLS),
    ]
    .into_iter()
    .flat_map(|(access, names)| {
        names
            .iter()
            .map(move |name| json!({ "name": name, "access": access }))
    })
    .collect();

    let full = agent_skills::skills(SkillSet::Full);
    let playbook = playbook_md(&sample_project(), &ProjectState::default());
    let mut prompts = vec![json!({ "label": "playbook", "content": playbook })];
    let mut texts = vec![("playbook".to_owned(), playbook)];
    for slash in super::skills::CATALOG {
        let label = format!("/{}", slash.name);
        if let Some(skill) = full.iter().find(|skill| skill.content == slash.template) {
            prompts.push(json!({ "label": label, "expands": skill.name }));
            continue;
        }
        let text = super::skills::instructions(slash.name, true, true)
            .with_context(|| format!("/{} has no instructions", slash.name))?;
        prompts.push(json!({ "label": label, "content": text }));
        texts.push((label, text));
    }
    for (label, text) in fixed_prompts() {
        prompts.push(json!({ "label": label, "content": text }));
        texts.push((label, text));
    }
    texts.push(("orx MCP tools".to_owned(), tools.to_string()));

    let local: Vec<&str> = agent_skills::skills(SkillSet::Local)
        .iter()
        .map(|skill| skill.name)
        .collect();
    let mut skills = Vec::new();
    for skill in full {
        texts.push((skill.name.to_owned(), skill.content.to_owned()));
        texts.push((skill.name.to_owned(), skill.description()));
        // Scripts and templates are run or copied, not read.
        let docs = skill.resources.iter().filter(|r| r.path.ends_with(".md"));
        let mut resources = Vec::new();
        for resource in docs {
            texts.push((
                format!("{}/{}", skill.name, resource.path),
                resource.content.to_owned(),
            ));
            resources.push(json!({ "path": resource.path, "content": resource.content }));
        }
        skills.push(json!({
            "name": skill.name,
            "description": skill.description(),
            "content": skill.content,
            "inLocalSet": local.contains(&skill.name),
            "resources": resources,
        }));
    }

    let root = crate::Cli::command();
    let mut mentions = Vec::new();
    for (label, text) in &texts {
        for span in orx_spans(text) {
            let variants = command_variants(span);
            let Some(first) = variants.first() else {
                continue;
            };

            let mut command = &root;
            let mut path = Vec::new();
            for word in first {
                if let Some(sub) = command.find_subcommand(word) {
                    path.push(sub.get_name().to_owned());
                    command = sub;
                }
            }

            let mut flags: Vec<&str> = variants
                .iter()
                .flatten()
                .filter(|word| word.starts_with('-'))
                .map(|word| word.split('=').next().unwrap())
                .collect();
            flags.sort();
            flags.dedup();
            mentions.push(json!({ "text": label, "command": path.join(" "), "flags": flags }));
        }
    }

    let surface = json!({
        "mcp": {
            "approve": crate::commands::mcp::approve_tool(),
            "tools": tools,
            "antigravityTools": agent_tools::tools("antigravity"),
            "alphaxiv": alphaxiv,
        },
        "cli": command_json(&root, ""),
        "mentions": mentions,
        "prompts": prompts,
        "skills": skills,
    });
    std::fs::write(path, serde_json::to_vec_pretty(&surface)?)
        .with_context(|| format!("Could not write {}", path.display()))
}

fn command_json(command: &clap::Command, parent: &str) -> Value {
    let path = if command.get_name() == "orx" {
        String::new()
    } else {
        format!("{parent} {}", command.get_name()).trim().to_owned()
    };
    let args: Vec<Value> = command
        .get_arguments()
        .filter(|arg| !matches!(arg.get_id().as_str(), "help" | "version"))
        .map(|arg| {
            let values: Vec<String> = arg
                .get_possible_values()
                .iter()
                .filter(|value| !value.is_hide_set())
                .map(|value| value.get_name().to_owned())
                .collect();
            json!({
                "id": arg.get_id().as_str(),
                "long": arg.get_long(),
                "short": arg.get_short().map(String::from),
                "aliases": arg.get_all_aliases().unwrap_or_default(),
                "help": arg.get_help().map(std::string::ToString::to_string),
                "hidden": arg.is_hide_set(),
                "required": arg.is_required_set(),
                "positional": arg.is_positional(),
                "values": values,
            })
        })
        .collect();
    let subcommands: Vec<Value> = command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .map(|sub| command_json(sub, &path))
        .collect();
    json!({
        "name": command.get_name(),
        "path": path,
        "about": command.get_about().map(std::string::ToString::to_string),
        "longAbout": command.get_long_about().map(std::string::ToString::to_string),
        "aliases": command.get_all_aliases().collect::<Vec<_>>(),
        "hidden": command.is_hide_set(),
        "args": args,
        "subcommands": subcommands,
    })
}
