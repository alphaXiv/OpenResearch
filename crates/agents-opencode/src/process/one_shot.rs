use std::time::Duration;

use serde_json::{json, Value};

use super::runtime::{prepare_database, resolve_binary, start_server, ResolvedBinary};
use super::server::verify_generation_models;
use agents_contract::{OneShot, OneShotReply};
use agents_shared::native_store::NativeStore;
use system::error::{anyhow, Result};

pub(crate) async fn one_shot(request: OneShot<'_>) -> Result<OneShotReply> {
    let _in_use = super::runtime::IN_USE.read().await;
    let model = selected_generation_model(request.model)?.to_owned();
    let binary = resolve_binary().await?;
    let message = format!("{}\n\n{}", request.system, request.prompt);
    let text = generate(binary, Some(model.clone()), message, request.timeout).await?;
    if text.trim().is_empty() {
        return Err(anyhow!("{model} answered with no text"));
    }
    Ok(OneShotReply { text, usage: None })
}

fn selected_generation_model(model: Option<&str>) -> Result<&str> {
    model
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| anyhow!("Select an OpenCode model before generating text."))
}

async fn generate(
    binary: ResolvedBinary,
    model: Option<String>,
    prompt: String,
    timeout: Duration,
) -> Result<String> {
    let model = selected_generation_model(model.as_deref())?.to_owned();
    let (provider, id) = model
        .split_once('/')
        .filter(|(provider, id)| !provider.trim().is_empty() && !id.trim().is_empty())
        .ok_or_else(|| anyhow!("OpenCode V2 needs a model in provider/model form."))?;
    let provider = provider.to_owned();
    let id = id.to_owned();
    async move {
        let db = super::home::prepare_opencode(NativeStore::Isolated)?;
        let lease = prepare_database(&binary, &db).await?;
        let mut cmd = system::process::tokio_command(&binary.path);
        crate::process::native::local_models::prepare_generation_env(&mut cmd, Some(&model))?;
        cmd.env("OPENCODE_DB", lease.path())
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1")
            .current_dir(std::env::temp_dir());
        let (mut child, endpoint) = start_server(&binary, cmd).await?;
        if let Err(error) = verify_generation_models(&endpoint, &model).await {
            let _ = child.kill().await;
            return Err(error);
        }
        let result = generate_via_temp_session(
            &endpoint.client,
            &endpoint.base_url,
            &provider,
            &id,
            &prompt,
            timeout,
        )
        .await;
        let _ = child.kill().await;
        result
    }
    .await
}

async fn generate_via_temp_session(
    client: &reqwest::Client,
    base_url: &str,
    provider: &str,
    id: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let create_body = json!({"model":{"providerID":provider,"id":id}});
    let session_id = tokio::time::timeout_at(deadline, async {
        let mut cold = 0;
        let response = loop {
            let response = client
                .post(format!("{base_url}/api/session"))
                .json(&create_body)
                .send()
                .await?;
            let status = response.status();
            if status.is_success() {
                break response;
            }
            let body = response.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::NOT_FOUND
                && body.contains("ModelNotFoundError")
                && cold < 5
            {
                cold += 1;
                tokio::time::sleep(system::clock::paced(Duration::from_millis(500))).await;
                continue;
            }
            return Err(anyhow!("{status}: {}", agents_shared::one_line(&body, 300)));
        };
        let response: Value = response.json().await?;
        response
            .pointer("/data/id")
            .and_then(Value::as_str)
            .filter(|session_id| !session_id.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("OpenCode did not return a session id"))
    })
    .await
    .map_err(|_| anyhow!("timed out after {}s", timeout.as_secs()))
    .and_then(|result| result)?;

    let generate_body = json!({"prompt": prompt});
    let result = tokio::time::timeout_at(deadline, async {
        let response = client
            .post(format!("{base_url}/api/session/{session_id}/generate"))
            .json(&generate_body)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("{status}: {}", agents_shared::one_line(&body, 300)));
        }
        let response: Value = response.json().await?;
        response
            .pointer("/data/text")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("returned no reply"))
    })
    .await
    .map_err(|_| anyhow!("timed out after {}s", timeout.as_secs()))
    .and_then(|result| result);

    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        client
            .delete(format!("{base_url}/api/session/{session_id}"))
            .send(),
    )
    .await;

    result
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    async fn spawn_mock_server(
        fail_generate: bool,
    ) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0_u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default().to_owned();
                seen_task.lock().unwrap().push(first_line.clone());

                let (status, body) = if first_line.starts_with("POST /api/session ") {
                    ("200 OK", r#"{"data":{"id":"sess-123"}}"#)
                } else if first_line.starts_with("POST /api/session/sess-123/generate ") {
                    if fail_generate {
                        ("500 Internal Server Error", r#"{"error":"boom"}"#)
                    } else {
                        ("200 OK", r#"{"data":{"text":"NEMOTRON_OK"}}"#)
                    }
                } else if first_line.starts_with("DELETE /api/session/sess-123 ") {
                    ("200 OK", r#"{"ok":true}"#)
                } else {
                    ("404 Not Found", r#"{"error":"unexpected"}"#)
                };

                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{addr}"), seen, handle)
    }

    #[tokio::test]
    async fn generate_uses_temp_session_and_deletes_it() {
        let (base_url, seen, handle) = spawn_mock_server(false).await;
        let client = system::net::loopback_client().build().unwrap();
        let text = generate_via_temp_session(
            &client,
            &base_url,
            "opencode",
            "nemotron-3.5-lightning-free",
            "Reply with NEMOTRON_OK",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(text, "NEMOTRON_OK");

        let requests = seen.lock().unwrap().clone();
        assert_eq!(
            requests,
            vec![
                "POST /api/session HTTP/1.1",
                "POST /api/session/sess-123/generate HTTP/1.1",
                "DELETE /api/session/sess-123 HTTP/1.1",
            ]
        );
        handle.abort();
    }

    #[tokio::test]
    async fn generate_deletes_temp_session_on_error() {
        let (base_url, seen, handle) = spawn_mock_server(true).await;
        let client = system::net::loopback_client().build().unwrap();
        let err = generate_via_temp_session(
            &client,
            &base_url,
            "opencode",
            "nemotron-3.5-lightning-free",
            "Reply with NEMOTRON_OK",
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("500"));

        let requests = seen.lock().unwrap().clone();
        assert_eq!(
            requests,
            vec![
                "POST /api/session HTTP/1.1",
                "POST /api/session/sess-123/generate HTTP/1.1",
                "DELETE /api/session/sess-123 HTTP/1.1",
            ]
        );
        handle.abort();
    }
}
