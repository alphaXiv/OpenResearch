use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Json;
use orx_usage::{MachineUsage, Sampler};

use super::{blocking_api, ApiResult};

const CACHE_TTL: Duration = Duration::from_secs(2);

struct Latest {
    sampler: Sampler,
    sample: Option<(Instant, MachineUsage)>,
}

static LATEST: Mutex<Latest> = Mutex::new(Latest {
    sampler: Sampler::new(|program| crate::process::command(program)),
    sample: None,
});

pub(super) async fn get_system_metrics() -> ApiResult {
    blocking_api(|| {
        let mut latest = LATEST.lock().unwrap_or_else(PoisonError::into_inner);
        let usage = match &latest.sample {
            Some((at, usage)) if at.elapsed() < CACHE_TTL => usage.clone(),
            _ => {
                let usage = latest.sampler.sample();
                latest.sample = Some((Instant::now(), usage.clone()));
                usage
            }
        };
        Ok(Json(serde_json::json!(usage)))
    })
    .await
}
