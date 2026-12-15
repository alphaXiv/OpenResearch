#[cfg(target_os = "macos")]
mod imp {
    use std::path::{Path, PathBuf};

    use system::error::{anyhow, Result};

    const SESSION_COOKIES: &[&str] = &["overleaf_session2", "overleaf.sid", "sharelatex.sid"];

    pub struct Imported {
        pub source: String,
        pub cookie: String,
    }

    pub fn import_session(host: &str) -> Result<Option<Imported>> {
        let mut denied = None;
        for browser in chromium_browsers() {
            match browser.read(host) {
                Ok(Some(cookie)) => {
                    return Ok(Some(Imported {
                        source: browser.name.to_string(),
                        cookie,
                    }))
                }
                Ok(None) => {}
                Err(e) => denied = denied.or(Some(e)),
            }
        }
        match firefox_session(host) {
            Ok(Some(cookie)) => {
                return Ok(Some(Imported {
                    source: "Firefox".to_string(),
                    cookie,
                }))
            }
            Ok(None) => {}
            Err(e) => denied = denied.or(Some(e)),
        }
        match denied {
            Some(e) => Err(e),
            None => Ok(None),
        }
    }

    fn home() -> PathBuf {
        system::config::home_dir().unwrap_or_default()
    }

    fn unix_now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn chromium_expired(expires_utc: i64) -> bool {
        const EPOCH_1601_TO_1970_SECS: i64 = 11_644_473_600;
        expires_utc != 0 && expires_utc < (unix_now() + EPOCH_1601_TO_1970_SECS) * 1_000_000
    }

    fn firefox_expired(expiry: i64) -> bool {
        expiry != 0 && expiry < unix_now()
    }

    fn host_matches(cookie_host: &str, host: &str) -> bool {
        let cookie_host = cookie_host.trim_start_matches('.');
        host == cookie_host || host.ends_with(&format!(".{cookie_host}"))
    }

    fn pick(
        rows: Vec<(String, String, i64)>,
        host: &str,
        rows_host: impl Fn(usize) -> String,
    ) -> Option<String> {
        let mut best: Option<(usize, (usize, std::cmp::Reverse<i64>))> = None;
        for (i, (name, value, expiry)) in rows.iter().enumerate() {
            let Some(rank) = SESSION_COOKIES.iter().position(|c| c == name) else {
                continue;
            };
            if value.is_empty() || !host_matches(&rows_host(i), host) {
                continue;
            }
            let key = (rank, std::cmp::Reverse(*expiry));
            if best.is_none_or(|(_, best_key)| key < best_key) {
                best = Some((i, key));
            }
        }
        best.map(|(i, _)| format!("{}={}", rows[i].0, rows[i].1))
    }

    fn read_sqlite<T>(
        path: &Path,
        query: &str,
        row: impl Fn(&rusqlite::Row) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        if !path.exists() {
            return Ok(Vec::new());
        }
        let copy =
            std::env::temp_dir().join(format!("orx-cookies-{}.sqlite", uuid::Uuid::new_v4()));
        std::fs::copy(path, &copy)?;
        for suffix in ["-wal", "-shm"] {
            let sidecar = path.with_file_name(format!(
                "{}{suffix}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            if sidecar.exists() {
                let _ = std::fs::copy(&sidecar, format!("{}{suffix}", copy.display()));
            }
        }
        let result = (|| {
            let conn = rusqlite::Connection::open_with_flags(
                &copy,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            let mut stmt = conn.prepare(query)?;
            let rows = stmt
                .query_map([], |r| row(r))?
                .collect::<rusqlite::Result<Vec<T>>>()?;
            Ok(rows)
        })();
        let _ = std::fs::remove_file(&copy);
        result.map_err(|e: rusqlite::Error| anyhow!("could not read the cookie store: {e}"))
    }

    struct Chromium {
        name: &'static str,
        support: &'static str,
        keychain: (&'static str, &'static str),
    }

    fn chromium_browsers() -> Vec<Chromium> {
        vec![
            Chromium {
                name: "Google Chrome",
                support: "Google/Chrome",
                keychain: ("Chrome Safe Storage", "Chrome"),
            },
            Chromium {
                name: "Microsoft Edge",
                support: "Microsoft Edge",
                keychain: ("Microsoft Edge Safe Storage", "Microsoft Edge"),
            },
            Chromium {
                name: "Brave",
                support: "BraveSoftware/Brave-Browser",
                keychain: ("Brave Safe Storage", "Brave"),
            },
            Chromium {
                name: "Arc",
                support: "Arc/User Data",
                keychain: ("Arc Safe Storage", "Arc"),
            },
            Chromium {
                name: "Vivaldi",
                support: "Vivaldi",
                keychain: ("Vivaldi Safe Storage", "Vivaldi"),
            },
            Chromium {
                name: "Chromium",
                support: "Chromium",
                keychain: ("Chromium Safe Storage", "Chromium"),
            },
        ]
    }

    impl Chromium {
        fn root(&self) -> PathBuf {
            home()
                .join("Library/Application Support")
                .join(self.support)
        }

        fn cookie_files(&self) -> Vec<PathBuf> {
            let root = self.root();
            let Ok(entries) = std::fs::read_dir(&root) else {
                return Vec::new();
            };
            let mut files = Vec::new();
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                for tail in ["Network/Cookies", "Cookies"] {
                    let file = entry.path().join(tail);
                    if file.is_file() {
                        files.push(file);
                    }
                }
            }
            files
        }

        fn read(&self, host: &str) -> Result<Option<String>> {
            let mut candidates: Vec<(String, String, Vec<u8>, i64)> = Vec::new();
            for file in self.cookie_files() {
                let read = read_sqlite(
                    &file,
                    "SELECT host_key, name, encrypted_value, expires_utc FROM cookies",
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Vec<u8>>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    },
                )?;
                for (host_key, name, encrypted, expiry) in read {
                    if host_matches(&host_key, host)
                        && SESSION_COOKIES.contains(&name.as_str())
                        && !chromium_expired(expiry)
                    {
                        candidates.push((host_key, name, encrypted, expiry));
                    }
                }
            }
            if candidates.is_empty() {
                return Ok(None);
            }
            let key = self.key()?;
            let mut rows: Vec<(String, String, i64)> = Vec::new();
            let mut hosts: Vec<String> = Vec::new();
            for (host_key, name, encrypted, expiry) in candidates {
                if let Some(value) = decrypt(&encrypted, &key) {
                    hosts.push(host_key);
                    rows.push((name, value, expiry));
                }
            }
            let hosts_clone = hosts.clone();
            Ok(pick(rows, host, move |i| hosts_clone[i].clone()))
        }

        fn key(&self) -> Result<[u8; 16]> {
            let (service, account) = self.keychain;
            let output = system::process::command("security")
                .args(["find-generic-password", "-w", "-s", service, "-a", account])
                .output()
                .map_err(|e| anyhow!("could not ask the Keychain for {}'s key: {e}", self.name))?;
            if !output.status.success() {
                return Err(anyhow!(
                    "{} would not release its cookie key from the Keychain.",
                    self.name
                ));
            }
            let secret = String::from_utf8_lossy(&output.stdout);
            Ok(derive_key(secret.trim().as_bytes()))
        }
    }

    fn derive_key(secret: &[u8]) -> [u8; 16] {
        pbkdf2::pbkdf2_hmac_array::<sha1::Sha1, 16>(secret, b"saltysalt", 1003)
    }

    fn decrypt(encrypted: &[u8], key: &[u8; 16]) -> Option<String> {
        use cbc::cipher::block_padding::Pkcs7;
        use cbc::cipher::{BlockDecryptMut, KeyIvInit};
        if encrypted.is_empty() {
            return None;
        }
        if !encrypted.starts_with(b"v10") {
            return String::from_utf8(encrypted.to_vec()).ok();
        }
        let mut buf = encrypted[3..].to_vec();
        if buf.is_empty() || !buf.len().is_multiple_of(16) {
            return None;
        }
        let iv = [0x20u8; 16];
        let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), &iv.into())
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .ok()?;
        Some(decode_plaintext(plain))
    }

    fn decode_plaintext(plain: &[u8]) -> String {
        if let Ok(text) = std::str::from_utf8(plain) {
            if text.chars().all(|c| !c.is_control()) {
                return text.to_string();
            }
        }
        if plain.len() > 32 {
            if let Ok(text) = std::str::from_utf8(&plain[32..]) {
                return text.to_string();
            }
        }
        String::from_utf8_lossy(plain).into_owned()
    }

    fn firefox_session(host: &str) -> Result<Option<String>> {
        let profiles = home().join("Library/Application Support/Firefox/Profiles");
        let Ok(entries) = std::fs::read_dir(&profiles) else {
            return Ok(None);
        };
        let mut rows: Vec<(String, String, i64)> = Vec::new();
        let mut hosts: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let file = entry.path().join("cookies.sqlite");
            let Ok(read) = read_sqlite(
                &file,
                "SELECT host, name, value, expiry FROM moz_cookies",
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            ) else {
                continue;
            };
            for (host_key, name, value, expiry) in read {
                if host_matches(&host_key, host)
                    && SESSION_COOKIES.contains(&name.as_str())
                    && !firefox_expired(expiry)
                {
                    hosts.push(host_key);
                    rows.push((name, value, expiry));
                }
            }
        }
        let hosts_clone = hosts.clone();
        Ok(pick(rows, host, move |i| hosts_clone[i].clone()))
    }
}

pub const SUPPORTED: bool = cfg!(target_os = "macos");

#[cfg(target_os = "macos")]
pub use imp::import_session;

#[cfg(not(target_os = "macos"))]
pub struct Imported {
    pub source: String,
    pub cookie: String,
}

#[cfg(not(target_os = "macos"))]
pub fn import_session(_host: &str) -> system::error::Result<Option<Imported>> {
    Ok(None)
}
