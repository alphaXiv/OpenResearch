use std::io::{Read as _, SeekFrom, Write as _};

use runs::commands::engine::{ListRuns, LogQuery, ReadLog, RunLog, RunRows, RunsQuery};
use runs::commands::RunPath;

use crate::plane::local_plane::ApiClient;
use system::error::{anyhow, Result};

const PREVIEW_CHARS: usize = 500;
const PREVIEW_SUFFIX_BYTES: usize = 2048;

fn print_metrics(run: &store::StoredRun, bytes: &[u8]) -> Result<()> {
    let pattern = regex::Regex::new(
        r#"(?i-u)\b(epoch|step|action_cls_loss|action_mask_loss|boundary_loss|(?:train[ _./-]|val[ _./-]|test[ _./-])?(?:loss|accuracy|acc|edit|f1(?:@|_)(?:0\.(?:10?|25|50?)|10|25|50))|lr|iou|map|gpu|dot|cpu|trials)\b["']?\s*(?:[:=]|\s|\[)\s*\[?(-?\d+(?:\.\d+)?(?:e[+-]?\d+)?|nan|inf)\b(%?)"#,
    )?;
    let text = String::from_utf8_lossy(bytes);
    let mut metrics = std::collections::BTreeMap::new();
    for captures in pattern.captures_iter(&text) {
        metrics.insert(
            captures[1].to_ascii_lowercase(),
            format!("{}{}", &captures[2], &captures[3]),
        );
    }
    let batch = regex::Regex::new(r"(?-u)Epoch:\s*\[\d+\]\[(\d+)/(\d+)\]")?;
    if let Some(captures) = batch.captures_iter(&text).last() {
        metrics.insert("batch".into(), format!("{}/{}", &captures[1], &captures[2]));
    }
    let lower = text.to_ascii_lowercase();
    let issues: Vec<_> = [
        ("out of memory", "out_of_memory"),
        ("modulenotfounderror", "missing_module"),
        ("no such file or directory", "missing_path"),
        ("command not found", "missing_command"),
        ("permission denied", "permission"),
        ("traceback (most recent call last)", "traceback"),
        ("cuda error", "cuda"),
        ("walltime", "walltime_mentioned"),
    ]
    .into_iter()
    .filter_map(|(needle, code)| lower.contains(needle).then_some(code))
    .collect();
    println!(
        "{}",
        serde_json::json!({"run":run.id,"status":run.status,"exitCode":run.exit_code,
        "tailBytes":bytes.len(),"metrics":metrics,"signals":issues})
    );
    Ok(())
}

fn read_preview_suffix(
    reader: &mut (impl std::io::Read + std::io::Seek),
    total_bytes: u64,
    limit: u64,
) -> std::io::Result<Vec<u8>> {
    let start = total_bytes.saturating_sub(limit);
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
    turns::targets::record_chat_target("runs", &args.run_id);
    let client = ApiClient::discover().await?;
    if args.follow {
        return client.logs(&args.run_id).await;
    }
    let RunRows { runs } = client
        .invoke::<ListRuns>(
            &(),
            &RunsQuery {
                run: Some(args.run_id.clone()),
                ..RunsQuery::default()
            },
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
        if system::session::launching_chat_session().is_some() {
            client
                .relay::<ReadLog>(&RunPath { id: run.id.clone() }, &())
                .await?;
        }
        Ok::<_, system::error::Error>(())
    };
    let limit = if args.summary {
        65536
    } else {
        PREVIEW_SUFFIX_BYTES as u64
    };
    let ranges = runs::logs::kept_ranges(&system::data_dir::data_dir(), &run.id)?;
    if let Some(tail) = ranges.iter().max_by_key(|range| range.offset) {
        let total = ranges
            .iter()
            .map(|range| range.offset + range.len)
            .max()
            .unwrap();
        let mut file = std::fs::File::open(&tail.file)?;
        let bytes = read_preview_suffix(&mut file, tail.len, limit)?;
        if args.summary {
            print_metrics(&run, &bytes)?;
            return acknowledge().await;
        }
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
        println!("Last {PREVIEW_CHARS} characters of the kept tail:");
        println!("{}", trailing_char_preview(&bytes));
        return acknowledge().await;
    }

    let log_path = store::log_path(&system::data_dir::data_dir(), &run.id);
    let (mut file, path, total) = match remote::ssh::service::logs::open_current(log_path) {
        Ok(current) => current,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            if !store::is_terminal_status(&run.status) {
                return host_preview(&client, &run, limit, args.summary).await;
            }
            if args.summary {
                return print_metrics(&run, &[]);
            }
            eprintln!("[local file] no log captured yet for this run.");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let bytes = read_preview_suffix(&mut file, total, limit)?;
    if args.summary {
        print_metrics(&run, &bytes)?;
        return acknowledge().await;
    }
    print_compact_summary(&path, total, &trailing_char_preview(&bytes));
    acknowledge().await
}

async fn host_preview(
    client: &ApiClient,
    run: &store::StoredRun,
    limit: u64,
    summary: bool,
) -> Result<()> {
    let run_id = run.id.as_str();
    let page = |start: u64, end: u64| async move {
        let page = client
            .invoke::<RunLog>(
                &RunPath {
                    id: run_id.to_owned(),
                },
                &LogQuery {
                    start,
                    end,
                    ident: None,
                },
            )
            .await?;
        Ok::<_, system::error::Error>(page.page)
    };
    let total = match page(u64::MAX - 1, u64::MAX).await? {
        compute::api::LogPage::Reset { info: Some(info) } => info.len,
        _ => 0,
    };
    let bytes = match page(total.saturating_sub(limit), total).await? {
        compute::api::LogPage::Data { bytes, .. } => bytes,
        compute::api::LogPage::Reset { .. } => Vec::new(),
    };
    if summary {
        return print_metrics(run, &bytes);
    }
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
        system::invocation::orx()
    );
    Ok(())
}
