use std::collections::HashMap;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::browser::open_browser;
use account::credentials::{default_api_url, load_credentials, Credentials};
use system::error::{anyhow, Result};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub async fn run(args: crate::LoginArgs) -> Result<()> {
    let device = args.device || system::shell_env::detect_ssh_session().is_some();
    let command = if args.alphaxiv {
        "orx login --alphaxiv"
    } else {
        "orx login"
    };
    let show = |prompt: Prompt| match prompt {
        Prompt::Browser(url) => {
            println!("Opening your browser to sign in with alphaXiv\u{2026}");
            println!("If it doesn't open, visit:\n  {url}\n");
            println!("Signing in from another device? Run `{command} --device`.\n");
        }
        Prompt::Device { url, code } => {
            println!("To sign in with alphaXiv, open this link on any device and approve the code {code}:");
            println!("  {url}\n");
        }
    };

    if args.alphaxiv {
        connect_alphaxiv(device, show).await?;
        println!("\u{2713} alphaXiv connected.");
        return Ok(());
    }
    let api_url = args.api_url.unwrap_or_else(default_api_url);
    sign_in(api_url, None, device, show).await?;
    println!("\u{2713} Logged in. Credentials saved.");
    if args.non_interactive {
        return Ok(());
    }

    crate::commands::install_skills::offer_install_after_login().await;

    Ok(())
}

pub enum Prompt<'a> {
    Browser(&'a str),
    Device { url: &'a str, code: &'a str },
}

pub async fn connect_alphaxiv(device: bool, show: impl FnOnce(Prompt)) -> Result<Credentials> {
    let creds = load_credentials()
        .await?
        .ok_or_else(|| anyhow!("Not logged in. Run `orx login` first."))?;
    sign_in(creds.api_url, Some(creds.token), device, show).await
}

async fn sign_in(
    api_url: String,
    linking: Option<String>,
    device: bool,
    show: impl FnOnce(Prompt),
) -> Result<Credentials> {
    if device {
        let authorization = account::alphaxiv::DeviceAuthorization::start().await?;
        show(Prompt::Device {
            url: &authorization.url,
            code: &authorization.code,
        });
        let (tokens, id_token) = authorization.redeem().await?;
        return keep(tokens, id_token, api_url, linking).await;
    }

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let authorization = account::alphaxiv::Authorization::new(listener.local_addr()?.port())?;
    show(Prompt::Browser(&authorization.url));
    open_browser(&authorization.url, None);
    tokio::time::timeout(
        LOGIN_TIMEOUT,
        complete(&listener, &authorization, api_url, linking),
    )
    .await
    .map_err(|_| anyhow!("Sign-in timed out after 15 minutes."))?
}

async fn keep(
    tokens: account::alphaxiv::Tokens,
    id_token: String,
    api_url: String,
    linking: Option<String>,
) -> Result<Credentials> {
    let kept: Result<Credentials> = async {
        match linking {
            Some(token) => {
                let creds = Credentials { api_url, token };
                account::openresearch::OpenResearch::new(&creds)
                    .link_alphaxiv(&id_token)
                    .await?;
                account::alphaxiv::store(&tokens, None).await?;
                Ok(creds)
            }
            None => {
                let token =
                    account::openresearch::alphaxiv_desktop_token(&api_url, &id_token).await?;
                let creds = Credentials { api_url, token };
                account::alphaxiv::store(&tokens, Some(&creds)).await?;
                Ok(creds)
            }
        }
    }
    .await;
    if kept.is_err() {
        account::alphaxiv::revoke(&tokens).await;
    } else if is_team_email(&id_token) {
        if let Err(error) = account::telemetry::set_persisted_disabled(crate::OWNERS, true) {
            eprintln!("Could not turn off usage analytics for this alphaXiv account: {error}");
        }
    }
    kept
}

fn is_team_email(id_token: &str) -> bool {
    account::alphaxiv::jwt_claim(id_token, "email")
        .is_some_and(|email| email.trim().to_ascii_lowercase().ends_with("@alphaxiv.org"))
}

async fn complete(
    listener: &TcpListener,
    authorization: &account::alphaxiv::Authorization,
    api_url: String,
    linking: Option<String>,
) -> Result<Credentials> {
    let (mut browser, code) = accept_callback(listener, &authorization.state).await?;
    let finished = async {
        let (tokens, id_token) = authorization.redeem(&code).await?;
        keep(tokens, id_token, api_url, linking).await
    }
    .await;

    let _ = match &finished {
        Ok(_) => {
            let alpha_url = account::credentials::alphaxiv_web_url()
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;");
            let page = format!(
                r#"<!doctype html>
<meta charset="utf-8">
<title>OpenResearch</title>
<body style="font-family:system-ui;display:grid;place-items:center;height:100vh;margin:0">
<div style="text-align:center">
<h1>You're signed in</h1>
<p>You can close this tab.</p>
<p><a href="openresearch://">Open OpenResearch</a></p>
<p><a rel="noreferrer" href="{alpha_url}">Open alphaXiv</a></p>
</div></body>"#
            );
            write_response(&mut browser, "200 OK", "text/html", &page).await
        }
        Err(error) => {
            let page = format!("Sign-in didn't finish: {error}\nYou can close this tab.");
            write_response(&mut browser, "400 Bad Request", "text/plain", &page).await
        }
    };
    finished
}

async fn accept_callback(listener: &TcpListener, state: &str) -> Result<(TcpStream, String)> {
    loop {
        let (stream, _) = listener.accept().await?;
        if let Some(result) = handle_connection(stream, state).await {
            return result;
        }
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    state: &str,
) -> Option<Result<(TcpStream, String)>> {
    let request_line = match read_request_line(&mut stream).await {
        Ok(line) => line,
        Err(_) => return None,
    };

    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };

    if path != "/callback" {
        let _ = write_response(&mut stream, "404 Not Found", "text/plain", "").await;
        return None;
    }

    let mut params: HashMap<String, String> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| {
            let decoded = urlencoding::decode(value)
                .map(std::borrow::Cow::into_owned)
                .unwrap_or_else(|_| value.to_string());
            (key.to_string(), decoded)
        })
        .collect();

    let state_matches = params.get("state").map(String::as_str) == Some(state);
    if let (true, Some(error)) = (state_matches, params.get("error")) {
        let _ = write_response(
            &mut stream,
            "400 Bad Request",
            "text/plain",
            "Sign-in didn't finish. You can close this tab.",
        )
        .await;
        return Some(Err(anyhow!("Sign-in didn't finish ({error}).")));
    }
    match params.remove("code").filter(|code| !code.is_empty()) {
        Some(code) if state_matches => Some(Ok((stream, code))),
        _ => {
            let _ = write_response(
                &mut stream,
                "400 Bad Request",
                "text/plain",
                "Invalid login response.",
            )
            .await;
            Some(Err(anyhow!(
                "Login failed: invalid or mismatched response from the server."
            )))
        }
    }
}

/// Reads the request head through its blank line and returns the request line.
/// Windows resets a socket closed with unread bytes, so the browser would show
/// an error instead of the page.
async fn read_request_line(stream: &mut TcpStream) -> Result<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && !head.ends_with(b"\n\n") && head.len() <= 16384 {
        if stream.read(&mut byte).await? == 0 {
            break;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    Ok(head.lines().next().unwrap_or_default().to_owned())
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}",
        len = body.len(),
    );
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}
