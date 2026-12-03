#![deny(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "ORX-872: keeps the parent module's #![expect] off this clean file"
)]

use serde::Deserialize;

const HISTORY_LIMIT: usize = 65_536;
const URL_CHARS: &str = "-._~:/?#[]@!$&'()*+,;=%";

pub(in crate::commands::up) struct SignInPage {
    hosts: &'static [&'static str],
    history: String,
    url_sent: bool,
    device: bool,
    user_code_sent: bool,
    code_sent: bool,
    failure: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::commands::up) struct SignInUpdate {
    pub url: Option<String>,
    pub user_code: Option<String>,
    pub failure: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ClientMessage {
    Code { code: String },
}

impl SignInPage {
    pub(in crate::commands::up) fn for_login(harness: &str) -> Option<Self> {
        let hosts: &'static [&'static str] = match harness {
            "claude-code" => &["claude.ai", "claude.com", "anthropic.com"],
            "codex" => &["auth.openai.com"],
            "cursor" => &["cursor.com"],
            _ => return None,
        };
        Some(Self {
            hosts,
            history: String::new(),
            url_sent: false,
            device: false,
            user_code_sent: false,
            code_sent: false,
            failure: None,
        })
    }

    pub(in crate::commands::up) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    pub(in crate::commands::up) fn observe(&mut self, bytes: &[u8], cols: u16) -> SignInUpdate {
        self.history.push_str(&String::from_utf8_lossy(bytes));
        if self.history.len() > HISTORY_LIMIT {
            let cut = self
                .history
                .ceil_char_boundary(self.history.len() - HISTORY_LIMIT);
            self.history.drain(..cut);
        }
        let mut update = SignInUpdate::default();
        if !self.url_sent {
            update.url = self.link().or_else(|| self.plain_url(usize::from(cols)));
            self.url_sent = update.url.is_some();
            self.device = update
                .url
                .as_deref()
                .is_some_and(|url| url.trim_end_matches('/').ends_with("/device"));
        }
        if self.device && !self.user_code_sent {
            update.user_code = device_code(&screen_text(&self.history, false));
            self.user_code_sent = update.user_code.is_some();
        }
        if self.code_sent && self.failure.is_none() {
            self.failure = rejected_code(&screen_text(&self.history, true));
            update.failure = self.failure.clone();
        }
        update
    }

    pub(in crate::commands::up) fn code(&mut self, text: &str) -> Option<String> {
        let ClientMessage::Code { code } = serde_json::from_str(text).ok()?;
        let code = code.trim();
        if code.is_empty() || code.len() > 4096 || code.chars().any(char::is_control) {
            return None;
        }
        self.history.clear();
        self.code_sent = true;
        Some(code.to_string())
    }

    fn allowed(&self, url: &str) -> bool {
        url::Url::parse(url).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str().is_some_and(|host| {
                    self.hosts
                        .iter()
                        .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
                })
        })
    }

    fn link(&self) -> Option<String> {
        let mut rest = self.history.as_str();
        while let Some(at) = rest.find("\x1b]8;") {
            rest = &rest[at + 4..];
            let target = &rest[rest.find(';')? + 1..];
            let end = target.find(['\x07', '\x1b'])?;
            if self.allowed(&target[..end]) {
                return Some(target[..end].to_string());
            }
            rest = &target[end..];
        }
        None
    }

    fn plain_url(&self, cols: usize) -> Option<String> {
        let text = screen_text(&self.history, false);
        let wrapped = |line: &str| {
            let width = line.chars().count();
            cols > 0 && width + 1 >= cols && width <= cols
        };
        let mut from = 0;
        while let Some(found) = text[from..].find("https://") {
            let at = from + found;
            from = at + "https://".len();
            let end = text[at..]
                .find(char::is_whitespace)
                .map_or(text.len(), |end| at + end);
            if !self.allowed(&text[at..end]) {
                continue;
            }
            let mut url = text[at..end].to_string();
            if !text[end..].starts_with('\n') {
                return (end < text.len()).then_some(url);
            }
            let line_start = text[..at].rfind('\n').map_or(0, |start| start + 1);
            let lines: Vec<&str> = text[line_start..].split('\n').collect();
            let mut line = lines[0];
            for next in &lines[1..lines.len() - 1] {
                let part = next.trim();
                if !wrapped(line) || part.is_empty() || !part.chars().all(url_char) {
                    return Some(url);
                }
                url.push_str(part);
                line = next;
            }
            return (!wrapped(line)).then_some(url);
        }
        None
    }
}

fn device_code(text: &str) -> Option<String> {
    let end = text.rfind(char::is_whitespace)?;
    text[..end]
        .split_whitespace()
        .find(|word| {
            word.split_once('-').is_some_and(|(left, right)| {
                [left, right].iter().all(|half| {
                    (4..=5).contains(&half.len())
                        && half
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                })
            })
        })
        .map(str::to_string)
}

fn url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || URL_CHARS.contains(c)
}

fn screen_text(raw: &str, split: bool) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if split {
                text.push('\n');
            }
            continue;
        }
        if c != '\x1b' {
            text.push(c);
            continue;
        }
        let mut final_byte = None;
        match chars.next() {
            Some('[') => {
                final_byte = chars.by_ref().find(|c| ('\x40'..='\x7e').contains(c));
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            Some(c) if ('\x20'..='\x2f').contains(&c) => {
                while chars.next_if(|c| ('\x20'..='\x2f').contains(c)).is_some() {}
                chars.next();
            }
            _ => {}
        }
        if matches!(final_byte, Some('C' | 'G')) {
            text.push(' ');
        } else if split {
            text.push('\n');
        }
    }
    text
}

fn rejected_code(lines: &str) -> Option<String> {
    let complete = &lines[..lines.rfind('\n')?];
    let reason = complete.lines().find_map(|line| {
        let line = line.trim();
        ["OAuth error:", "Login failed:"]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix).map(str::trim))
            .or_else(|| line.starts_with("Invalid code.").then_some(line))
            .filter(|reason| !reason.is_empty())
    })?;
    Some(format!(
        "Claude didn't accept the code: {}. Try again for a new link and code.",
        reason.trim_end_matches('.')
    ))
}
