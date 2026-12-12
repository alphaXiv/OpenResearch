/// For servers on this machine. reqwest proxies 127.0.0.1 through `HTTP(S)_PROXY` too (OR-352).
#[allow(clippy::disallowed_methods)]
pub fn loopback_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .tls_built_in_root_certs(false)
}

#[allow(clippy::disallowed_methods)]
pub fn remote_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
}

pub async fn mcp_reply(
    response: reqwest::Response,
    message: &serde_json::Value,
    service: &str,
) -> crate::error::Result<serde_json::Value> {
    use crate::error::anyhow;
    use futures::TryStreamExt;
    use serde_json::Value;
    use tokio::io::{AsyncBufReadExt, BufReader};

    if !response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"))
    {
        return Ok(response.json().await?);
    }
    let stream = response.bytes_stream().map_err(std::io::Error::other);
    let mut lines = BufReader::new(tokio_util::io::StreamReader::new(stream)).lines();
    let mut data = String::new();
    while let Some(line) = lines.next_line().await? {
        if line.is_empty() {
            if !data.is_empty() {
                let reply: Value = serde_json::from_str(&data)?;
                if reply.get("id") == message.get("id") {
                    return Ok(reply);
                }
                data.clear();
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            data.push('\n');
        }
    }
    Err(anyhow!("{service} closed the stream before replying."))
}
