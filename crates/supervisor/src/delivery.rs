use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::JoinHandle;

pub struct Delivery {
    part: PathBuf,
    tar: Child,
    input: Option<ChildStdin>,
    errors: Option<JoinHandle<Vec<u8>>>,
    hash: Sha256,
    len: u64,
}

impl Delivery {
    pub fn begin(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let part = fresh_part(dir)?;
        let mut tar = Command::new("tar")
            .args(["-xf", "-", "-C"])
            .arg(&part)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| io::Error::other(format!("could not run tar: {error}")))?;
        let input = tar.stdin.take();
        let errors = tar.stderr.take().map(|mut stderr| {
            std::thread::spawn(move || {
                let mut errors = Vec::new();
                let _ = stderr.read_to_end(&mut errors);
                errors
            })
        });
        Ok(Self {
            part,
            tar,
            input,
            errors,
            hash: Sha256::new(),
            len: 0,
        })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn part(&self) -> &Path {
        &self.part
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.hash.update(bytes);
        self.len += bytes.len() as u64;
        let Some(input) = &mut self.input else {
            return Ok(());
        };
        match input.write_all(bytes) {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => self.unpacked(),
            result => result,
        }
    }

    pub fn finish(&mut self, sha: &str) -> io::Result<()> {
        self.unpacked()?;
        if format!("{:x}", self.hash.clone().finalize()) != sha {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the source changed on its way here",
            ));
        }
        Ok(())
    }

    fn unpacked(&mut self) -> io::Result<()> {
        self.input = None;
        let status = self.tar.wait()?;
        let errors = self.errors.take().and_then(|errors| errors.join().ok());
        if status.success() {
            return Ok(());
        }
        Err(tar_failure(
            &errors.unwrap_or_default(),
            &status.to_string(),
        ))
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.tar.kill();
        let _ = self.tar.wait();
        discard(&self.part);
    }
}

fn discard(path: &Path) {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            eprintln!("could not remove {}: {error}", path.display());
        }
        _ => {}
    }
}

/// Each attempt unpacks into its own `repo.part.*`, since a tar left running by an attempt
/// that died keeps writing into the one it was given.
pub fn fresh_part(dir: &Path) -> io::Result<PathBuf> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("repo."))
        {
            let retired = dir.join(format!("repo.old.{}", supervisor_shared::files::nonce()?));
            match fs::rename(&path, &retired) {
                Ok(()) => discard(&retired),
                Err(error) => eprintln!("could not remove {}: {error}", path.display()),
            }
        }
    }
    let part = dir.join(format!("repo.part.{}", supervisor_shared::files::nonce()?));
    fs::create_dir(&part)?;
    Ok(part)
}

pub fn tar_failure(stderr: &[u8], status: &str) -> io::Error {
    let stderr = String::from_utf8_lossy(stderr);
    io::Error::other(match stderr.lines().find(|line| !line.trim().is_empty()) {
        Some(line) => line.trim().to_owned(),
        None => format!("tar failed ({status})"),
    })
}
