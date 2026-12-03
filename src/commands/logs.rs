use std::fmt::Write as _;
use std::io::{Read as _, SeekFrom};

use crate::commands::up::cli::{self, Caller, Reply};
use crate::error::Result;
use crate::local::resolve::resolve_run;
use crate::store::Store;

const PREVIEW_CHARS: usize = 500;
const PREVIEW_SUFFIX_BYTES: usize = 2048;

fn read_preview_suffix(
    reader: &mut (impl std::io::Read + std::io::Seek),
    total_bytes: u64,
) -> std::io::Result<Vec<u8>> {
    let start = total_bytes.saturating_sub(PREVIEW_SUFFIX_BYTES as u64);
    reader.seek(SeekFrom::Start(start))?;
    let expected_bytes = total_bytes - start;
    let mut bytes = Vec::with_capacity(expected_bytes as usize);
    reader.take(expected_bytes).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != expected_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            format!(
                "log changed while reading preview: expected {expected_bytes} bytes, read {}",
                bytes.len()
            ),
        ));
    }
    Ok(bytes)
}

fn trailing_char_preview(bytes: &[u8]) -> String {
    let suffix = if bytes.len() > PREVIEW_SUFFIX_BYTES {
        &bytes[bytes.len() - PREVIEW_SUFFIX_BYTES..]
    } else {
        bytes
    };
    let text = String::from_utf8_lossy(suffix);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= PREVIEW_CHARS {
        chars.into_iter().collect()
    } else {
        chars[chars.len() - PREVIEW_CHARS..].iter().collect()
    }
}

fn print_compact_summary(
    out: &mut String,
    path: &std::path::Path,
    total_bytes: u64,
    preview: &str,
) -> Result<()> {
    writeln!(
        out,
        "This is the path to the full log file: {}",
        path.display()
    )?;
    writeln!(out, "It is {} bytes.", total_bytes)?;
    writeln!(out)?;
    writeln!(out, "Here are the last 500 characters of the log file:")?;
    write!(out, "{preview}")?;
    if preview.is_empty() || !preview.ends_with('\n') {
        writeln!(out)?;
    }
    writeln!(
        out,
        "Use targeted search on this path (for example `rg PATTERN` or an editor) to inspect portions of the log. This preview is not proof of absence."
    )?;
    writeln!(out, "Avoid reading the entire log file at once into the context window; search it and read only the relevant portions.")?;
    Ok(())
}

pub async fn run(args: crate::LogsArgs) -> Result<()> {
    crate::local::chat::record_chat_target("runs", &args.run_id);
    if args.follow {
        return crate::plane::local_plane::ApiClient::discover()
            .await?
            .logs(&args.run_id, true)
            .await;
    }
    cli::ask(cli::Command::Logs {
        run_id: args.run_id,
    })
    .await?;
    Ok(())
}

pub(crate) async fn answer(
    store: &Store,
    caller: &Caller,
    run_id: &str,
    reply: &mut Reply,
) -> Result<()> {
    let run = resolve_run(store, run_id)?;
    let chat = match &caller.chat_session_id {
        Some(chat)
            if crate::local::is_terminal(&run.status)
                && !store.log_collection_pending(run_id)? =>
        {
            Some(chat)
        }
        _ => None,
    };
    let acknowledge = || -> Result<()> {
        if let Some(chat) = chat {
            store.result_read_by_agent(run_id, chat, crate::store::now_ms())?;
        }
        Ok(())
    };
    let ranges = crate::commands::up::api_v2::kept_ranges(store.data_dir(), run_id)?;
    if let Some(tail) = ranges.iter().max_by_key(|range| range.offset) {
        let total = ranges
            .iter()
            .map(|range| range.offset + range.len)
            .max()
            .unwrap();
        let out = &mut reply.out;
        writeln!(out, "Original log: {total} bytes.")?;
        for range in &ranges {
            writeln!(
                out,
                "Kept bytes {}..{}: {}",
                range.offset,
                range.offset + range.len,
                range.file.display()
            )?;
        }
        let kept: u64 = ranges.iter().map(|range| range.len).sum();
        if kept < total {
            writeln!(out, "The middle of the log is not on this computer.")?;
        }
        let mut file = std::fs::File::open(&tail.file)?;
        let bytes = read_preview_suffix(&mut file, tail.len)?;
        writeln!(out, "Last {PREVIEW_CHARS} characters of the kept tail:")?;
        writeln!(out, "{}", trailing_char_preview(&bytes))?;
        return acknowledge();
    }

    let log_path = crate::store::log_path(store.data_dir(), run_id);
    let (mut file, path, total) = match crate::jobs::ssh::service::logs::open_current(log_path) {
        Ok(current) => current,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            if !crate::local::is_terminal(&run.status) {
                return host_preview(&run.id, reply).await;
            }
            writeln!(reply.err, "[local file] no log captured yet for this run.")?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let bytes = read_preview_suffix(&mut file, total)?;
    print_compact_summary(&mut reply.out, &path, total, &trailing_char_preview(&bytes))?;
    acknowledge()
}

async fn host_preview(run_id: &str, reply: &mut Reply) -> Result<()> {
    use crate::engine::{ByteRange, LogPage};
    let page = |start: u64, end: u64| {
        crate::commands::up::api_v2::run_log(run_id, ByteRange { start, end }, None)
    };
    let total = match page(u64::MAX - 1, u64::MAX).await? {
        LogPage::Reset { info: Some(info) } => info.len,
        _ => 0,
    };
    let bytes = match page(total.saturating_sub(PREVIEW_SUFFIX_BYTES as u64), total).await? {
        LogPage::Data { bytes, .. } => bytes,
        LogPage::Reset { .. } => Vec::new(),
    };
    let preview = trailing_char_preview(&bytes);
    let out = &mut reply.out;
    writeln!(
        out,
        "This run is still running; its log is on the compute host and is kept on this computer when the run finishes."
    )?;
    writeln!(out, "It is {total} bytes so far.")?;
    writeln!(out)?;
    writeln!(out, "Here are the last 500 characters of the log:")?;
    write!(out, "{preview}")?;
    if preview.is_empty() || !preview.ends_with('\n') {
        writeln!(out)?;
    }
    writeln!(
        out,
        "Follow it with `{} logs -f {run_id}`. This preview is not proof of absence.",
        crate::invocation::orx()
    )?;
    Ok(())
}
