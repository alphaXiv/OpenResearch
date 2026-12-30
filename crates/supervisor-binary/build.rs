use sha2::{Digest, Sha256};

fn main() {
    println!("cargo:rerun-if-env-changed=ORX_OFFICIAL_RELEASE_BUILD");
    embed_host_binaries(std::env::var("ORX_OFFICIAL_RELEASE_BUILD").as_deref() == Ok("1"));
}

fn embed_host_binaries(required: bool) {
    use std::{fmt::Write, path::PathBuf};

    println!("cargo:rerun-if-env-changed=ORX_EMBED_HOST_DIR");
    let mut generated = String::from("&[\n");
    if let Some(directory) = std::env::var_os("ORX_EMBED_HOST_DIR") {
        let workspace =
            PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
        let directory = std::path::absolute(workspace.join(directory)).unwrap();
        println!("cargo:rerun-if-changed={}", directory.display());
        for (host_os, arch) in [
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("darwin", "universal"),
        ] {
            let path = directory.join(format!("orx-host-{host_os}-{arch}"));
            if !path.exists() && !required {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap_or_else(|error| {
                panic!(
                    "Missing {}: {error}; run node scripts/build-host.mjs",
                    path.display()
                )
            });
            assert!(
                !bytes.is_empty() && bytes.len() <= 8 * 1024 * 1024,
                "Invalid orx-host size: {}",
                path.display()
            );
            let sha = format!("{:x}", Sha256::digest(&bytes));
            // Snapshot the hashed bytes so include_bytes! cannot race an input replacement.
            let snapshot =
                PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join(path.file_name().unwrap());
            std::fs::write(&snapshot, bytes).unwrap();
            let arches: &[&str] = if arch == "universal" {
                &["x86_64", "aarch64"]
            } else {
                std::slice::from_ref(&arch)
            };
            for arch in arches {
                writeln!(
                    generated,
                    "({host_os:?}, {arch:?}, {sha:?}, include_bytes!({snapshot:?}).as_slice()),"
                )
                .unwrap();
            }
        }
    } else {
        assert!(!required, "Official builds require ORX_EMBED_HOST_DIR; run node scripts/build-host.mjs and set it to the output directory");
    }
    generated.push_str("]\n");
    std::fs::write(
        PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("host_binaries.rs"),
        generated,
    )
    .unwrap();
}
