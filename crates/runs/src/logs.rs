use std::path::PathBuf;

use compute::backend::{ByteRange, LogPage};
use system::error::{anyhow, Context, Result};

#[derive(serde::Serialize, serde::Deserialize)]
pub struct KeptRange {
    pub offset: u64,
    pub len: u64,
    pub file: PathBuf,
    pub ident: compute::backend::FileIdent,
    pub eof: bool,
}

fn kept_file(directory: &std::path::Path, run: &str, file: &std::path::Path) -> Result<PathBuf> {
    let name = file
        .file_name()
        .filter(|name| {
            ["log", "tail.log"]
                .iter()
                .any(|suffix| *name == std::ffi::OsStr::new(&format!("{run}.{suffix}")))
        })
        .ok_or_else(|| anyhow!("Unexpected kept log file for run {run}: {}", file.display()))?;
    if !file
        .parent()
        .and_then(std::path::Path::file_name)
        .is_some_and(|parent| parent == "run-logs")
    {
        return Err(anyhow!("Unexpected kept log directory: {}", file.display()));
    }
    Ok(directory.join(name))
}

pub fn kept_ranges(data_dir: &std::path::Path, run: &str) -> Result<Vec<KeptRange>> {
    let directory = data_dir.join("run-logs");
    let path = directory.join(format!("{run}.ranges.json"));
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut ranges: Vec<KeptRange> = serde_json::from_slice(&bytes)
                .with_context(|| format!("Read the saved log ranges in {}", path.display()))?;
            for range in &mut ranges {
                range.file = kept_file(&directory, run, &range.file)
                    .with_context(|| format!("Resolve saved log ranges in {}", path.display()))?;
            }
            Ok(ranges)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => {
            Err(error).with_context(|| format!("Read saved log ranges in {}", path.display()))
        }
    }
}

pub fn repair_kept_log_paths(data_dir: &std::path::Path) -> Result<()> {
    let directory = data_dir.join("run-logs");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("Read {}", directory.display())),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(run) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".ranges.json"))
        else {
            continue;
        };
        let path = entry.path();
        if !entry.file_type()?.is_file() {
            return Err(anyhow!(
                "Expected a saved log manifest at {}",
                path.display()
            ));
        }
        let bytes = std::fs::read(&path).with_context(|| format!("Read {}", path.display()))?;
        let mut ranges: Vec<serde_json::Value> = serde_json::from_slice(&bytes)
            .with_context(|| format!("Read the saved log ranges in {}", path.display()))?;
        let mut changed = false;
        for range in &mut ranges {
            let file = range
                .get_mut("file")
                .ok_or_else(|| anyhow!("Missing kept log file in {}", path.display()))?;
            let old: PathBuf = serde_json::from_value(file.clone())
                .with_context(|| format!("Read kept log file in {}", path.display()))?;
            let new = kept_file(&directory, run, &old)
                .with_context(|| format!("Resolve saved log ranges in {}", path.display()))?;
            if new != old {
                *file = serde_json::to_value(new)?;
                changed = true;
            }
        }
        if changed {
            system::paths::atomic_write_with_mode(
                &path,
                &serde_json::to_vec(&ranges)?,
                Some(0o600),
            )?;
        }
    }
    Ok(())
}

pub fn keep_ranges(data_dir: &std::path::Path, run: &str, ranges: Vec<KeptRange>) -> Result<()> {
    let manifest = data_dir.join("run-logs").join(format!("{run}.ranges.json"));
    let old = kept_ranges(data_dir, run)?;
    system::paths::atomic_write_with_mode(&manifest, &serde_json::to_vec(&ranges)?, Some(0o600))?;
    for range in old {
        if !ranges.iter().any(|kept| kept.file == range.file) {
            std::fs::remove_file(range.file)?;
        }
    }
    Ok(())
}

pub fn kept_log(data_dir: &std::path::Path, run: &str) -> Result<Vec<KeptRange>> {
    let directory = data_dir.join("run-logs");
    let mut kept = kept_ranges(data_dir, run)?;
    let mut partials = Vec::new();
    for suffix in ["log", "tail.log"] {
        let marker = directory.join(format!("{run}.{suffix}.part.json"));
        let bytes = match std::fs::read(&marker) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Read partial log range in {}", marker.display()))
            }
        };
        let (ident, offset, synced): (compute::backend::FileIdent, u64, u64) =
            serde_json::from_slice(&bytes)
                .with_context(|| format!("Read the partial log range in {}", marker.display()))?;
        let part = directory.join(format!("{run}.{suffix}.part"));
        let written = match std::fs::metadata(&part) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let len = synced.min(written);
        if len != 0 {
            let modified = std::fs::metadata(&marker)?.modified()?;
            partials.push((
                modified,
                suffix,
                KeptRange {
                    offset,
                    len,
                    file: part,
                    ident,
                    eof: false,
                },
            ));
        }
    }
    let newest = partials
        .iter()
        .max_by_key(|partial| partial.0)
        .map(|p| p.2.ident.clone());
    if let Some(generation) = newest {
        kept.retain(|range| range.ident == generation);
        for (_, suffix, partial) in partials.into_iter().filter(|p| p.2.ident == generation) {
            let whole = directory.join(format!("{run}.{suffix}"));
            let superseded = |range: &KeptRange| {
                range.file == whole && range.offset == partial.offset && range.len >= partial.len
            };
            if kept.iter().any(superseded) {
                continue;
            }
            kept.retain(|range| range.file != whole);
            kept.push(partial);
        }
        kept.sort_by_key(|range| range.offset);
    }
    Ok(kept)
}

pub fn kept_page(
    kept: &[KeptRange],
    range: &ByteRange,
    expected: Option<&compute::backend::FileIdent>,
) -> Result<Option<LogPage>> {
    use std::io::{Read, Seek, SeekFrom};
    let known_len = kept
        .iter()
        .filter(|range| range.eof)
        .map(|range| range.offset + range.len)
        .max();
    let mut cursor = range.start;
    let mut bytes = Vec::new();
    let mut identity = None;
    let mut eof = false;
    while let Some(kept) = kept
        .iter()
        .filter(|kept| {
            kept.offset <= cursor
                && (cursor < kept.offset.saturating_add(kept.len)
                    || kept.eof && cursor == kept.offset.saturating_add(kept.len))
        })
        .max_by_key(|kept| kept.offset)
    {
        if identity.as_ref().is_some_and(|ident| *ident != kept.ident) {
            break;
        }
        if expected.is_some_and(|ident| *ident != kept.ident) {
            return Ok(Some(LogPage::Reset {
                info: Some(supervisor_shared::messages::LogInfo {
                    ident: kept.ident.clone(),
                    len: known_len.unwrap_or(kept.offset + kept.len),
                }),
            }));
        }
        identity = Some(kept.ident.clone());
        let end = range.end.min(kept.offset + kept.len);
        let mut file = std::fs::File::open(&kept.file)
            .with_context(|| format!("Open kept log {}", kept.file.display()))?;
        file.seek(SeekFrom::Start(cursor - kept.offset))?;
        let previous = bytes.len();
        bytes.resize(previous + (end - cursor) as usize, 0);
        file.read_exact(&mut bytes[previous..])
            .with_context(|| format!("Read kept log {} at byte {cursor}", kept.file.display()))?;
        cursor = end;
        eof = kept.eof && cursor == kept.offset + kept.len;
        if cursor == range.end || eof {
            break;
        }
    }
    Ok(identity.map(|ident| LogPage::Data {
        len: known_len,
        ident,
        start: range.start,
        bytes,
        eof,
    }))
}
