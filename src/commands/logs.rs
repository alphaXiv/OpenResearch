#![expect(
    clippy::unwrap_used,
    reason = "ORX-872: not yet cleaned; remove when this file is migrated"
)]

use std::io::{Read as _, SeekFrom, Write as _};

use reqwest::Method;

use crate::error::{anyhow, Result};
use crate::plane::local_plane::ApiClient;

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

fn print_compact_summary(path: &std::path::Path, total_bytes: u64, preview: &str) {
    println!("This is the path to the full log file: {}", path.display());
    println!("It is {total_bytes} bytes.");
    println!();
    println!("Here are the last 500 characters of the log file:");
    print!("{preview}");
    if preview.is_empty() || !preview.ends_with('\n') {
        println!();
    }
    println!(
        "Use targeted search on this path (for example `rg PATTERN` or an editor) to inspect portions of the log. This preview is not proof of absence."
    );
    println!("Avoid reading the entire log file at once into the context window; search it and read only the relevant portions.");
}

pub async fn run(args: crate::LogsArgs) -> Result<()> {
    crate::local::chat::record_chat_target("runs", &args.run_id);
    let client = ApiClient::discover().await?;
    if args.follow {
        return client.logs(&args.run_id).await;
    }
    #[derive(serde::Deserialize)]
    struct Listed {
        id: String,
        status: String,
    }
    #[derive(serde::Deserialize)]
    struct Listing {
        runs: Vec<Listed>,
    }
    let Listing { runs } = client
        .call(
            Method::GET,
            &format!("runs?run={}", urlencoding::encode(&args.run_id)),
            None,
        )
        .await?;
    let run = runs.into_iter().next().ok_or_else(|| {
        anyhow!(
            "Run {} was not found. `orx runs` lists their ids.",
            args.run_id
        )
    })?;
    let acknowledge = || async {
        std::io::stdout().flush()?;
        if crate::local::chat::launching_chat_session().is_some() {
            client
                .call::<serde_json::Value>(
                    Method::POST,
                    &format!("runs/{}/log/read", urlencoding::encode(&run.id)),
                    None,
                )
                .await?;
        }
        Ok::<_, crate::error::Error>(())
    };
    let ranges = crate::commands::up::api_v2::kept_ranges(&crate::store::data_dir(), &run.id)?;
    if let Some(tail) = ranges.iter().max_by_key(|range| range.offset) {
        let total = ranges
            .iter()
            .map(|range| range.offset + range.len)
            .max()
            .unwrap();
        println!("Original log: {total} bytes.");
        for range in &ranges {
            println!(
                "Kept bytes {}..{}: {}",
                range.offset,
                range.offset + range.len,
                range.file.display()
            );
        }
        let kept: u64 = ranges.iter().map(|range| range.len).sum();
        if kept < total {
            println!("The middle of the log is not on this computer.");
        }
        let mut file = std::fs::File::open(&tail.file)?;
        let bytes = read_preview_suffix(&mut file, tail.len)?;
        println!("Last {PREVIEW_CHARS} characters of the kept tail:");
        println!("{}", trailing_char_preview(&bytes));
        return acknowledge().await;
    }

    let log_path = crate::store::log_path(&crate::store::data_dir(), &run.id);
    let (mut file, path, total) = match crate::jobs::ssh::service::logs::open_current(log_path) {
        Ok(current) => current,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            if !crate::local::is_terminal(&run.status) {
                return host_preview(&client, &run.id).await;
            }
            eprintln!("[local file] no log captured yet for this run.");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let bytes = read_preview_suffix(&mut file, total)?;
    print_compact_summary(&path, total, &trailing_char_preview(&bytes));
    acknowledge().await
}

async fn host_preview(client: &ApiClient, run_id: &str) -> Result<()> {
    let page = |start: u64, end: u64| async move {
        client
            .call::<crate::engine::LogPage>(
                Method::GET,
                &format!(
                    "runs/{}/log?start={start}&end={end}",
                    urlencoding::encode(run_id)
                ),
                None,
            )
            .await
    };
    let total = match page(u64::MAX - 1, u64::MAX).await? {
        crate::engine::LogPage::Reset { info: Some(info) } => info.len,
        _ => 0,
    };
    let bytes = match page(total.saturating_sub(PREVIEW_SUFFIX_BYTES as u64), total).await? {
        crate::engine::LogPage::Data { bytes, .. } => bytes,
        crate::engine::LogPage::Reset { .. } => Vec::new(),
    };
    let preview = trailing_char_preview(&bytes);
    println!(
        "This run is still running; its log is on the compute host and is kept on this computer when the run finishes."
    );
    println!("It is {total} bytes so far.");
    println!();
    println!("Here are the last 500 characters of the log:");
    print!("{preview}");
    if preview.is_empty() || !preview.ends_with('\n') {
        println!();
    }
    println!(
        "Follow it with `{} logs -f {run_id}`. This preview is not proof of absence.",
        crate::invocation::orx()
    );
    Ok(())
}
