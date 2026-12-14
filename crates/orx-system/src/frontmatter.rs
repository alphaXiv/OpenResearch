use crate::error::{anyhow, Result};

const MAX_DESCRIPTION_LEN: usize = 2048;

pub struct Frontmatter {
    pub name: String,
    pub description: String,
}

pub fn parse_frontmatter(content: &str) -> Result<Frontmatter> {
    parse_frontmatter_with_name(content, None)
}

pub fn parse_frontmatter_with_name(
    content: &str,
    fallback_name: Option<&str>,
) -> Result<Frontmatter> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let after_open = content
        .strip_prefix("---")
        .and_then(|r| r.strip_prefix('\n').or_else(|| r.strip_prefix("\r\n")))
        .ok_or_else(|| anyhow!("SKILL.md must open with a `---` frontmatter block"))?;
    let end = after_open
        .find("\n---")
        .ok_or_else(|| anyhow!("SKILL.md frontmatter is not closed with `---`"))?;
    let block = &after_open[..end];

    let mut name = None;
    let mut description = None;
    let lines: Vec<&str> = block.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let Some((key, rest)) = top_level_key(lines[i]) else {
            i += 1;
            continue;
        };
        i += 1;
        if key != "name" && key != "description" {
            continue;
        }
        let mut continuation: Vec<&str> = Vec::new();
        while i < lines.len() && top_level_key(lines[i]).is_none() && !is_comment(lines[i]) {
            continuation.push(lines[i].trim());
            i += 1;
        }
        let value = parse_scalar(&join_value(rest.trim(), &continuation));
        if key == "name" {
            name = Some(value);
        } else {
            description = Some(value);
        }
    }

    let name = name
        .or_else(|| fallback_name.map(str::to_owned))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("SKILL.md frontmatter is missing a `name:` field"))?;
    let mut description = description
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("SKILL.md frontmatter is missing a `description:` field"))?;
    if description.chars().count() > MAX_DESCRIPTION_LEN {
        description = description.chars().take(MAX_DESCRIPTION_LEN).collect();
    }
    Ok(Frontmatter { name, description })
}

fn is_comment(line: &str) -> bool {
    line.starts_with('#')
}

fn top_level_key(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(char::is_whitespace) || is_comment(line) {
        return None;
    }
    let (key, rest) = line.split_once(':')?;
    let key = key.trim();
    (!key.is_empty() && !key.contains(char::is_whitespace)).then_some((key, rest))
}

fn join_value(first: &str, continuation: &[&str]) -> String {
    if is_block_indicator(first, '|') {
        return continuation.join("\n").trim().to_string();
    }
    let folded = if is_block_indicator(first, '>') {
        ""
    } else {
        first
    };
    std::iter::once(folded)
        .chain(continuation.iter().copied())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_block_indicator(value: &str, indicator: char) -> bool {
    value.starts_with(indicator)
        && value[indicator.len_utf8()..]
            .chars()
            .all(|c| c == '-' || c == '+' || c.is_ascii_digit())
}

fn parse_scalar(v: &str) -> String {
    if v.starts_with('"') {
        if let Ok(s) = serde_json::from_str::<String>(v) {
            return s;
        }
        if v.len() >= 2 && v.ends_with('"') {
            return v[1..v.len() - 1].replace("\\\"", "\"");
        }
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    v.to_string()
}
