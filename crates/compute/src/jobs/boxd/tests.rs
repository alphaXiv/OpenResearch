use super::*;

fn spec(name: &str, script: &str) -> BoxdJobSpec {
    BoxdJobSpec {
        name: name.into(),
        script: script.into(),
        vcpus: Some(1),
        env: HashMap::new(),
        timeout_seconds: 60,
        region: None,
        labels: HashMap::new(),
        source_archive: None,
    }
}

async fn wait(account: &Account, placed: &Placed) -> JobState {
    for _ in 0..200 {
        let state = inspect(account, placed).await.unwrap().unwrap();
        if state.stage != "RUNNING" {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the job did not end");
}

async fn read_log(account: &Account, placed: &Placed) -> (Vec<u8>, bool) {
    let (mut offset, mut bytes) = (0, Vec::new());
    let mut sink = |chunk: &[u8], _| bytes.extend_from_slice(chunk);
    let whole = stream_logs(
        account,
        placed,
        &mut offset,
        Duration::from_secs(10),
        &mut sink,
    )
    .await
    .unwrap();
    (bytes, whole)
}

#[tokio::test]
#[ignore = "makes a real boxd machine; run with ORX_BOXD_E2E=1 and BOXD_API_KEY"]
async fn live_boxd_run() {
    assert_eq!(std::env::var("ORX_BOXD_E2E").as_deref(), Ok("1"));
    let account = Account::from_env().unwrap();
    let run_id = format!("e2e-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let script = "set -e; head -c 5242880 /dev/urandom > blob; sha256sum blob; nproc; echo done";
    let mut spec = spec(&machine_name(&run_id), script);
    spec.region = configured_region().unwrap().or(Some("nyc".into()));
    spec.labels.insert("or_run".into(), run_id);
    let placed = launch(&account, &spec, &|| false).await.unwrap();
    eprintln!("launched machine {}", placed.vm_id);
    let ended = wait(&account, &placed).await;
    let (log, whole) = read_log(&account, &placed).await;
    let log = String::from_utf8_lossy(&log).into_owned();
    finish(&account, &placed).await.unwrap();
    assert_eq!(
        (ended.stage, ended.exit_code),
        ("COMPLETED", Some(0)),
        "{log}"
    );
    assert!(
        whole && log.contains("blob") && log.ends_with("1\ndone\n"),
        "{log}"
    );
    assert_eq!(inspect(&account, &placed).await.unwrap(), None);
}
