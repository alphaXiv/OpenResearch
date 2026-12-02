use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orx_host_proto::{LogTarget, Request, Response};

use super::ssh::Ssh;
use crate::engine::*;
use crate::error::{anyhow, Result};
use crate::jobs::{ssh, BackendDescriptor};
use crate::store::StoredRun;

pub type TransportFactory =
    Arc<dyn Fn(&ssh::SshTarget) -> Result<Arc<LegacyTransport>> + Send + Sync>;

pub struct LegacyTransport {
    pub ssh: Arc<Ssh>,
    pub log_dir: PathBuf,
}

impl std::fmt::Debug for LegacyTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LegacyTransport")
            .field("host", &self.ssh.host)
            .finish_non_exhaustive()
    }
}

impl LegacyTransport {
    pub fn new(ssh: Arc<Ssh>, log_dir: PathBuf) -> Self {
        Self { ssh, log_dir }
    }

    pub async fn execute(&self, command: &str, stdin: &[u8]) -> Result<String> {
        match self
            .ssh
            .request(Request::Exec {
                command: command.into(),
                stdin: stdin.into(),
                timeout_ms: 120_000,
            })
            .await?
        {
            Response::Exec { result }
                if result.code == Some(0) && !result.timed_out && !result.stdout_truncated =>
            {
                Ok(String::from_utf8(result.stdout)?)
            }
            Response::Exec { result } => Err(anyhow!(
                "Legacy command failed: {}",
                String::from_utf8_lossy(&result.stderr)
            )),
            _ => Err(anyhow!("Unexpected Exec response")),
        }
    }
}

fn descriptor(handle: &Handle) -> Result<&BackendDescriptor> {
    match handle {
        Handle::OpenResearch { descriptor } | Handle::Legacy { descriptor }
            if descriptor.kind == "openresearch_job" =>
        {
            Ok(descriptor)
        }
        _ => Err(anyhow!("Not an OpenResearch run")),
    }
}

/// The box as OpenResearch reports it; `None` once it is deleted.
async fn lookup(descriptor: &BackendDescriptor) -> Result<Option<crate::client::Sandbox>> {
    let (org, id) = descriptor.openresearch_ref()?;
    let creds = crate::config::load_credentials()
        .await?
        .ok_or_else(|| anyhow!("Missing OpenResearch credentials"))?;
    let lookup = async {
        match crate::client::get_sandbox(&creds, id).await {
            Ok(envelope) => Ok(Some(envelope.sandbox)),
            Err(error) if crate::jobs::openresearch::is_not_found_error(&error.to_string()) => {
                crate::jobs::openresearch::confirm_gone(&creds, org, id)
                    .await
                    .map(|()| None)
            }
            Err(error) => Err(error),
        }
    };
    tokio::time::timeout(Duration::from_secs(15), lookup)
        .await
        .map_err(|_| anyhow!("OpenResearch did not answer about box {id} within 15 s"))?
}

/// The box's hourly price, as OpenResearch quoted it.
fn box_quote(sandbox: &crate::client::Sandbox) -> Result<Quote> {
    let dollars = sandbox
        .price_per_hour
        .filter(|price| price.is_finite() && *price >= 0.0)
        .ok_or_else(|| anyhow!("OpenResearch gave box {} no hourly price", sandbox.id))?;
    Ok(Quote {
        amount_micros: (dollars * 1e6).round() as u64,
        per: crate::store::Per::Hour,
        currency: "USD".into(),
        source: "openresearch.sh".into(),
        quoted_at: crate::store::now_ms(),
    })
}

async fn rental_deleted(descriptor: &BackendDescriptor) -> bool {
    matches!(lookup(descriptor).await, Ok(None))
}

/// What OpenResearch says went wrong with a box that is `failed`, `offline` or `dead`.
fn box_failure(sandbox: &crate::client::Sandbox) -> Option<String> {
    match sandbox.status.as_str() {
        "failed" => Some(format!(
            "{}: {}",
            sandbox.failure_code.as_deref().unwrap_or("provider_error"),
            sandbox
                .failure_message
                .as_deref()
                .unwrap_or("The provider could not provision this box.")
        )),
        "offline" | "dead" => Some(format!(
            "box {} went {}{}",
            sandbox.id,
            sandbox.status,
            sandbox
                .provision_warnings
                .as_deref()
                .map(|warnings| format!(": {warnings}"))
                .unwrap_or_default()
        )),
        _ => None,
    }
}

/// The rental is gone: what the laptop kept is the whole log. Partial ranges become kept files
/// and the last range ends the log.
fn kept_page(
    directory: &Path,
    run: &str,
    range: ByteRange,
    expected: Option<&FileIdent>,
) -> Result<LogPage> {
    let data_dir = directory
        .parent()
        .ok_or_else(|| anyhow!("Missing log parent"))?;
    let mut kept = crate::commands::up::api_v2::kept_log(data_dir, run)?;
    for range in &mut kept {
        let Some(name) = range.file.to_str().and_then(|f| f.strip_suffix(".part")) else {
            continue;
        };
        let whole = PathBuf::from(name);
        let file = std::fs::OpenOptions::new().write(true).open(&range.file)?;
        file.set_len(range.len)?;
        file.sync_all()?;
        std::fs::rename(&range.file, &whole)?;
        std::fs::remove_file(format!("{name}.part.json"))?;
        range.file = whole;
    }
    if kept.is_empty() {
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!("{run}.log"));
        crate::local::git::atomic_write_with_mode(&path, &[], Some(0o600))?;
        kept.push(crate::commands::up::api_v2::KeptRange {
            offset: 0,
            len: 0,
            file: path,
            ident: FileIdent { dev: 0, ino: 0 },
            eof: true,
        });
    }
    let last = kept.last_mut().unwrap();
    last.eof = true;
    let len = last.offset + last.len;
    let ident = last.ident.clone();
    crate::commands::up::api_v2::keep_ranges(data_dir, run, kept)?;
    let kept = crate::commands::up::api_v2::kept_ranges(data_dir, run)?;
    if range.start > len {
        return Ok(LogPage::Reset {
            info: Some(orx_host_proto::LogInfo { ident, len }),
        });
    }
    match crate::commands::up::api_v2::kept_page(&kept, &range, expected)? {
        Some(page) => Ok(page),
        None => Err(anyhow!("Page not on this computer")),
    }
}

pub struct OpenResearch {
    engine: Arc<Engine>,
    transport: TransportFactory,
    bootstrap: tokio::sync::Mutex<Option<crate::jobs::rental::Heartbeat>>,
}

/// The lease reserves the wait `orx-host`'s `COLLECTION_GRACE` gives the laptop after the payload.
const COLLECTION_GRACE: Duration = Duration::from_secs(15 * 60);
const MAX_ACTIVE_SECONDS: u64 = 7 * 24 * 3600;

const REJECTED_KEY_GRACE_MS: i64 = 15 * 60 * 1000;

enum Refusal {
    /// The engine launches only over a live connection, so a run that never reached its box
    /// never started.
    Unreached,
    /// A box reachable during this run has rejected its key for the grace period.
    Expired,
}

fn refusal(
    run: &StoredRun,
    contact: &crate::store::Contact,
    host: &crate::engine::transport::HostState,
    now: i64,
) -> Option<Refusal> {
    let crate::store::Contact::NeedsAuth { since, .. } = contact else {
        return None;
    };
    if host.status != crate::engine::transport::Status::NeedsAuth
        || !host
            .cause
            .as_deref()
            .is_some_and(crate::engine::transport::key_refused)
    {
        return None;
    }
    if unreached(run, host) {
        return Some(Refusal::Unreached);
    }
    let reachable = host
        .last_live_ms
        .is_some_and(|live| live >= run.created_at && live <= host.since_ms);
    (reachable && now.saturating_sub(host.since_ms.max(*since)) >= REJECTED_KEY_GRACE_MS)
        .then_some(Refusal::Expired)
}

/// An engine launch whose box was never live during the run, so its payload never started.
fn unreached(run: &StoredRun, host: &crate::engine::transport::HostState) -> bool {
    matches!(handle_of(run), Some(Handle::OpenResearch { .. }))
        && host.last_live_ms.is_none_or(|live| live < run.created_at)
}

impl OpenResearch {
    pub fn new(engine: Arc<Engine>, transport: TransportFactory) -> Self {
        Self {
            engine,
            transport,
            bootstrap: tokio::sync::Mutex::new(None),
        }
    }

    async fn release(&self, descriptor: &BackendDescriptor) -> Result<()> {
        if let Some(rental) = &descriptor.rental_lease {
            match rental.operation("release").await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if rental_deleted(descriptor).await {
                        return Ok(());
                    }
                    return Err(error);
                }
            }
        }
        let creds = crate::config::load_credentials()
            .await?
            .ok_or_else(|| anyhow!("Missing OpenResearch credentials"))?;
        let (org, id) = descriptor.openresearch_ref()?;
        crate::jobs::openresearch::teardown(&creds, org, id).await
    }

    async fn inspect(
        &self,
        watched: &WatchedRun,
        budget: Duration,
    ) -> Result<Vec<(String, Observation)>> {
        let (mut stored, state) = self.engine.load(&watched.id)?;
        if state.cancel_accepted_at.is_some() || phase_of(&stored)?.is_terminal() {
            return Ok(Vec::new());
        }
        let mut descriptor =
            descriptor(&handle_of(&stored).ok_or_else(|| anyhow!("Missing box handle"))?)?.clone();
        if self
            .end_rejected_key(&stored, &state.contact, &descriptor)
            .await?
        {
            return Ok(Vec::new());
        }
        let Some(_gate) = self.engine.try_gate(&watched.id) else {
            return Ok(Vec::new());
        };
        let age = Duration::from_millis(
            self.engine
                .clock
                .wall_ms()
                .saturating_sub(stored.created_at)
                .max(0)
                .unsigned_abs(),
        );
        {
            let remaining = crate::engine::runtime::PREPARATION_BUDGET.saturating_sub(age);
            let mut bootstrap = self.bootstrap.lock().await;
            if matches!(watched.handle, Handle::OpenResearch { .. })
                && state.started_at.is_none()
                && state.contact == crate::store::Contact::Live
                && !remaining.is_zero()
            {
                if bootstrap.is_none() {
                    *bootstrap = descriptor
                        .rental_lease
                        .as_ref()
                        .map(|rental| rental.heartbeat().bounded(remaining));
                }
            } else {
                bootstrap.take();
            }
        }
        if matches!(watched.handle, Handle::OpenResearch { .. })
            && descriptor.rental_lease.is_none()
        {
            self.release(&descriptor).await?;
            return Ok(vec![(
                watched.id.clone(),
                Observation::Failed {
                    started_at: None,
                    finished_at: None,
                    reason: "OpenResearch returned no supported rental lease; the box was deleted"
                        .into(),
                },
            )]);
        }
        if descriptor.openresearch_ssh_target().is_none() {
            let id = descriptor.openresearch_ref()?.1.to_owned();
            let failed = |reason: String| {
                Ok(vec![(
                    watched.id.clone(),
                    Observation::Failed {
                        started_at: None,
                        finished_at: None,
                        reason: format!("Provisioning failed: {reason}"),
                    },
                )])
            };
            let Some(sandbox) = lookup(&descriptor).await? else {
                return failed(format!(
                    "box {id} was deleted before it came online, and OpenResearch kept no reason."
                ));
            };
            if let Some(failure) = box_failure(&sandbox) {
                return failed(failure);
            }
            if sandbox.status != "online"
                || sandbox.ssh_hostname.is_none()
                || sandbox.ssh_port.is_none()
                || sandbox.ssh_username.is_none()
            {
                // Ends on release proof; a timer alone never makes a run terminal.
                if age >= crate::engine::runtime::PREPARATION_BUDGET {
                    self.release(&descriptor).await?;
                    return failed(format!(
                        "box {id} was still {} after {} minutes, so orx released it.",
                        sandbox.status,
                        crate::engine::runtime::PREPARATION_BUDGET.as_secs() / 60
                    ));
                }
                return Ok(vec![(
                    watched.id.clone(),
                    Observation::Queued {
                        detail: Some("Provisioning box".into()),
                    },
                )]);
            }
            descriptor.ssh_host = sandbox.ssh_hostname;
            descriptor.ssh_port = sandbox.ssh_port;
            descriptor.ssh_user = sandbox.ssh_username;
            let handle = if matches!(watched.handle, Handle::OpenResearch { .. }) {
                Handle::OpenResearch {
                    descriptor: Box::new(descriptor.clone()),
                }
            } else {
                Handle::Legacy {
                    descriptor: Box::new(descriptor.clone()),
                }
            };
            let metadata = BackendDescriptor::parse(&stored.backend_json)?;
            stored.backend_json = handle::backend_json(&stored.id, Some(&handle), &metadata)?;
            self.engine
                .store()
                .set_backend_json(&stored.id, &stored.backend_json)?;
        }
        let target = descriptor.openresearch_ssh_target().unwrap();
        let transport = (self.transport)(&target)?;
        if matches!(watched.handle, Handle::Legacy { .. }) {
            let directory = format!("~/{}", crate::jobs::openresearch::run_dir(&watched.id));
            return match transport
                .ssh
                .request(Request::InspectLegacy { dir: directory })
                .await?
            {
                Response::InspectLegacy { inspection } => {
                    let observation = if let Some(code) = inspection.exit_code {
                        Observation::Exited {
                            started_at: None,
                            finished_at: None,
                            code: Some(code),
                            signal: None,
                        }
                    } else if inspection.alive {
                        Observation::Running { started_at: None }
                    } else if inspection.pid.is_some() || inspection.receipt_unreadable {
                        Observation::Unreconciled {
                            detail: "Legacy process gone without a receipt".into(),
                        }
                    } else {
                        // Adoption means the 0.2 supervisor that would start the payload is gone.
                        Observation::Unreconciled {
                            detail: format!(
                                "orx 0.2 stopped before starting this run on its box. Run `orx exp abandon {}` to release the box.",
                                watched.id
                            ),
                        }
                    };
                    Ok(vec![(watched.id.clone(), observation)])
                }
                _ => Err(anyhow!("Unexpected legacy inspection")),
            };
        }
        let _follow = transport.ssh.follow_logs(&watched.id);
        let mut summary = transport
            .ssh
            .changes(
                std::slice::from_ref(&watched.id),
                budget.min(Duration::from_secs(1)),
            )
            .await?
            .pop()
            .ok_or_else(|| anyhow!("Missing box summary"))?
            .1;
        if matches!(
            summary.state,
            orx_host_proto::RunState::Missing | orx_host_proto::RunState::Staging
        ) {
            let (current, current_state) = self.engine.load(&watched.id)?;
            if current_state.cancel_accepted_at.is_some() || phase_of(&current)?.is_terminal() {
                return Ok(Vec::new());
            }
            let mut intent = RunIntent::new(stored, &state)?;
            intent.launch.target = Some(transport.ssh.host.clone());
            let command = crate::compute::staged_script(&intent.run.command);
            let script = format!("export PATH=\"$HOME/.local/bin:$HOME/.cargo/bin:$PATH\"; if ! command -v uv >/dev/null 2>&1; then curl --proto '=https' --tlsv1.2 -LsSf https://astral.sh/uv/0.8.22/install.sh | env UV_NO_MODIFY_PATH=1 sh || exit; fi; {command}");
            let script = crate::jobs::openresearch::wrap_with_timeout(
                &script,
                descriptor.timeout_secs.unwrap_or(4 * 3600),
            );
            intent.launch.options = serde_json::json!({ "run_sh": script });
            let payload = transport
                .ssh
                .payload(&intent, &|| {
                    self.engine
                        .load(&watched.id)
                        .map_or(true, |(_, state)| state.cancel_accepted_at.is_some())
                })
                .await
                .map_err(|error| anyhow!("Box staging: {error}"))?;
            let rental = descriptor
                .rental_lease
                .as_ref()
                .ok_or_else(|| anyhow!("Missing rental capability"))?;
            let directory = format!("{}/runs/{}", transport.ssh.root, watched.id);
            let directory = if let Some(relative) = directory.strip_prefix("~/") {
                let home = transport.execute("printf '%s' \"$HOME\"", &[]).await?;
                format!("{}/{relative}", home.trim_end_matches('/'))
            } else {
                directory
            };
            let path = ssh::sh_quote(&directory);
            let setup = format!("umask 077; mkdir -p {path}; cat > {path}/rental.json.tmp && mv {path}/rental.json.tmp {path}/rental.json");
            let config = crate::jobs::rental::RemoteConfig {
                rental: rental.clone(),
                directory,
            };
            transport
                .execute(&setup, &serde_json::to_vec(&config)?)
                .await?;
            if self
                .engine
                .load(&watched.id)?
                .1
                .cancel_accepted_at
                .is_some()
            {
                return Ok(Vec::new());
            }
            summary = match transport.ssh.request(Request::Launch(payload)).await? {
                Response::Launch { summary } => summary,
                _ => return Err(anyhow!("Unexpected box launch reply")),
            };
        }
        if !matches!(
            summary.state,
            orx_host_proto::RunState::Missing
                | orx_host_proto::RunState::Staging
                | orx_host_proto::RunState::Starting { .. }
        ) {
            self.bootstrap.lock().await.take();
        }
        Ok(super::ssh::observations(watched.id.clone(), &summary))
    }

    /// Ends a run whose box keeps refusing its SSH key: at once when the run never reached the
    /// box, else by Cancel after the grace.
    async fn end_rejected_key(
        &self,
        run: &StoredRun,
        contact: &crate::store::Contact,
        descriptor: &BackendDescriptor,
    ) -> Result<bool> {
        let Some(target) = descriptor.openresearch_ssh_target() else {
            return Ok(false);
        };

        let Ok(transport) = (self.transport)(&target) else {
            return Ok(false);
        };
        let host = transport.ssh.conn.state().borrow().clone();
        if refusal(run, contact, &host, self.engine.clock.wall_ms()).is_none() {
            return Ok(false);
        }

        let Some(_gate) = self.engine.try_gate(&run.id) else {
            return Ok(true);
        };
        let sandbox = lookup(descriptor).await?;

        let (current, state) = self.engine.load(&run.id)?;
        let host = transport.ssh.conn.state().borrow().clone();
        if current.cancel_requested
            || state.cancel_accepted_at.is_some()
            || phase_of(&current)?.is_terminal()
        {
            return Ok(true);
        }
        let Some(refusal) = refusal(&current, &state.contact, &host, self.engine.clock.wall_ms())
        else {
            return Ok(true);
        };

        match refusal {
            Refusal::Unreached => {
                if sandbox.is_some() {
                    self.release(descriptor).await?;
                }
                let failure = sandbox.as_ref().and_then(box_failure);
                let reason = self.unreached_reason(descriptor, &host, failure).await?;
                self.engine.observe(
                    &run.id,
                    Observation::Failed {
                        started_at: None,
                        finished_at: None,
                        reason,
                    },
                )?;
            }
            Refusal::Expired if sandbox.is_none() => self.engine.observe(
                &run.id,
                Observation::Gone {
                    reason: crate::plane::LABELS["run_notice_rental_outcome_unavailable"].clone(),
                },
            )?,
            Refusal::Expired => {
                self.engine
                    .cancel(
                        self,
                        &run.id,
                        &crate::plane::LABELS["run_notice_rental_key_cancelled"],
                    )
                    .await?;
            }
        }

        Ok(true)
    }

    /// Why a run that never reached its box ended, with what OpenResearch says went wrong with
    /// the box, if anything.
    async fn unreached_reason(
        &self,
        descriptor: &BackendDescriptor,
        host: &crate::engine::transport::HostState,
        failure: Option<String>,
    ) -> Result<String> {
        let id = descriptor.openresearch_ref()?.1;
        let cause = host
            .cause
            .as_deref()
            .unwrap_or("no connection was attempted");
        let reason = if crate::engine::transport::key_refused(cause) {
            let creds = crate::config::load_credentials()
                .await?
                .ok_or_else(|| anyhow!("Missing OpenResearch credentials"))?;
            crate::local::ssh_identity::explain_refusal(&creds, id).await
        } else {
            format!("Box {id} was released before orx could reach it: {cause}")
        };
        Ok(match failure {
            Some(failure) => format!("{reason} (OpenResearch reports {failure})"),
            None => reason,
        })
    }

    /// Ends a run whose box can't be inspected once OpenResearch has deleted the box or reports
    /// it failed or dead, with why its signals stop there. `None` while the box may still be
    /// alive.
    async fn ended(&self, watched: &WatchedRun) -> Result<Option<(Observation, String)>> {
        let descriptor = descriptor(&watched.handle)?;
        let (run, _) = self.engine.load(&watched.id)?;
        let unreached_host = descriptor
            .openresearch_ssh_target()
            .and_then(|target| (self.transport)(&target).ok())
            .map(|transport| transport.ssh.conn.state().borrow().clone())
            .filter(|host| unreached(&run, host));

        // An offline box may come back, unless nothing was ever launched on it.
        let failure = match lookup(descriptor).await? {
            None => None,
            Some(sandbox)
                if matches!(sandbox.status.as_str(), "failed" | "dead")
                    || (sandbox.status == "offline" && unreached_host.is_some()) =>
            {
                box_failure(&sandbox)
            }
            Some(_) => return Ok(None),
        };
        if failure.is_some() {
            self.release(descriptor).await?;
        }

        let gone = match &failure {
            Some(failure) => format!("OpenResearch reports {failure}"),
            None => "The rental was deleted before final signal collection finished".to_owned(),
        };
        if let Some(host) = unreached_host {
            let reason = self.unreached_reason(descriptor, &host, failure).await?;
            let failed = Observation::Failed {
                started_at: None,
                finished_at: None,
                reason,
            };
            return Ok(Some((failed, gone)));
        }
        let reason = failure.map_or_else(
            || crate::plane::LABELS["run_notice_rental_outcome_unavailable"].clone(),
            |failure| format!("Outcome unavailable: {failure}"),
        );
        Ok(Some((Observation::Gone { reason }, gone)))
    }
}

#[async_trait]
impl Backend for OpenResearch {
    async fn launch(&self, intent: &RunIntent, _fence: &Fence<'_>) -> Result<Handle, LaunchError> {
        let mut descriptor =
            BackendDescriptor::parse(&intent.run.backend_json).map_err(super::api::rejected)?;
        descriptor.kind = "openresearch_job".into();
        let org = intent
            .launch
            .target
            .clone()
            .ok_or_else(|| super::api::rejected("Missing organization"))?;
        let flavor = intent.launch.options["flavor"]
            .as_str()
            .ok_or_else(|| super::api::rejected("Missing flavor"))?;
        let target = crate::jobs::openresearch::parse_flavor(
            flavor,
            intent.launch.options["disk_gb"].as_i64().unwrap_or(100),
            intent.launch.options["provider"]
                .as_str()
                .map(str::to_owned),
        )
        .map_err(super::api::rejected)?;
        let timeout = intent.launch.options["timeout_seconds"]
            .as_u64()
            .unwrap_or(4 * 3600);
        let collection_grace = COLLECTION_GRACE
            .as_secs()
            .min(MAX_ACTIVE_SECONDS.saturating_sub(timeout));
        let creds = crate::config::load_credentials()
            .await
            .map_err(super::api::rejected)?
            .ok_or_else(|| super::api::rejected("Missing OpenResearch credentials"))?;
        let created = crate::client::create_sandbox(
            &creds,
            &crate::client::CreateSandboxBody {
                organization_id: org.clone(),
                target,
                rental_lease: Some(crate::client::CreateRentalLease {
                    version: 1,
                    max_active_seconds: timeout + collection_grace,
                }),
            },
        )
        .await
        .map_err(|error| {
            let refused = error
                .downcast_ref::<crate::client::ApiResponseError>()
                .is_some_and(|response| super::api::refuses(response.0));
            if refused {
                super::api::rejected(crate::local::openresearch::billing_friendly(error))
            } else {
                super::api::interrupted(error)
            }
        })?;
        // A box released before its first observation can no longer be asked its price.
        if let Ok(quote) = box_quote(&created.sandbox) {
            if let Err(error) = self.engine.store().record_run_price(&intent.run.id, &quote) {
                eprintln!(
                    "orx up: run {}: could not record its price: {error:#}",
                    intent.run.id
                );
            }
        }
        descriptor.namespace = Some(org);
        descriptor.job_id = Some(created.sandbox.id.clone());
        descriptor.timeout_secs = Some(timeout);
        let lease = match created.rental_lease.filter(|lease| lease.version == 1) {
            Some(lease) => lease,
            None => match crate::jobs::openresearch::teardown(
                &creds,
                &created.sandbox.organization_id,
                &created.sandbox.id,
            )
            .await
            {
                Ok(()) => {
                    return Err(super::api::rejected(
                        "OpenResearch returned no supported rental lease; the box was deleted",
                    ))
                }
                Err(error) => {
                    eprintln!(
                        "Could not delete box {} after an unsupported rental lease: {error}",
                        created.sandbox.id
                    );
                    return Ok(Handle::OpenResearch {
                        descriptor: Box::new(descriptor),
                    });
                }
            },
        };
        descriptor.rental_lease = Some(crate::jobs::rental::Rental {
            api_url: creds.api_url,
            sandbox_id: created.sandbox.id,
            token: lease.token,
            unknown: Default::default(),
        });
        Ok(Handle::OpenResearch {
            descriptor: Box::new(descriptor),
        })
    }
    async fn recover(&self, _intent: &RunIntent) -> Recovery {
        super::api::unknown("OpenResearch provisioning outcome has no recorded sandbox id")
    }
    async fn quote(&self, run: &WatchedRun, _launch: &LaunchSpec) -> Result<Option<Quote>> {
        let descriptor = descriptor(&run.handle)?;
        let sandbox = lookup(descriptor).await?.ok_or_else(|| {
            anyhow!(
                "OpenResearch no longer has box {}",
                descriptor.job_id.as_deref().unwrap_or_default()
            )
        })?;
        box_quote(&sandbox).map(Some)
    }
    async fn observe(&self, runs: &[WatchedRun], budget: Duration) -> Vec<(String, Observation)> {
        let mut observations = Vec::new();
        for watched in runs {
            if !matches!(self.engine.own(&watched.id), Ok(true)) {
                continue;
            }
            let result = self.inspect(watched, budget).await;
            match result {
                Ok(mut changes) => observations.append(&mut changes),
                Err(error) => {
                    self.bootstrap.lock().await.take();
                    match self.ended(watched).await {
                        Ok(Some((observation, gone))) => {
                            let data = descriptor(&watched.handle)
                                .ok()
                                .and_then(BackendDescriptor::openresearch_ssh_target)
                                .and_then(|target| (self.transport)(&target).ok())
                                .and_then(|t| t.log_dir.parent().map(Path::to_path_buf))
                                .unwrap_or_else(crate::store::data_dir);
                            if let Err(error) = super::signals::host_gone(&data, &watched.id, &gone)
                            {
                                eprintln!("run {} signals: {error}", watched.id);
                            }
                            observations.push((watched.id.clone(), observation));
                            continue;
                        }
                        Ok(None) => {}
                        Err(lookup) => {
                            if let Some(account) =
                                lookup.downcast_ref::<crate::jobs::openresearch::OtherAccount>()
                            {
                                observations.push((
                                    watched.id.clone(),
                                    Observation::NeedsAuth {
                                        cause: account.to_string(),
                                    },
                                ));
                                continue;
                            }
                            eprintln!(
                                "Run {}: could not check its box with OpenResearch: {lookup:#}",
                                watched.id
                            );
                        }
                    }
                    let observation = descriptor(&watched.handle)
                        .ok()
                        .and_then(BackendDescriptor::openresearch_ssh_target)
                        .and_then(|target| (self.transport)(&target).ok())
                        .map_or_else(
                            || Observation::Unreachable {
                                cause: error.to_string(),
                            },
                            |transport| transport.ssh.disconnected(error.to_string()),
                        );
                    observations.push((watched.id.clone(), observation));
                }
            }
        }
        observations
    }
    async fn cancel(&self, run: &WatchedRun) -> CancelOutcome {
        self.bootstrap.lock().await.take();
        let Ok(descriptor) = descriptor(&run.handle) else {
            return CancelOutcome::Pending;
        };
        if let Some(target) = descriptor.openresearch_ssh_target() {
            if let Ok(transport) = (self.transport)(&target) {
                if matches!(run.handle, Handle::OpenResearch { .. }) {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(3),
                        transport.ssh.request(Request::Cancel {
                            run: run.id.clone(),
                        }),
                    )
                    .await;
                }
                let data = transport.log_dir.parent().unwrap();
                let signals = super::signals::collect(
                    data,
                    self,
                    run,
                    false,
                    self.engine.clock.wall_ms(),
                    || self.engine.store().run_patterns(&run.id),
                );
                match tokio::time::timeout(Duration::from_secs(3), signals).await {
                    Ok(Ok(_)) => {}
                    outcome => {
                        let detail = format!(
                            "Signal collection before rental release did not finish: {outcome:?}"
                        );
                        eprintln!("run {}: {detail}", run.id);
                        if let Err(error) = super::signals::delayed(data, &run.id, &detail) {
                            eprintln!("run {} signals: {error}", run.id);
                        }
                    }
                }
                let mut progressed = false;
                let collected = crate::engine::runtime::Runtime::collect_log(
                    transport.log_dir.parent().unwrap(),
                    self,
                    run,
                    &mut progressed,
                );
                let _ = tokio::time::timeout(Duration::from_secs(3), collected).await;
            }
        }
        let released = self.release(descriptor).await;
        match released {
            Ok(()) => CancelOutcome::Verified,
            Err(error) => CancelOutcome::Undelivered {
                detail: error.to_string(),
            },
        }
    }

    async fn finish(&self, run: &WatchedRun) -> Result<()> {
        self.bootstrap.lock().await.take();
        let descriptor = descriptor(&run.handle)?;
        let (_, state) = self.engine.load(&run.id)?;
        if state.cancel_accepted_at.is_some() && state.contact == crate::store::Contact::Live {
            return Ok(());
        }
        let transport = descriptor
            .openresearch_ssh_target()
            .and_then(|target| (self.transport)(&target).ok());
        if let Some(transport) = &transport {
            let directory = match run.handle {
                Handle::OpenResearch { .. } => format!("{}/runs/{}", transport.ssh.root, run.id),
                _ => format!("~/{}", crate::jobs::openresearch::run_dir(&run.id)),
            };
            let command = format!(
                "touch {}/final_collected",
                ssh::shell_path(directory.strip_prefix("~/").unwrap_or(&directory))
            );
            let _ = tokio::time::timeout(Duration::from_secs(3), transport.execute(&command, &[]))
                .await;
        }
        self.release(descriptor).await?;
        if let Some(transport) = transport {
            let data_dir = transport
                .log_dir
                .parent()
                .ok_or_else(|| anyhow!("Missing log parent"))?;
            let mut ranges = crate::commands::up::api_v2::kept_ranges(data_dir, &run.id)?;
            if let Some(last) = ranges.last_mut() {
                last.eof = true;
                crate::commands::up::api_v2::keep_ranges(data_dir, &run.id, ranges)?;
            }
        }
        Ok(())
    }

    async fn configure_signals(
        &self,
        run: &WatchedRun,
        config: &orx_signals::Config,
    ) -> Result<()> {
        if !matches!(run.handle, Handle::OpenResearch { .. }) {
            return Ok(());
        }
        let Some(target) = descriptor(&run.handle)?.openresearch_ssh_target() else {
            return Ok(());
        };
        let transport = (self.transport)(&target)?;
        let native = WatchedRun {
            id: run.id.clone(),
            handle: transport.ssh.handle(),
        };
        transport.ssh.configure_signals(&native, config).await
    }

    async fn signals(
        &self,
        run: &WatchedRun,
        terminal: bool,
        previous: Option<&orx_signals::Snapshot>,
    ) -> Result<Option<(orx_signals::Snapshot, Option<(i64, i64)>)>> {
        if !matches!(run.handle, Handle::OpenResearch { .. }) {
            return Ok(None);
        }
        let descriptor = descriptor(&run.handle)?;
        let Some(target) = descriptor.openresearch_ssh_target() else {
            return Ok(None);
        };
        let (stored, state) = self.engine.load(&run.id)?;
        let released = phase_of(&stored)?.is_terminal()
            && state.cancel_accepted_at.is_some()
            && state.contact == crate::store::Contact::Live;
        if released {
            let gone = "The rental was released before final signal collection finished";
            return Err(super::signals::HostGone(gone.into()).into());
        }
        let transport = (self.transport)(&target)?;
        let native = WatchedRun {
            id: run.id.clone(),
            handle: transport.ssh.handle(),
        };
        match transport.ssh.signals(&native, terminal, previous).await {
            Ok(snapshot) => Ok(snapshot),
            Err(error) => {
                if rental_deleted(descriptor).await {
                    let gone = "The rental was deleted before final signal collection finished";
                    return Err(super::signals::HostGone(gone.into()).into());
                }
                Err(error)
            }
        }
    }

    async fn read_log(
        &self,
        run: &WatchedRun,
        file: LogFile,
        range: ByteRange,
        ident: Option<&FileIdent>,
    ) -> Result<LogPage> {
        let descriptor = descriptor(&run.handle)?;
        let Some(target) = descriptor.openresearch_ssh_target() else {
            return Ok(LogPage::Reset { info: None });
        };
        let transport = (self.transport)(&target)?;
        let (stored, state) = self.engine.load(&run.id)?;
        let released = phase_of(&stored)?.is_terminal()
            && state.cancel_accepted_at.is_some()
            && state.contact == crate::store::Contact::Live;
        let page = if released {
            Err(anyhow!("Rental released"))
        } else if matches!(run.handle, Handle::OpenResearch { .. }) {
            let native = WatchedRun {
                id: run.id.clone(),
                handle: transport.ssh.handle(),
            };
            transport
                .ssh
                .read_log(&native, file, range.clone(), ident)
                .await
        } else {
            match transport
                .ssh
                .request(Request::ReadLog {
                    target: LogTarget::Dir(super::ssh::legacy_dir(
                        &crate::jobs::openresearch::run_dir(&run.id),
                    )),
                    file,
                    range: range.clone(),
                    ident: ident.cloned(),
                    anchor: None,
                })
                .await
            {
                Ok(Response::ReadLog { page }) => Ok(page),
                Ok(_) => Err(anyhow!("Unexpected box log reply")),
                Err(error) => Err(error),
            }
        };
        match page {
            Ok(page) => Ok(page),
            Err(error) => {
                let gone = released || rental_deleted(descriptor).await;
                if !gone {
                    return Err(error);
                }
                if file != LogFile::Log {
                    return Ok(LogPage::Reset { info: None });
                }
                kept_page(&transport.log_dir, &run.id, range, ident)
            }
        }
    }
}
