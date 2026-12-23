fn main() {
    if std::path::Path::new("../../ui/dist").exists() {
        println!("cargo:rerun-if-changed=../../ui/dist");
    }

    println!("cargo:rerun-if-env-changed=ORX_OFFICIAL_RELEASE_BUILD");
    println!("cargo:rerun-if-env-changed=ORX_DESKTOP_CANARY_TAG");
    println!("cargo:rerun-if-env-changed=ORX_DESKTOP_CANARY_SHA");
    println!("cargo:rerun-if-env-changed=GITHUB_ACTIONS");
    println!("cargo:rerun-if-env-changed=GITHUB_REPOSITORY");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");

    let canary_tag = std::env::var("ORX_DESKTOP_CANARY_TAG").ok();
    let canary_sha = std::env::var("ORX_DESKTOP_CANARY_SHA").ok();
    assert_eq!(
        canary_tag.is_some(),
        canary_sha.is_some(),
        "canary builds need both a tag and source SHA"
    );
    if let Some(sha) = &canary_sha {
        assert!(
            sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "invalid canary source SHA"
        );
        if std::env::var("ORX_OFFICIAL_RELEASE_BUILD").as_deref() == Ok("1") {
            assert_eq!(
                std::env::var("GITHUB_SHA").as_deref(),
                Ok(sha.as_str()),
                "canary source SHA must match the workflow commit"
            );
        }
    }

    let channel = match std::env::var("ORX_OFFICIAL_RELEASE_BUILD") {
        Ok(value)
            if value == "1"
                && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && std::env::var("GITHUB_REPOSITORY").as_deref() == Ok("alphaXiv/OpenResearch") =>
        {
            "production"
        }
        Ok(value) if value == "1" => panic!(
            "ORX_OFFICIAL_RELEASE_BUILD=1 is only valid in alphaXiv/OpenResearch GitHub Actions"
        ),
        Ok(value) => {
            panic!("ORX_OFFICIAL_RELEASE_BUILD must be unset or exactly `1`, got `{value}`")
        }
        Err(std::env::VarError::NotPresent) => "development",
        Err(std::env::VarError::NotUnicode(_)) => {
            panic!("ORX_OFFICIAL_RELEASE_BUILD must be valid UTF-8")
        }
    };

    println!("cargo:rustc-env=ORX_BUILD_CHANNEL={channel}");

    println!("cargo:rustc-check-cfg=cfg(desktop_app)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let linux_desktop = os == "linux" && std::env::var_os("CARGO_FEATURE_DESKTOP").is_some();
    if os == "macos" || os == "windows" || linux_desktop {
        println!("cargo:rustc-cfg=desktop_app");
    }

    embed_windows_icon();
}

fn embed_windows_icon() {
    println!("cargo:rerun-if-changed=../../packaging/windows/OpenResearch.ico");
    println!("cargo:rerun-if-changed=../../packaging/windows/orx.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let windows = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("..")
        .join("..")
        .join("packaging")
        .join("windows");
    let icon = windows.join("OpenResearch.ico");
    let rc = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.rc");
    let escape = |path: std::path::PathBuf| path.display().to_string().replace('\\', "\\\\");
    let manifest = windows.join("orx.manifest");
    std::fs::write(
        &rc,
        format!(
            "1 ICON \"{}\"\n1 24 \"{}\"\n",
            escape(icon),
            escape(manifest)
        ),
    )
    .unwrap();
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
