use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use system::error::{anyhow, Result};

#[derive(Deserialize)]
struct Cursor {
    generation: String,
    bytes: u64,
}

struct Paths {
    base: PathBuf,
}
impl Paths {
    fn new(run: &str) -> Self {
        Self {
            base: crate::store::log_path(&system::data_dir::data_dir(), run),
        }
    }
    fn cursor(&self) -> PathBuf {
        self.base.with_extension("cursor.json")
    }
    fn lock(&self) -> Result<fd_lock::RwLock<std::fs::File>> {
        std::fs::create_dir_all(
            self.base
                .parent()
                .ok_or_else(|| anyhow!("Missing log directory"))?,
        )?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.base.with_extension("cursor.lock"))?;
        Ok(fd_lock::RwLock::new(file))
    }

    fn version(&self, generation: &str) -> Result<PathBuf> {
        let generation = uuid::Uuid::parse_str(generation)?;
        Ok(self.base.with_extension(format!("{generation}.log")))
    }
}
fn load(path: &Path) -> Result<Option<Cursor>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
pub(crate) struct Snapshot {
    pub generation: String,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub size: u64,
}

pub(crate) fn read(run: &str, offset: u64, limit: u64, expected: Option<&str>) -> Result<Snapshot> {
    read_at(&Paths::new(run), offset, limit, expected)
}

pub(crate) fn read_from(
    data_dir: &Path,
    run: &str,
    offset: u64,
    limit: u64,
    expected: Option<&str>,
) -> Result<Snapshot> {
    read_at(
        &Paths {
            base: crate::store::log_path(data_dir, run),
        },
        offset,
        limit,
        expected,
    )
}

fn read_at(paths: &Paths, offset: u64, limit: u64, expected: Option<&str>) -> Result<Snapshot> {
    let lock = paths.lock()?;
    let _guard = lock.read()?;
    let cursor = load(&paths.cursor())?;
    let (path, generation, size) = match cursor {
        Some(cursor) => (
            paths.version(&cursor.generation)?,
            cursor.generation,
            cursor.bytes,
        ),
        None => {
            let path = paths.base.clone();
            let size = std::fs::metadata(&path).map_or(0, |file| file.len());
            (path, "legacy".to_owned(), size)
        }
    };
    let offset = if expected.is_some_and(|expected| expected != generation) || offset > size {
        0
    } else {
        offset
    };
    let mut bytes = Vec::new();
    match std::fs::File::open(&path) {
        Ok(mut file) => {
            file.seek(SeekFrom::Start(offset))?;
            file.take(limit.min(size.saturating_sub(offset)))
                .read_to_end(&mut bytes)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && size == 0 => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Snapshot {
        generation,
        offset,
        bytes,
        size,
    })
}

pub(crate) fn open_current(base: PathBuf) -> Result<(std::fs::File, PathBuf, u64)> {
    let paths = Paths { base };
    let lock = paths.lock()?;
    let _guard = lock.read()?;
    #[derive(Deserialize)]
    struct EngineCursor {
        offset: u64,
    }
    let engine_cursor: Option<EngineCursor> =
        match std::fs::read(paths.base.with_extension("engine-cursor.json")) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
    let (path, size) = if let Some(cursor) = engine_cursor {
        (paths.base, cursor.offset)
    } else {
        match load(&paths.cursor())? {
            Some(cursor) => (paths.version(&cursor.generation)?, cursor.bytes),
            None => {
                let path = paths.base;
                let size = std::fs::metadata(&path)?.len();
                (path, size)
            }
        }
    };
    Ok((std::fs::File::open(&path)?, path, size))
}
