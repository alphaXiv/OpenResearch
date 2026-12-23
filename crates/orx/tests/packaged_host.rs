// Separate test crate; commands inherit the terminal environment.
#![cfg(unix)]

#[path = "common/home.rs"]
mod home;
mod support;

use sha2::{Digest, Sha256};
use std::fs;
use std::time::{Duration, Instant};
use support::{Process, Sshd};

#[test]
#[ignore = "requires an orx built with embedded hosts; release CI supplies ORX_PACKAGED_BINARY"]
fn packaged_orx_bootstraps_host_without_binary_directory() {
    let binary = std::env::var_os("ORX_PACKAGED_BINARY")
        .expect("set ORX_PACKAGED_BINARY to the orx built with embedded hosts");
    let server = Sshd::start().unwrap();
    let local = server.directory().join("laptop");
    fs::create_dir_all(&local).unwrap();
    let data = local.join("data");
    let command = || {
        let mut command = system::process::command(&binary);
        home::isolate_home(&mut command, &local)
            .env("XDG_CONFIG_HOME", local.join("config"))
            .env("ORX_DATA_DIR", &data)
            .env("ORX_SSH_CONFIG", server.config_path())
            .env("ORX_NO_UPDATE_CHECK", "1")
            .env_remove("ORX_HOST_BIN_DIR")
            .env_remove("ORX_LOCAL_SESSION")
            .env_remove("ORX_UP_PORT")
            .env_remove("ORX_UP_AUTH_TOKEN")
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_CLIENT")
            .env_remove("SSH_TTY")
            .arg("--no-telemetry");
        command
    };
    let up = || {
        let app = Process::spawn(command().args(["up", "--no-browser", "--port", "0"])).unwrap();
        let deadline = Instant::now() + Duration::from_secs(45);
        while !app.stderr().unwrap().contains("orx up: dashboard on") {
            assert!(
                Instant::now() < deadline,
                "orx up did not start: {}",
                app.stderr().unwrap()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        app
    };
    let stop = |mut app: Process| {
        let signalled = system::process::command("kill")
            .args(["-TERM", &app.pid().to_string()])
            .status()
            .unwrap();
        assert!(signalled.success(), "{signalled:?}");
        let stopped = app.wait(Duration::from_secs(30)).unwrap();
        assert!(stopped.status.success(), "{stopped:?}");
    };
    fs::write(
        local.join(".gitconfig"),
        "[user]\n\tname = Packaged Host\n\temail = packaged-host@example.com\n",
    )
    .unwrap();
    let orx = |arguments: &[&str]| {
        let output = Process::spawn(command().args(arguments))
            .unwrap()
            .wait(Duration::from_secs(60))
            .unwrap();
        assert!(output.status.success(), "orx {arguments:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let app = up();
    let stderr = app.stderr().unwrap();
    let url = stderr
        .split("orx up: dashboard on ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap();
    let created: serde_json::Value = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let response = system::net::loopback_client()
            .build()
            .unwrap()
            .post(format!("{url}/api/projects"))
            .header("origin", url)
            .json(&serde_json::json!({
                "name": "Packaged host",
                "path": local.join("project"),
                "createFolder": true,
                "requireNewFolder": true,
                "initializeGit": true,
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        assert!(status.is_success(), "create project: {status} {body}");
        serde_json::from_str(&body).unwrap()
    });
    let project = created["project"]["id"].as_str().unwrap();
    let experiment = orx(&[
        "create-experiment",
        project,
        "--title",
        "Packaged host",
        "--run-command",
        "echo packaged host smoke",
    ]);
    let experiment = experiment
        .lines()
        .find_map(|line| line.trim().strip_prefix("id:"))
        .unwrap()
        .trim();
    let bin = server.home().join(".orx/engine/bin");
    assert!(!bin.exists());
    orx(&[
        "exp",
        "run",
        experiment,
        "--backend",
        "ssh",
        "--host",
        server.alias(),
    ]);
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status: serde_json::Value =
            serde_json::from_str(&orx(&["exp", "status", experiment, "--json"])).unwrap();
        if status["status"] == "done" {
            break;
        }
        assert!(
            Instant::now() < deadline && status["status"] != "failed",
            "packaged host did not finish the run: {status}\n{}",
            app.stderr().unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    stop(app);
    let uploaded: Vec<_> = fs::read_dir(bin)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(uploaded.len(), 1, "{uploaded:?}");
    let bytes = fs::read(&uploaded[0]).unwrap();
    let sha = format!("{:x}", Sha256::digest(&bytes));
    assert_eq!(
        uploaded[0].file_name().unwrap().to_str().unwrap(),
        format!("orx-host-{sha}")
    );
    println!("packaged orx bootstrapped orx-host-{sha} over SSH with ORX_HOST_BIN_DIR unset");
}
