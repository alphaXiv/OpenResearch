use std::time::Duration;

use system::error::{anyhow, Result};

use agents_contract::OneShot;

pub async fn generate_name(
    agent: &dyn agents_contract::Driver,
    prompt: &str,
    model: Option<&str>,
    profile: Option<&str>,
) -> Option<String> {
    let model = if agent.spec().caps.requires_model {
        Some(model.filter(|model| !model.trim().is_empty())?)
    } else {
        None
    };
    let request = OneShot {
        profile,
        model,
        ..agents_shared::title::title_request(prompt)
    };
    let raw = one_shot(agent, request).await.ok()?;
    agents_shared::title::sanitize_title(&raw)
}

pub async fn one_shot(agent: &dyn agents_contract::Driver, request: OneShot<'_>) -> Result<String> {
    ONE_SHOTS
        .run(&agent.spec().name, async {
            Ok(agent.one_shot(request, true).await?.text)
        })
        .await
}

pub static ONE_SHOTS: std::sync::LazyLock<OneShots> = std::sync::LazyLock::new(OneShots::new);

pub struct OneShots {
    running: tokio::sync::watch::Sender<usize>,
    ended: tokio::sync::watch::Sender<bool>,
}

impl OneShots {
    const GRACE: Duration = Duration::from_secs(5);

    fn new() -> Self {
        Self {
            running: tokio::sync::watch::Sender::new(0),
            ended: tokio::sync::watch::Sender::new(false),
        }
    }

    async fn run(
        &self,
        agent: &str,
        answer: impl std::future::Future<Output = Result<String>>,
    ) -> Result<String> {
        struct Running<'a>(&'a tokio::sync::watch::Sender<usize>);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.send_modify(|running| *running -= 1);
            }
        }

        let mut ended = self.ended.subscribe();
        self.running.send_modify(|running| *running += 1);
        let _running = Running(&self.running);
        tokio::select! {
            answer = answer => answer,
            _ = ended.wait_for(|ended| *ended) => {
                Err(anyhow!("OpenResearch restarted before {agent} answered"))
            }
        }
    }

    pub async fn finish(&self) {
        let mut running = self.running.subscribe();
        let _ = tokio::time::timeout(Self::GRACE, running.wait_for(|running| *running == 0)).await;
        self.ended.send_replace(true);
        agents_acp::stop_one_shots().await;
    }
}
