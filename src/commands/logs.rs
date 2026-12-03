use std::io::{Read as _, SeekFrom};

use serde_json::{json, Value};

use crate::error::{Context as _, Result};
use crate::store::StoredRun;

const PREVIEW_CHARS: usize = 500;
const PREVIEW_SUFFIX_BYTES: usize = 2048;

fn read_preview_suffix(
    reader: &mut (impl std::io::Read + std::io::Seek),
    total_bytes: u64,
) -> std::io::Result<String> {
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
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(crate) async fn summary(data_dir: &std::path::Path, run: &StoredRun) -> Result<Value> {
    let ranges = crate::commands::up::api_v2::kept_ranges(data_dir, &run.id)?;
    if let Some(tail) = ranges.iter().max_by_key(|range| range.offset) {
        let total = ranges
            .iter()
            .map(|range| range.offset + range.len)
            .max()
            .unwrap_or_default();
        let mut file = std::fs::File::open(&tail.file)
            .with_context(|| format!("Open run {}'s kept log {}", run.id, tail.file.display()))?;
        let preview = read_preview_suffix(&mut file, tail.len)
            .with_context(|| format!("Read run {}'s kept log {}", run.id, tail.file.display()))?;
        let kept: Vec<Value> = ranges
            .iter()
            .map(|range| {
                json!({
                    "offset": range.offset,
                    "len": range.len,
                    "file": range.file.display().to_string(),
                })
            })
            .collect();
        return Ok(json!({ "len": total, "kept": kept, "tail": preview }));
    }

    let log_path = crate::store::log_path(data_dir, &run.id);
    match crate::jobs::ssh::service::logs::open_current(log_path) {
        Ok((mut file, path, total)) => {
            let preview = read_preview_suffix(&mut file, total)
                .with_context(|| format!("Read run {}'s log {}", run.id, path.display()))?;
            Ok(json!({
                "len": total,
                "path": path.display().to_string(),
                "tail": preview,
            }))
        }
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            if crate::local::is_terminal(&run.status) {
                return Ok(json!({}));
            }
            host_preview(&run.id).await
        }
        Err(error) => Err(error),
    }
}

async fn host_preview(run_id: &str) -> Result<Value> {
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
    Ok(json!({
        "len": total,
        "onHost": true,
        "tail": String::from_utf8_lossy(&bytes),
    }))
}

fn last_chars(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(PREVIEW_CHARS)..]
        .iter()
        .collect()
}

pub async fn run(args: crate::LogsArgs) -> Result<()> {
    crate::local::chat::record_chat_target("runs", &args.run_id);
    let client = crate::plane::local_plane::ApiClient::discover().await?;
    if args.follow {
        return client.logs(&args.run_id, true).await;
    }
    let log = client
        .call(
            reqwest::Method::POST,
            &format!("runs/{}/log/read", urlencoding::encode(&args.run_id)),
            None,
        )
        .await?;
    let Some(total) = log["len"].as_u64() else {
        eprintln!("[local file] no log captured yet for this run.");
        return Ok(());
    };
    let preview = last_chars(log["tail"].as_str().unwrap_or_default());

    if let Some(kept) = log["kept"].as_array() {
        println!("Original log: {total} bytes.");
        let mut kept_bytes = 0;
        for range in kept {
            let offset = range["offset"].as_u64().unwrap_or_default();
            let len = range["len"].as_u64().unwrap_or_default();
            kept_bytes += len;
            println!(
                "Kept bytes {offset}..{}: {}",
                offset + len,
                range["file"].as_str().unwrap_or_default()
            );
        }
        if kept_bytes < total {
            println!("The middle of the log is not on this computer.");
        }
        println!("Last {PREVIEW_CHARS} characters of the kept tail:");
        println!("{preview}");
        return Ok(());
    }

    let ending = if preview.is_empty() || !preview.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    if log["onHost"] == true {
        println!(
            "This run is still running; its log is on the compute host and is kept on this computer when the run finishes."
        );
        println!("It is {total} bytes so far.");
        println!();
        println!("Here are the last 500 characters of the log:");
        print!("{preview}{ending}");
        println!(
            "Follow it with `{} logs -f {}`. This preview is not proof of absence.",
            crate::invocation::orx(),
            args.run_id
        );
        return Ok(());
    }

    println!(
        "This is the path to the full log file: {}",
        log["path"].as_str().unwrap_or_default()
    );
    println!("It is {total} bytes.");
    println!();
    println!("Here are the last 500 characters of the log file:");
    print!("{preview}{ending}");
    println!(
        "Use targeted search on this path (for example `rg PATTERN` or an editor) to inspect portions of the log. This preview is not proof of absence."
    );
    println!("Avoid reading the entire log file at once into the context window; search it and read only the relevant portions.");
    Ok(())
}
