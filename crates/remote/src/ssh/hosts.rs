use std::path::{Path, PathBuf};

use system::error::{anyhow, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum List {
    Remotes,
    Compute,
}

impl List {
    pub fn path(self) -> PathBuf {
        directory().join(match self {
            Self::Remotes => "remotes",
            Self::Compute => "compute",
        })
    }

    fn other(self) -> Self {
        match self {
            Self::Remotes => Self::Compute,
            Self::Compute => Self::Remotes,
        }
    }

    fn saved_as(self) -> &'static str {
        match self {
            Self::Remotes => "as a remote",
            Self::Compute => "as a compute host",
        }
    }
}

fn directory() -> PathBuf {
    system::paths::config_dir().join("ssh")
}

pub fn ssh_config() -> PathBuf {
    if let Some(config) = system::paths::env_path("ORX_SSH_CONFIG") {
        return config;
    }
    static GENERATED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    GENERATED
        .get_or_init(|| {
            config_file(!cfg!(feature = "test-hooks")).unwrap_or_else(|error| {
                eprintln!("orx: {error:#}");
                directory().join("config")
            })
        })
        .clone()
}

pub fn config_file(system: bool) -> Result<PathBuf> {
    let path = directory().join(if system {
        "config"
    } else {
        "config-without-system"
    });
    let contents = config_contents(system);
    if std::fs::read(&path).ok().as_deref() != Some(contents.as_bytes()) {
        std::fs::create_dir_all(directory())?;
        system::paths::atomic_write_with_mode(&path, contents.as_bytes(), Some(0o600))
            .map_err(|error| anyhow!("Could not write {}: {error}", path.display()))?;
    }
    Ok(path)
}

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn without_system(config: &Path) -> Option<Result<PathBuf>> {
    (config == directory().join("config")).then(|| config_file(false))
}

fn config_contents(system: bool) -> String {
    let mut own = Vec::new();
    if let Some(home) = system::paths::home_dir() {
        own.push(home.join(".ssh").join("config"));
    }
    if system {
        own.push(system_config());
    }
    let mut contents = format!(
        "# Managed by OpenResearch: hosts saved in OpenResearch, then your own SSH configuration.\nInclude {} {}\n",
        quote_path(&List::Remotes.path()),
        quote_path(&List::Compute.path()),
    );
    if !own.is_empty() {
        let own = own.iter().map(|path| quote_path(path)).collect::<Vec<_>>();
        contents.push_str(&format!("Host *\n  Include {}\n", own.join(" ")));
    }
    contents
}

#[cfg(unix)]
fn system_config() -> PathBuf {
    PathBuf::from("/etc/ssh/ssh_config")
}

#[cfg(windows)]
fn system_config() -> PathBuf {
    system::shell_env::var("PROGRAMDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("ssh")
        .join("ssh_config")
}

/// Win32-OpenSSH reads forward slashes in config paths; backslashes would be escapes.
fn quote_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    config_quote(&path)
}

pub(crate) fn config_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn config_args(value: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut arg = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' if quote.is_none() => {
                if started {
                    args.push(std::mem::take(&mut arg));
                    started = false;
                }
            }
            '#' if !started => break,
            '\\' if chars.peek().is_some_and(|&next| {
                matches!(next, '\\' | '\'' | '"') || (quote.is_none() && next == ' ')
            }) =>
            {
                arg.push(chars.next().unwrap());
                started = true;
            }
            '\'' | '"' if quote.is_none() => {
                quote = Some(c);
                started = true;
            }
            c if quote == Some(c) => quote = None,
            c => {
                arg.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Vec::new();
    }
    if started {
        args.push(arg);
    }
    args
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub host: String,
    pub options: Vec<(String, String)>,
}

impl Block {
    fn render(&self) -> String {
        let mut text = format!("Host {}\n", self.host);
        for (key, value) in &self.options {
            text.push_str(&format!("  {key} {value}\n"));
        }
        text
    }

    fn same_as(&self, other: &Block) -> bool {
        let normalize = |options: &[(String, String)]| {
            options
                .iter()
                .map(|(key, value)| (key.to_ascii_lowercase(), value.clone()))
                .collect::<std::collections::BTreeSet<_>>()
        };
        normalize(&self.options) == normalize(&other.options)
    }

    pub fn to_command(&self) -> String {
        let mut user: Option<String> = None;
        let mut port: Option<String> = None;
        let mut flags: Vec<String> = Vec::new();
        for (key, raw_value) in &self.options {
            let value = config_args(raw_value).join(" ");
            let value = if value.is_empty() {
                raw_value.clone()
            } else {
                value
            };
            match key.to_ascii_lowercase().as_str() {
                "user" if user.is_none() => user = Some(value),
                "port" if port.is_none() => port = Some(value),
                "identityfile" => {
                    flags.push("-i".into());
                    flags.push(shell_words::quote(&value).into_owned());
                }
                "proxyjump" => {
                    flags.push("-J".into());
                    flags.push(shell_words::quote(&value).into_owned());
                }
                _ => {
                    flags.push("-o".into());
                    flags.push(shell_words::quote(&format!("{key}={raw_value}")).into_owned());
                }
            }
        }
        let destination = match user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        };
        if flags.is_empty() {
            return match port {
                Some(port) => format!("{destination}:{port}"),
                None => destination,
            };
        }
        let mut parts = vec!["ssh".to_string()];
        if let Some(port) = port {
            parts.push("-p".into());
            parts.push(port);
        }
        parts.extend(flags);
        parts.push(shell_words::quote(&destination).into_owned());
        parts.join(" ")
    }
}

pub fn parse(input: &str) -> Result<Block> {
    let input = input.trim();
    if input.is_empty() {
        return Err(anyhow!("Enter a hostname or an ssh command."));
    }
    if input.contains(['\n', '\r']) {
        return Err(anyhow!("Enter a single ssh command."));
    }
    #[cfg(windows)]
    let input = &literal_backslashes(input);
    let words = shell_words::split(input)
        .map_err(|_| anyhow!("Could not read that ssh command: check its quotes."))?;
    let mut words = words.into_iter().peekable();
    let command = words.peek().is_some_and(|first| {
        first == "ssh" || first.ends_with("/ssh") || first.eq_ignore_ascii_case("ssh.exe")
    });
    if command {
        words.next();
    }

    let mut options: Vec<(String, String)> = Vec::new();
    let mut destination = None;
    let mut destination_at = 0;
    while let Some(word) = words.next() {
        if word == "--" {
            if destination.is_none() {
                destination = words.next();
                destination_at = options.len();
            }
            break;
        }
        let Some(flags) = word.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            if destination.is_some() {
                break;
            }
            destination = Some(word);
            destination_at = options.len();
            continue;
        };
        for (index, flag) in flags.char_indices() {
            if let Some((key, value)) = flag_option(flag) {
                options.push((key.into(), value.into()));
                continue;
            }
            if "tTNnqvfgsyMVG".contains(flag) {
                continue;
            }
            if !"pliJobBcmELRDFSOQwWeI".contains(flag) {
                return Err(anyhow!("Unknown ssh option -{flag}."));
            }
            let rest = &flags[index + flag.len_utf8()..];
            let value = if rest.is_empty() {
                words
                    .next()
                    .ok_or_else(|| anyhow!("ssh option -{flag} needs a value."))?
            } else {
                rest.to_owned()
            };
            if value.is_empty() {
                return Err(anyhow!("ssh option -{flag} needs a value."));
            }
            match flag {
                'p' => options.push(("Port".into(), port(&value)?.to_string())),
                'l' => options.push(("User".into(), config_value(&value))),
                'i' => {
                    if !value.starts_with('~') && !Path::new(&value).is_absolute() {
                        return Err(anyhow!(
                            "Use the full path to {value} for -i, starting with / or ~."
                        ));
                    }
                    options.push(("IdentityFile".into(), config_value(&value)))
                }
                'J' => options.push(("ProxyJump".into(), config_value(&value))),
                'b' => options.push(("BindAddress".into(), config_value(&value))),
                'B' => options.push(("BindInterface".into(), config_value(&value))),
                'c' => options.push(("Ciphers".into(), config_value(&value))),
                'm' => options.push(("MACs".into(), config_value(&value))),
                'o' => {
                    if let Some(option) = config_option(&value)? {
                        options.push(option);
                    }
                }
                'E' | 'L' | 'R' | 'D' => {}
                _ => {
                    return Err(anyhow!(
                        "OpenResearch can't save ssh option -{flag}; remove it and try again."
                    ))
                }
            }
            break;
        }
    }
    let destination = destination.ok_or_else(|| anyhow!("Add the host to connect to."))?;

    let (user, host, port) = split_destination(&destination, command)?;
    if let Some(port) = port {
        options.insert(destination_at, ("Port".into(), port.to_string()));
    }
    if let Some(user) = user {
        options.insert(destination_at, ("User".into(), config_value(&user)));
    }
    for (key, value) in &options {
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err(anyhow!(
                "The ssh option {key} has an empty or invalid value."
            ));
        }
    }
    Ok(Block { host, options })
}

#[cfg_attr(not(windows), allow(dead_code))]
fn literal_backslashes(input: &str) -> String {
    let mut kept = String::new();
    let mut quote = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        kept.push(c);
        match c {
            '\\' if chars.peek() == Some(&'"') => kept.push(chars.next().unwrap()),
            '\\' if quote != Some('\'') => kept.push('\\'),
            '\'' | '"' if quote.is_none() => quote = Some(c),
            c if quote == Some(c) => quote = None,
            _ => {}
        }
    }
    kept
}

fn config_value(value: &str) -> String {
    if value.contains(|c: char| c.is_whitespace() || "\"'#\\".contains(c)) {
        config_quote(value)
    } else {
        value.to_owned()
    }
}

fn flag_option(flag: char) -> Option<(&'static str, &'static str)> {
    Some(match flag {
        '4' => ("AddressFamily", "inet"),
        '6' => ("AddressFamily", "inet6"),
        'A' => ("ForwardAgent", "yes"),
        'a' => ("ForwardAgent", "no"),
        'C' => ("Compression", "yes"),
        'K' => ("GSSAPIAuthentication", "yes"),
        'k' => ("GSSAPIDelegateCredentials", "no"),
        'X' => ("ForwardX11", "yes"),
        'x' => ("ForwardX11", "no"),
        'Y' => ("ForwardX11Trusted", "yes"),
        _ => return None,
    })
}

fn config_option(option: &str) -> Result<Option<(String, String)>> {
    let option = option.trim();
    let split = option
        .find(|c: char| c == '=' || c.is_whitespace())
        .ok_or_else(|| anyhow!("The ssh option -o {option} has no value."))?;
    let (key, value) = option.split_at(split);
    let value = value
        .trim_start_matches(|c: char| c.is_whitespace())
        .trim_start_matches('=')
        .trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(anyhow!("The ssh option -o {option} is not valid."));
    }
    let lower = key.to_ascii_lowercase();
    if matches!(lower.as_str(), "host" | "match" | "include") {
        return Err(anyhow!(
            "OpenResearch can't save ssh option {key}; remove it and try again."
        ));
    }
    if matches!(
        lower.as_str(),
        "localforward"
            | "remoteforward"
            | "dynamicforward"
            | "remotecommand"
            | "requesttty"
            | "sessiontype"
            | "stdinnull"
            | "forkafterauthentication"
            | "exitonforwardfailure"
            | "clearallforwardings"
            | "controlmaster"
            | "controlpath"
            | "controlpersist"
            | "localcommand"
            | "permitlocalcommand"
            | "escapechar"
            | "tunnel"
            | "tunneldevice"
    ) {
        return Ok(None);
    }
    if config_args(value).is_empty() {
        return Err(anyhow!("The ssh option -o {key} has no value."));
    }
    Ok(Some((key.to_owned(), value.to_owned())))
}

fn port(value: &str) -> Result<u16> {
    value
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| anyhow!("{value} is not a valid port."))
}

fn split_destination(
    destination: &str,
    command: bool,
) -> Result<(Option<String>, String, Option<u16>)> {
    let (destination, uri) = match destination.strip_prefix("ssh://") {
        Some(rest) => (rest.trim_end_matches('/'), true),
        None => (destination, false),
    };
    let (user, address) = match destination.rsplit_once('@') {
        Some((user, address)) => (Some(user.to_owned()), address),
        None => (None, destination),
    };
    let (host, port) = if let Some(bracketed) = address.strip_prefix('[') {
        let (host, rest) = bracketed
            .split_once(']')
            .ok_or_else(|| anyhow!("{address} is not a valid host."))?;
        let port = match rest.strip_prefix(':') {
            Some(value) if uri || !command => Some(port(value)?),
            None if rest.is_empty() => None,
            _ => return Err(anyhow!("{address} is not a valid host.")),
        };
        (host, port)
    } else {
        match address.split_once(':') {
            Some((host, value))
                if (uri || !command) && !value.contains(':') && !host.is_empty() =>
            {
                (host, Some(port(value)?))
            }
            _ => (address, None),
        }
    };
    if host.is_empty()
        || host.starts_with('-')
        || host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "*?!,#\"'=@".contains(c))
    {
        return Err(anyhow!("{host} is not a valid host."));
    }
    if let Some(user) = &user {
        if user.is_empty() || user.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(anyhow!("{user} is not a valid user name."));
        }
    }
    Ok((user, host.to_owned(), port))
}

pub fn read(list: List) -> Result<Vec<Block>> {
    let path = list.path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
    };
    Ok(blocks(&text))
}

fn blocks(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        if line.starts_with('#') {
            continue;
        }
        let value = value.trim().trim_start_matches('=').trim();
        let args = config_args(value);
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                open = args.len() == 1;
                if open {
                    blocks.push(Block {
                        host: args[0].clone(),
                        options: Vec::new(),
                    });
                }
            }
            "match" => open = false,
            _ if open => {
                if let Some(block) = blocks.last_mut() {
                    block.options.push((key.to_owned(), value.to_owned()));
                }
            }
            _ => {}
        }
    }
    blocks
}

fn validate_block(block: &Block) -> Result<std::result::Result<(), String>> {
    let check = directory().join(".check");
    write(&check, &block.render())?;
    let output = system::process::command("ssh")
        .arg("-F")
        .arg(&check)
        .arg("-G")
        .arg(&block.host)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| anyhow!("Could not run ssh to check {}: {error}", block.host));
    let _ = std::fs::remove_file(&check);
    let output = output?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.lines().next().unwrap_or_default();
        let reason = reason.split_once(": ").map_or(reason, |(_, reason)| reason);
        return Ok(Err(format!("ssh can't use this: {}", reason.trim())));
    }
    Ok(Ok(()))
}

pub fn add(list: List, block: &Block) -> Result<std::result::Result<(), String>> {
    let _lock = lock()?;
    let mut block = block.clone();
    for (saved_in, existing) in [(list, read(list)?), (list.other(), read(list.other())?)] {
        if let Some(existing) = existing.iter().find(|saved| saved.host == block.host) {
            if existing.same_as(&block) || block.options.is_empty() {
                if saved_in == list {
                    return Ok(Ok(()));
                }
                block = existing.clone();
                continue;
            }
            if saved_in != list && existing.options.is_empty() {
                continue;
            }
            return Ok(Err(format!(
                "{} is already saved {} with different settings. Remove it first.",
                block.host,
                saved_in.saved_as()
            )));
        }
    }
    if let Err(reason) = validate_block(&block)? {
        return Ok(Err(reason));
    }

    let path = list.path();
    let mut text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&block.render());
    write(&path, &text)?;
    Ok(Ok(()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    Updated { changed: bool },
    NotFound,
    Conflict(String),
}

pub fn update(list: List, existing_host: &str, block: &Block) -> Result<UpdateOutcome> {
    let _lock = lock()?;
    let current = read(list)?;
    let Some(previous) = current.iter().find(|saved| saved.host == existing_host) else {
        return Ok(UpdateOutcome::NotFound);
    };
    if previous.host == block.host && previous.same_as(block) {
        return Ok(UpdateOutcome::Updated { changed: false });
    }
    if block.host != existing_host && current.iter().any(|saved| saved.host == block.host) {
        return Ok(UpdateOutcome::Conflict(format!(
            "{} is already saved {}. Remove it first.",
            block.host,
            list.saved_as()
        )));
    }
    let other = read(list.other())?;
    if let Some(existing) = other.iter().find(|saved| saved.host == block.host) {
        if !existing.same_as(block) && !existing.options.is_empty() && !block.options.is_empty() {
            return Ok(UpdateOutcome::Conflict(format!(
                "{} is already saved {} with different settings. Remove it first.",
                block.host,
                list.other().saved_as()
            )));
        }
    }
    if let Err(reason) = validate_block(block)? {
        return Ok(UpdateOutcome::Conflict(reason));
    }

    let path = list.path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(UpdateOutcome::NotFound)
        }
        Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
    };
    let mut out = String::new();
    let mut replaced = false;
    let mut dropping = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some((key, value)) = trimmed.split_once([' ', '\t', '=']) {
            if key.eq_ignore_ascii_case("host") || key.eq_ignore_ascii_case("match") {
                let args = config_args(value.trim().trim_start_matches('=').trim());
                let matches = key.eq_ignore_ascii_case("host") && args == [existing_host];
                if matches {
                    if !replaced {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str(&block.render());
                        replaced = true;
                    }
                    dropping = true;
                    continue;
                }
                dropping = false;
            }
        }
        if !dropping {
            out.push_str(line);
        }
    }
    if !replaced {
        return Ok(UpdateOutcome::NotFound);
    }
    write(&path, &out)?;
    Ok(UpdateOutcome::Updated { changed: true })
}

pub fn remove(list: List, host: &str) -> Result<bool> {
    let _lock = lock()?;
    let path = list.path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
    };
    let mut kept = String::new();
    let mut found = false;
    let mut dropping = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some((key, value)) = trimmed.split_once([' ', '\t', '=']) {
            if key.eq_ignore_ascii_case("host") || key.eq_ignore_ascii_case("match") {
                let args = config_args(value.trim().trim_start_matches('=').trim());
                dropping = key.eq_ignore_ascii_case("host") && args == [host];
                found |= dropping;
            }
        }
        if !dropping {
            kept.push_str(line);
        }
    }
    if !found {
        return Ok(false);
    }
    write(&path, &kept)?;
    Ok(true)
}

fn write(path: &Path, text: &str) -> Result<()> {
    system::paths::atomic_write_with_mode(path, text.as_bytes(), Some(0o600))
        .map_err(|error| anyhow!("Could not save {}: {error}", path.display()))
}

fn lock() -> Result<system::lock::FileLock> {
    let directory = directory();
    std::fs::create_dir_all(&directory)
        .map_err(|error| anyhow!("Could not create {}: {error}", directory.display()))?;
    let path = directory.join(".lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| anyhow!("Could not open {}: {error}", path.display()))?;
    file.lock()
        .map_err(|error| anyhow!("Could not lock {}: {error}", path.display()))?;
    Ok(system::lock::FileLock::new(file))
}
