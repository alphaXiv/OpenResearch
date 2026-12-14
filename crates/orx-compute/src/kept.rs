use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use orx_host_proto::LogInfo;
use orx_signals::Snapshot;
use serde::{Deserialize, Serialize};

use crate::api::{Backend, ByteRange, FileIdent, LogFile, LogPage, WatchedRun};
use crate::error::{bail, Context, Result};

const KEEP_WHOLE: u64 = 1 << 30;
const KEEP_HEAD: u64 = 64 << 20;
const KEEP_TAIL: u64 = 256 << 20;

#[derive(Serialize, Deserialize)]
pub struct KeptRange {
    pub offset: u64,
    pub len: u64,
    pub file: PathBuf,
    pub ident: FileIdent,
    pub eof: bool,
}

pub fn kept_ranges(data_dir: &std::path::Path, run: &str) -> Result<Vec<KeptRange>> {
    let path = data_dir.join("run-logs").join(format!("{run}.ranges.json"));
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("Read the saved log ranges in {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => {
            Err(error).with_context(|| format!("Read saved log ranges in {}", path.display()))
        }
    }
}

pub fn keep_ranges(data_dir: &std::path::Path, run: &str, ranges: Vec<KeptRange>) -> Result<()> {
    let manifest = data_dir.join("run-logs").join(format!("{run}.ranges.json"));
    let old = kept_ranges(data_dir, run)?;
    crate::paths::atomic_write_with_mode(&manifest, &serde_json::to_vec(&ranges)?, Some(0o600))?;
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
        let (ident, offset, synced): (FileIdent, u64, u64) = serde_json::from_slice(&bytes)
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
    expected: Option<&FileIdent>,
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
                info: Some(orx_host_proto::LogInfo {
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

pub async fn collect_log(
    data_dir: &Path,
    backend: &dyn Backend,
    run: &WatchedRun,
    progressed: &mut bool,
) -> Result<()> {
    let Some(info) = log_info(backend, run).await? else {
        return Ok(());
    };
    let ident = info.ident;
    let directory = data_dir.join("run-logs");
    for suffix in ["log", "tail.log"] {
        let part = directory.join(format!("{}.{suffix}.part", run.id));
        let marker = directory.join(format!("{}.{suffix}.part.json", run.id));
        let obsolete = std::fs::read(&marker)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<(FileIdent, u64, u64)>(&bytes).ok())
            .is_some_and(|(generation, _, _)| generation != ident);
        if obsolete {
            for path in [part, marker] {
                match std::fs::remove_file(path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(error.into());
                    }
                    _ => {}
                }
            }
        }
    }
    let kept = kept_ranges(data_dir, &run.id)?;
    if kept
        .last()
        .is_some_and(|last| last.eof && last.ident == ident && last.offset + last.len == info.len)
    {
        return Ok(());
    }
    let ranges = if info.len > KEEP_WHOLE {
        vec![
            (0, KEEP_HEAD, "log"),
            (info.len - KEEP_TAIL, info.len, "tail.log"),
        ]
    } else {
        vec![(0, info.len, "log")]
    };
    let last = ranges.len() - 1;
    std::fs::create_dir_all(&directory)?;
    for (index, (start, end, suffix)) in ranges.into_iter().enumerate() {
        let path = directory.join(format!("{}.{suffix}", run.id));
        let part = directory.join(format!("{}.{suffix}.part", run.id));
        let marker = directory.join(format!("{}.{suffix}.part.json", run.id));
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&part)?;
        let recorded = std::fs::read(&marker)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<(FileIdent, u64, u64)>(&bytes).ok())
            .filter(|(kept, at, synced)| *kept == ident && *at == start && *synced <= end - start);
        let synced = recorded.map_or(0, |(_, _, synced)| synced);
        let synced = synced.min(file.metadata()?.len());
        file.set_len(synced)?;
        file.seek(SeekFrom::Start(synced))?;
        let mut cursor = start + synced;
        let mut eof;
        loop {
            let range = ByteRange {
                start: cursor,
                end: end.min(cursor + orx_host_proto::MAX_PAGE_LEN),
            };
            match backend
                .read_log(run, LogFile::Log, range, Some(&ident))
                .await?
            {
                LogPage::Data {
                    start: at,
                    bytes,
                    eof: at_end,
                    ..
                } if at == cursor => {
                    if !bytes.is_empty() {
                        std::io::Write::write_all(&mut file, &bytes)?;
                        file.sync_data()?;
                        cursor += bytes.len() as u64;
                        let progress = serde_json::to_vec(&(&ident, start, cursor - start))?;
                        crate::paths::atomic_write_with_mode(&marker, &progress, Some(0o600))?;
                        *progressed = true;
                    }
                    eof = at_end;
                }
                page => bail!("The log changed during collection: {page:?}"),
            }
            if cursor >= end || eof {
                break;
            }
        }
        if cursor < end {
            bail!("The log ended at byte {cursor} of {end}");
        }
        drop(file);
        std::fs::rename(&part, &path)?;
        let mut kept = kept_ranges(data_dir, &run.id)?;
        kept.retain(|range| {
            range.ident == ident && range.file != path && (index != last || range.offset < start)
        });
        for range in &mut kept {
            range.eof = false;
        }
        kept.push(KeptRange {
            offset: start,
            len: cursor - start,
            file: path,
            ident: ident.clone(),
            eof: index == last && eof,
        });
        kept.sort_by_key(|range| range.offset);
        keep_ranges(data_dir, &run.id, kept)?;
        match std::fs::remove_file(&marker) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

pub async fn log_info(backend: &dyn Backend, run: &WatchedRun) -> Result<Option<LogInfo>> {
    let probe = ByteRange {
        start: u64::MAX - 1,
        end: u64::MAX,
    };
    match backend.read_log(run, LogFile::Log, probe, None).await? {
        LogPage::Reset { info } => Ok(info),
        LogPage::Data { .. } => bail!("The host answered a length probe with data"),
    }
}

pub type FileStamp = (u64, i128, u64);

pub fn stamp_of(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128);
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    Some((meta.len(), modified, inode))
}

pub type Received = HashMap<String, (Option<FileStamp>, Arc<Snapshot>)>;

pub fn received() -> &'static Mutex<Received> {
    static RECEIVED: OnceLock<Mutex<Received>> = OnceLock::new();
    RECEIVED.get_or_init(Mutex::default)
}

pub fn hand_over(path: &Path, snapshot: &Snapshot) {
    let Some(run) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return;
    };
    let stamp = stamp_of(path);
    if let Ok(mut received) = received().lock() {
        if received.len() >= 256 && !received.contains_key(run) {
            received.clear();
        }
        received.insert(run.to_owned(), (stamp, Arc::new(snapshot.clone())));
    }
}
