use std::collections::BTreeMap;

use crate::error::{anyhow, Result};

const SERVICE: &str = "OpenResearch SSH";

pub fn kaggle_token(id: &str) -> Result<Option<String>> {
    platform::read("OpenResearch Kaggle", id)?
        .map(|bytes| {
            String::from_utf8(bytes)
                .map(|s| s.trim().to_owned())
                .map_err(Into::into)
        })
        .transpose()
}

pub fn set_kaggle_token(id: &str, token: Option<&str>) -> Result<()> {
    match token {
        Some(value) => platform::write("OpenResearch Kaggle", id, value.as_bytes()),
        None => platform::delete("OpenResearch Kaggle", id),
    }
}

pub type Answers = BTreeMap<String, String>;

pub fn load(alias: &str) -> Result<Answers> {
    match platform::read(SERVICE, alias)? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| anyhow!("The saved SSH password for {alias} is unreadable: {error}")),
        None => Ok(Answers::new()),
    }
}

pub fn save(alias: &str, answers: &Answers) -> Result<()> {
    if answers.is_empty() {
        return platform::delete(SERVICE, alias);
    }
    platform::write(SERVICE, alias, &serde_json::to_vec(answers)?)
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use security_framework::passwords;

    const NOT_FOUND: i32 = -25300;

    pub(super) fn read(service: &str, alias: &str) -> Result<Option<Vec<u8>>> {
        match passwords::get_generic_password(service, alias) {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(anyhow!(
                "Could not read the Keychain item for {alias}: {error}"
            )),
        }
    }

    pub(super) fn write(service: &str, alias: &str, secret: &[u8]) -> Result<()> {
        passwords::set_generic_password(service, alias, secret)
            .map_err(|error| anyhow!("Could not save {alias} credential in the Keychain: {error}"))
    }

    pub(super) fn delete(service: &str, alias: &str) -> Result<()> {
        match passwords::delete_generic_password(service, alias) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == NOT_FOUND => Ok(()),
            Err(error) => Err(anyhow!(
                "Could not remove the Keychain item for {alias}: {error}"
            )),
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    fn target(service: &str, alias: &str) -> Vec<u16> {
        format!("{service}: {alias}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(super) fn read(service: &str, alias: &str) -> Result<Option<Vec<u8>>> {
        let target = target(service, alias);
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated and `credential` is a writable out-pointer, both
        // outliving the call.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            // SAFETY: GetLastError only reads this thread's last-error value.
            let error = unsafe { GetLastError() };
            if error == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(anyhow!(
                "Could not read the Credential Manager item for {alias}: {}",
                std::io::Error::from_raw_os_error(error as i32)
            ));
        }
        // SAFETY: a successful CredReadW points `credential` at a record it allocated, whose
        // blob holds CredentialBlobSize bytes; an empty blob may be null, so it is not sliced.
        let secret = unsafe {
            let credential = &*credential;
            if credential.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(
                    credential.CredentialBlob,
                    credential.CredentialBlobSize as usize,
                )
                .to_vec()
            }
        };
        // SAFETY: `credential` came from CredReadW, is freed once, and `secret` no longer borrows it.
        unsafe { CredFree(credential.cast()) };
        Ok(Some(secret))
    }

    pub(super) fn write(service: &str, alias: &str, secret: &[u8]) -> Result<()> {
        let mut target = target(service, alias);
        let mut secret = secret.to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: `credential` points into `target` (NUL-terminated) and `secret`, both alive for
        // the call; CredWriteW copies what it keeps.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(anyhow!(
                "Could not save {alias} credential in Credential Manager: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    pub(super) fn delete(service: &str, alias: &str) -> Result<()> {
        let target = target(service, alias);
        // SAFETY: `target` is NUL-terminated and outlives the call.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            // SAFETY: GetLastError only reads this thread's last-error value.
            let error = unsafe { GetLastError() };
            if error != ERROR_NOT_FOUND {
                return Err(anyhow!(
                    "Could not remove the Credential Manager item for {alias}: {}",
                    std::io::Error::from_raw_os_error(error as i32)
                ));
            }
        }
        Ok(())
    }
}

#[cfg(all(not(target_os = "macos"), not(windows)))]
mod platform {
    use super::*;
    use std::io::Write as _;
    use std::process::Stdio;

    fn attribute(service: &str) -> &'static str {
        if service == SERVICE {
            "openresearch-ssh"
        } else {
            "openresearch-kaggle"
        }
    }

    fn secret_tool(args: &[&str], input: Option<&[u8]>) -> Result<std::process::Output> {
        let mut child = crate::process::command("secret-tool")
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    anyhow!("Saving credentials needs secret-tool (libsecret-tools) and a keyring.")
                } else {
                    anyhow!("Could not run secret-tool: {error}")
                }
            })?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input)?;
        }
        Ok(child.wait_with_output()?)
    }

    pub(super) fn read(service: &str, alias: &str) -> Result<Option<Vec<u8>>> {
        let output = secret_tool(
            &["lookup", "service", attribute(service), "host", alias],
            None,
        )?;
        if output.status.success() {
            return Ok(Some(output.stdout));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.trim().is_empty() {
            return Ok(None);
        }
        Err(anyhow!(
            "Could not read the keyring item for {alias}: {}",
            stderr.trim()
        ))
    }

    pub(super) fn write(service: &str, alias: &str, secret: &[u8]) -> Result<()> {
        let label = format!("{service}: {alias}");
        let output = secret_tool(
            &[
                "store",
                "--label",
                &label,
                "service",
                attribute(service),
                "host",
                alias,
            ],
            Some(secret),
        )?;
        if !output.status.success() {
            return Err(anyhow!(
                "Could not save {alias} credential in the keyring: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }

    pub(super) fn delete(service: &str, alias: &str) -> Result<()> {
        let output = secret_tool(
            &["clear", "service", attribute(service), "host", alias],
            None,
        )?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() && !stderr.trim().is_empty() {
            return Err(anyhow!(
                "Could not remove the keyring item for {alias}: {}",
                stderr.trim()
            ));
        }
        Ok(())
    }
}
