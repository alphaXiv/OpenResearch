use std::borrow::Cow;

use serde_json::Value;

use crate::acp::Turn;
use crate::api::WirePart;

pub(super) const ERROR_MARKER: &str = "Agent execution terminated due to error.";
const RETRY_NOTICE: &str = "Model produced invalid output.";
const HOOK_NOTICE: &str = "A pre-tool hook changed the arguments of this tool call before it ran.";

pub(super) fn take_notices(ctx: &mut Turn<'_>) -> bool {
    let last_text = ctx
        .sink
        .parts()
        .iter()
        .rposition(|part| part.kind == "text");
    let is_notice = |line: &str, notice: &str| {
        let line = line.trim();
        line.strip_prefix('⚠').map_or(line, str::trim_start) == notice
    };

    let mut gave_up = false;
    let mut edits = Vec::new();
    for (index, part) in ctx.sink.parts().iter().enumerate() {
        let Some(text) = part.text.as_deref().filter(|_| part.kind == "text") else {
            continue;
        };
        let kept = text
            .lines()
            .filter(|line| {
                ![ERROR_MARKER, RETRY_NOTICE]
                    .iter()
                    .any(|notice| is_notice(line, notice))
            })
            .collect::<Vec<_>>()
            .join("\n");
        if kept.trim() != text.trim() {
            gave_up |=
                Some(index) == last_text && text.lines().any(|line| is_notice(line, ERROR_MARKER));
            edits.push((part.id.clone(), kept.trim().to_string()));
        }
    }
    apply_text_edits(ctx, edits);
    gave_up
}

pub fn without_hook_notice(output: &str) -> String {
    let mut kept = String::with_capacity(output.len());
    let mut after_notice = false;
    for line in output.split_inclusive('\n') {
        let notice = line.trim_start().starts_with(HOOK_NOTICE);
        let dropped = notice || (after_notice && line.trim().is_empty());
        if !dropped {
            kept.push_str(line);
        }
        after_notice = notice;
    }
    kept
}

pub fn normalize_tool<'a>(name: &'a str, params: Option<&Value>) -> (Cow<'a, str>, Option<Value>) {
    for server in ["orx", "alphaxiv"] {
        if let Some(tool) = name
            .strip_prefix("mcp_")
            .and_then(|name| name.strip_prefix(server))
            .and_then(|name| name.strip_prefix('_'))
        {
            return (format!("mcp__{server}__{tool}").into(), params.cloned());
        }
    }
    let (tool, aliases): (&str, &[(&str, &str)]) = match name {
        "invoke_subagent" => ("task", &[("Role", "description")]),
        "run_command" => ("Bash", &[("CommandLine", "command"), ("Cwd", "cwd")]),
        "view_file" => ("Read", &[("AbsolutePath", "file_path")]),
        "read_file" => ("Read", &[("Path", "file_path")]),
        "write_file" => ("Write", &[("Path", "file_path"), ("Content", "content")]),
        "edit_file" => (
            "Edit",
            &[
                ("Path", "file_path"),
                ("Target", "old_string"),
                ("Replacement", "new_string"),
            ],
        ),
        "write_to_file" => (
            "Write",
            &[("TargetFile", "file_path"), ("CodeContent", "content")],
        ),
        "replace_file_content" | "multi_replace_file_content" => {
            ("Edit", &[("TargetFile", "file_path")])
        }
        "list_dir" => ("Glob", &[("DirectoryPath", "path")]),
        "grep_search" | "code_search" => ("Grep", &[("Query", "pattern"), ("SearchPath", "path")]),
        "find_by_name" => (
            "Glob",
            &[("Pattern", "pattern"), ("SearchDirectory", "path")],
        ),
        "read_url_content" => ("WebFetch", &[("Url", "url")]),
        "search_web" => ("WebSearch", &[]),
        "ask_question" => ("AskUserQuestion", &[]),
        _ => (name, &[]),
    };
    let mut input = params.cloned();
    if let Some(object) = input.as_mut().and_then(Value::as_object_mut) {
        for &(native, normalized) in aliases {
            if let Some(value) = object.get(native).cloned() {
                object.insert(normalized.into(), value);
            }
        }
    }
    (tool.into(), input)
}

pub(super) fn drop_question_fallback(ctx: &mut Turn<'_>) {
    let parts: &[WirePart] = ctx.sink.parts();
    let asks =
        |part: &WirePart| part.kind == "tool" && part.tool.as_deref() == Some("AskUserQuestion");
    let Some(first) = parts.iter().position(asks) else {
        return;
    };
    let after = &parts[first..];
    let asked: Vec<&Value> = after
        .iter()
        .filter(|part| asks(part))
        .filter_map(|part| part.state.as_ref()?.input.as_ref()?["questions"].as_array())
        .flatten()
        .collect();
    let is_fallback_line = |line: &str| {
        let line = line.trim();
        let option = line
            .strip_prefix("- [")
            .and_then(|rest| rest.split_once("] "))
            .filter(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .map(|(_, option)| option);
        line.is_empty()
            || asked.iter().any(|question| {
                question["question"].as_str() == Some(line)
                    || option.is_some_and(|option| {
                        question["options"].as_array().is_some_and(|options| {
                            options.iter().any(|item| item.as_str() == Some(option))
                        })
                    })
            })
    };
    let edits = after
        .iter()
        .filter(|part| part.kind == "text")
        .filter_map(|part| {
            let text = part.text.as_deref()?;
            let kept = text
                .lines()
                .skip_while(|line| is_fallback_line(line))
                .collect::<Vec<_>>()
                .join("\n");
            (kept.trim() != text.trim()).then(|| (part.id.clone(), kept.trim().to_string()))
        })
        .collect();
    apply_text_edits(ctx, edits);
}

fn apply_text_edits(ctx: &mut Turn<'_>, edits: Vec<(String, String)>) {
    for (id, kept) in edits {
        if kept.is_empty() {
            ctx.sink.parts().retain(|part| part.id != id);
        } else {
            ctx.sink.upsert(WirePart::text(&id, kept));
        }
    }
}
