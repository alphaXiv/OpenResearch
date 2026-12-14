use std::io::IsTerminal;

use crate::error::{Context as _, Result};

fn stderr_supports_ansi() -> bool {
    std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal()
}

fn bold(text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[1m{text}\x1b[22m")
    } else {
        text.to_string()
    }
}

fn dim(text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[2m{text}\x1b[22m")
    } else {
        text.to_string()
    }
}

fn cyan(text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[36m{text}\x1b[39m")
    } else {
        text.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshSession {
    pub server_ip: String,
    pub sshd_port: String,
}

pub fn detect_ssh_session() -> Option<SshSession> {
    detect_from(
        std::env::var("SSH_CONNECTION").ok().as_deref(),
        std::env::var("SSH_TTY").is_ok() || std::env::var("SSH_CLIENT").is_ok(),
    )
}

fn detect_from(ssh_connection: Option<&str>, other_marker: bool) -> Option<SshSession> {
    match ssh_connection {
        Some(conn) => {
            let fields: Vec<&str> = conn.split_whitespace().collect();
            let (server_ip, sshd_port) = match fields.as_slice() {
                [_, _, ip, port, ..] => ((*ip).to_string(), (*port).to_string()),
                _ => (String::new(), String::new()),
            };
            Some(SshSession {
                server_ip,
                sshd_port,
            })
        }
        None if other_marker => Some(SshSession {
            server_ip: String::new(),
            sshd_port: String::new(),
        }),
        None => None,
    }
}

impl SshSession {
    fn server_ip_hint(&self) -> Option<&str> {
        let ip = self.server_ip.trim();
        if ip.is_empty() {
            return None;
        }
        if let Ok(v4) = ip.parse::<std::net::Ipv4Addr>() {
            let [a, b, ..] = v4.octets();
            let is_cgnat = a == 100 && (64..=127).contains(&b);
            if v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || is_cgnat
            {
                return None;
            }
        }
        Some(ip)
    }

    pub fn instructions(&self, port: u16) -> String {
        self.render_instructions(port, stderr_supports_ansi())
    }

    fn render_instructions(&self, port: u16, ansi: bool) -> String {
        let prompt = dim("$", ansi);
        let server_ip = self.server_ip_hint();
        let host_part = server_ip.unwrap_or("<user@host>");

        let primary = format!(
            "{} {}{}",
            bold("orx up --remote", ansi),
            cyan(host_part, ansi),
            cyan("[:PORT]", ansi),
        );
        let manual = format!(
            "{} {} {}   {}",
            bold(&format!("ssh -N -L {port}:localhost:{port}"), ansi),
            cyan("[-p PORT]", ansi),
            cyan(host_part, ansi),
            dim(&format!("# then open http://localhost:{port}"), ansi),
        );

        let target_note = match server_ip {
            Some(ip) => format!(
                "{ip} is this box's address. If it doesn't connect, use the \
                 user@host and port from the ssh command you ran to get here. \
                 For option 2, put a custom port before the host as -p PORT."
            ),
            None => "<user@host>[:PORT] = the user, host, and -p port from the ssh \
                     command you ran to get here (e.g. root@203.0.113.5:2222). \
                     No ~/.ssh/config alias needed. \
                     For option 2, put a custom port before the host as -p PORT."
                .to_string(),
        };
        let key_caveat = "If you ssh in with a custom key or jump host that isn't in \
                          ~/.ssh/config, option 1 can't see it — use option 2, or add \
                          an ~/.ssh/config entry.";

        format!(
            "{header}\n\n\
             {intro}\n\n\
             {opt1}\n\
             \x20 {prompt} {primary}\n\n\
             {opt2}\n\
             \x20 {prompt} {manual}\n\n\
             {target_note}\n\
             {key_caveat}\n",
            header = bold(
                &format!("orx up: serving on http://127.0.0.1:{port} (this remote host)"),
                ansi,
            ),
            intro = dim(
                "This URL only works here on the box. To open it from your laptop,\n\
                 run one of these in a laptop terminal — not in this SSH session:",
                ansi,
            ),
            opt1 = bold("1) Let orx forward it for you (easiest):", ansi),
            opt2 = bold("2) Or forward it yourself:", ansi),
            target_note = dim(&target_note, ansi),
            key_caveat = dim(key_caveat, ansi),
        )
    }
}

pub fn set_keeps_matched(host: &str, keep: bool) -> Result<()> {
    orx_system::settings::mutate_settings(|settings| {
        settings.matched_remotes.retain(|saved| saved != host);
        if keep {
            settings.matched_remotes.push(host.to_string());
        }
    })
    .with_context(|| format!("Could not save whether to keep '{host}' on this computer's version"))
}
