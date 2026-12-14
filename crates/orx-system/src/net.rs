pub const UA: &str = concat!("orx/", env!("CARGO_PKG_VERSION"));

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

pub fn free_port() -> anyhow::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| anyhow::anyhow!("Could not pick a free port: {e}"))?;
    Ok(listener.local_addr()?.port())
}

pub fn is_loopback_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}
