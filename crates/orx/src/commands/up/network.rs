use std::net::IpAddr;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use axum::http::Method;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::{command, ApiError};
use system::error::anyhow;

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct PublicNetwork {
    ip: IpAddr,
    is_datacenter: Option<bool>,
}

#[derive(Deserialize)]
struct Lookup {
    success: bool,
    ip: IpAddr,
    is_hosting: Option<bool>,
}

pub(super) struct GetPublicNetwork;

impl command::Command for GetPublicNetwork {
    const NAME: &'static str = "settings.network";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/network";
    type Path = ();
    type Input = ();
    type Output = PublicNetwork;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<PublicNetwork, ApiError> {
        static CACHE: LazyLock<Mutex<Option<(Instant, PublicNetwork)>>> =
            LazyLock::new(|| Mutex::new(None));
        let mut cache = CACHE.lock().await;
        if let Some((at, network)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(300) {
                return Ok(network.clone());
            }
        }

        let lookup = system::net::remote_client()
            .timeout(Duration::from_secs(5))
            .user_agent(concat!("OpenResearch/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| ApiError::from(anyhow!(error)))?
            .get("https://ipaddress.to/api/lookup/my")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| ApiError::from(anyhow!(error)))?
            .json::<Lookup>()
            .await
            .map_err(|error| ApiError::from(anyhow!(error)))?;
        if !lookup.success {
            return Err(ApiError::from(anyhow!(
                "Could not check this machine's public IP address"
            )));
        }
        let network = PublicNetwork {
            ip: lookup.ip,
            is_datacenter: lookup.is_hosting,
        };
        *cache = Some((Instant::now(), network.clone()));
        Ok(network)
    }
}
