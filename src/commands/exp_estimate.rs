use std::time::Duration;

use crate::client::SandboxTarget;
use crate::engine::{estimate, monitor, view};
use crate::error::{anyhow, Result};
use crate::local::spend::cost;
use crate::store::{Per, Quote, Store};

pub async fn run(args: crate::ExpRunArgs) -> Result<()> {
    let path = format!("experiments/{}/estimate", urlencoding::encode(&args.exp_id));
    let estimate = crate::plane::local_plane::ApiClient::discover()
        .await?
        .call(
            reqwest::Method::POST,
            &path,
            Some(&serde_json::to_value(&args)?),
        )
        .await?;
    let unreadable = |what: &str| {
        anyhow!(
            "OpenResearch sent an estimate for experiment {} without a readable {what}. Restart OpenResearch, then run `orx exp run {} --estimate` again.",
            args.exp_id,
            args.exp_id
        )
    };
    let command = estimate["command"]
        .as_str()
        .ok_or_else(|| unreadable("command"))?;
    let compute = estimate["compute"]
        .as_str()
        .ok_or_else(|| unreadable("compute"))?;
    let plan: Vec<orx_signals::Stage> =
        serde_json::from_value(estimate["plan"].clone()).map_err(|_| unreadable("stage plan"))?;
    let snapshot: Option<orx_signals::Snapshot> =
        serde_json::from_value(estimate["parent"]["snapshot"].clone())
            .map_err(|_| unreadable("parent timing"))?;
    let quote = match estimate["priceError"].as_str() {
        Some(error) => Err(anyhow!("{error}")),
        None => serde_json::from_value::<Option<Quote>>(estimate["price"].clone())
            .map_err(|_| unreadable("price")),
    };
    println!("Command: {command}");
    let parent = &estimate["parent"];
    if let Some(error) = parent["hardwareError"].as_str() {
        println!(
            "Parent hardware unreadable: could not read how {} launched: {error}",
            parent["runId"].as_str().unwrap_or_default()
        );
    }
    match parent["runId"].as_str() {
        Some(run) => println!(
            "Parent timing: {} — {run}, on {}",
            parent["name"].as_str().unwrap_or_default(),
            parent["ranOn"]
                .as_str()
                .unwrap_or("a backend orx could not read")
        ),
        None => println!("Parent timing: unavailable; record a completed parent run before sizing this experiment."),
    }
    println!("{}", report(&plan, snapshot.as_ref(), compute, &quote));
    Ok(())
}

pub(crate) fn plan(store: &Store, args: &mut crate::ExpRunArgs) -> Result<serde_json::Value> {
    let experiment = crate::local::resolve::resolve_experiment(store, &args.exp_id)?;
    let settings = store.run_monitor_json(&experiment.id)?;
    let plan = view::stored_plan(&experiment.id, settings.as_deref())?;
    let project = store
        .get_local_project(&experiment.project_id)?
        .ok_or_else(|| anyhow!("Project {} not found.", experiment.project_id))?;
    let command = crate::local::experiments::effective_run_command(
        &experiment,
        project.run_command.as_deref(),
    )
    .ok_or_else(|| {
        anyhow!(
            "{}",
            crate::invocation::no_run_command(&experiment.project_id)
        )
    })?;
    if plan.is_empty() {
        return Err(anyhow!("Experiment {} has no stage plan. Set every stage with `orx exp view set {} --config plan.json`, then estimate again.", experiment.id, experiment.id));
    }
    crate::local::apply_compute_default(
        store,
        &experiment.project_id,
        &mut args.backend,
        &mut args.flavor,
    )?;
    let backend = args.backend.get_or_insert_with(|| "local".into()).clone();
    crate::compute::validate_run_args(args)?;
    let mut parent = None;
    if let Some(id) = &experiment.parent_experiment_id {
        let experiment = store
            .get_local_experiment(id)?
            .ok_or_else(|| anyhow!("Parent experiment {id} not found."))?;
        for run in store.list_runs_by_experiment(id)? {
            if run.status != "done" {
                continue;
            }
            let snapshot = monitor::checkpoint(store, &run.id).map_err(|error| {
                anyhow!("Cannot read parent run {}'s stage timings: {error:#}. Inspect it with `orx exp view check {}` before sizing this experiment.", run.id, run.id)
            })?;
            if let Some(snapshot) = snapshot {
                if !snapshot.phases.is_empty() {
                    parent = Some((experiment, run, snapshot));
                    break;
                }
            }
        }
    }
    let parent = match parent {
        Some((experiment, run, snapshot)) => {
            let (launch, hardware_error) = match store.engine_run_state(&run.id) {
                Ok(state) => (state.and_then(|state| state.launch), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            };
            let ran = crate::store::public_backend(&run.backend_json, launch.as_ref())
                .unwrap_or_default();
            let gpu = launch
                .as_ref()
                .and_then(|launch| launch.options["gpu"].as_str());
            let ran_on = ran["kind"].as_str().map(|kind| {
                flags(
                    kind.trim_end_matches("_job"),
                    ran["flavor"].as_str().or(gpu),
                )
            });
            serde_json::json!({
                "name": experiment.display_name(),
                "runId": run.id,
                "ranOn": ran_on,
                "hardwareError": hardware_error,
                "snapshot": snapshot.as_ref(),
            })
        }
        None => serde_json::Value::Null,
    };
    Ok(serde_json::json!({
        "command": command,
        "plan": plan,
        "parent": parent,
        "compute": flags(&backend, args.flavor.as_deref()),
    }))
}

pub(crate) async fn quote(args: &crate::ExpRunArgs) -> serde_json::Value {
    let backend = args.backend.as_deref().unwrap_or("local");
    let limit = crate::config::paced(Duration::from_secs(60));
    match tokio::time::timeout(limit, price(backend, args))
        .await
        .unwrap_or_else(|_| Err(anyhow!("no price within 60 s")))
    {
        Ok(quote) => serde_json::json!({ "price": quote }),
        Err(error) => serde_json::json!({ "priceError": format!("{error:#}") }),
    }
}

fn flags(backend: &str, flavor: Option<&str>) -> String {
    match flavor {
        Some(flavor) => format!("--backend {backend} --flavor {flavor}"),
        None => format!("--backend {backend}"),
    }
}

async fn price(backend: &str, args: &crate::ExpRunArgs) -> Result<Option<Quote>> {
    use crate::jobs::{huggingface as hf, modal, openresearch};

    let flavor = || {
        args.flavor
            .as_deref()
            .ok_or_else(|| anyhow!("pass the --flavor the run will use"))
    };
    let quote = match backend {
        "hf" => hf::hardware_price(&hf::endpoint(), flavor()?).await?,
        "modal" => modal::hourly_price(&modal::resolve_flavor(flavor()?)).await?,
        "openresearch" => {
            let creds = crate::config::load_credentials()
                .await?
                .ok_or_else(|| anyhow!("OpenResearch requires `orx login`."))?;
            let target = openresearch::parse_flavor(
                flavor()?,
                args.disk.unwrap_or(100),
                args.provider.clone(),
            )?;
            let dollars = match target {
                SandboxTarget::New {
                    gpu,
                    gpu_count,
                    disk_gb,
                    provider,
                } => {
                    let offers = crate::client::list_catalog(&creds).await?.offers;
                    let cheapest = offers
                        .iter()
                        .filter(|offer| {
                            let disk_fits = offer.disk.sizable
                                || offer
                                    .disk
                                    .included_gb
                                    .is_some_and(|gb| gb >= disk_gb as f64);
                            let provider_fits = provider
                                .as_ref()
                                .is_none_or(|name| offer.provider.eq_ignore_ascii_case(name));
                            offer.gpu.eq_ignore_ascii_case(&gpu)
                                && offer.gpu_count == gpu_count
                                && disk_fits
                                && provider_fits
                        })
                        .map(|offer| offer.price_per_hour)
                        .filter(|dollars| dollars.is_finite() && *dollars >= 0.0)
                        .min_by(f64::total_cmp);
                    let (from, flag) = match &provider {
                        Some(name) => (format!(" from {name}"), format!(" --provider {name}")),
                        None => Default::default(),
                    };
                    cheapest.ok_or_else(|| anyhow!("OpenResearch has no {gpu_count}× {gpu} offer{from} with {disk_gb} GB of disk now; list them with `orx compute --gpu {gpu} --count {gpu_count}{flag}`"))?
                }
                SandboxTarget::NewCpu {
                    cpu_flavor,
                    vcpu_count,
                } => crate::client::list_cpu_catalog(&creds)
                    .await?
                    .offers
                    .into_iter()
                    .filter(|offer| {
                        offer.cpu_flavor == cpu_flavor && offer.vcpus == vcpu_count as f64
                    })
                    .map(|offer| offer.price_per_hour)
                    .filter(|dollars| dollars.is_finite() && *dollars >= 0.0)
                    .min_by(f64::total_cmp)
                    .ok_or_else(|| {
                        anyhow!("OpenResearch has no {cpu_flavor} offer with {vcpu_count} vCPUs now; list them with `orx compute --cpu`")
                    })?,
            };
            Quote {
                amount_micros: (dollars * 1e6).round() as u64,
                per: Per::Hour,
                currency: "USD".into(),
                source: "openresearch.sh".into(),
                quoted_at: crate::store::now_ms(),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(quote))
}

fn usd(micros: u64) -> String {
    let dollars = micros as f64 / 1e6;
    let decimals = if micros == 0 || dollars >= 0.01 {
        2
    } else {
        (1.0 - dollars.log10().floor()) as usize
    };
    format!("${dollars:.decimals$}")
}

fn report(
    plan: &[orx_signals::Stage],
    parent: Option<&orx_signals::Snapshot>,
    compute: &str,
    price: &Result<Option<Quote>>,
) -> String {
    let timed: Vec<_> = parent
        .into_iter()
        .map(|p| (p, true, estimate::TimedBy::Parent))
        .collect();
    let stages = estimate::stages(plan, None, false, &timed);
    let planned = stages.len();
    let duration = |ms: f64| {
        let seconds = (ms / 1000.0).round() as i64;
        if seconds < 60 {
            format!("{seconds} s")
        } else if seconds % 60 == 0 {
            format!("{} min", seconds / 60)
        } else {
            format!("{} min {} s", seconds / 60, seconds % 60)
        }
    };
    let mut lines = Vec::new();
    let mut total = 0.0;
    let mut unknown = Vec::new();
    let mut occurrences = std::collections::HashMap::new();
    for stage in stages {
        let occurrence = occurrences.entry(stage.name.clone()).or_insert(0);
        let previous = parent.and_then(|p| {
            p.phases
                .iter()
                .filter(|p| p.name == stage.name)
                .nth(*occurrence)
        });
        *occurrence += 1;
        let timing = (|| {
            let prior = stage.prior.ok_or_else(|| {
                previous
                    .and_then(|phase| estimate::prior_scale(&stage, phase).err())
                    .unwrap_or("no recorded parent duration")
            })?;
            let parent_unit = previous.and_then(|p| p.unit.as_deref());
            let unit = stage.unit.as_deref();
            let explanation = match stage.of {
                Some(of) => {
                    prior
                        .per_unit_ms
                        .filter(|each| *each > 0.0)
                        .ok_or("no completed parent count to scale")?;
                    let each = prior.ms / of;
                    let unit = unit.or(parent_unit).unwrap_or("units");
                    let per_unit = if each < 1.0 {
                        "under 1 ms".to_owned()
                    } else if each < 1000.0 {
                        format!("{each:.0} ms")
                    } else {
                        duration(each)
                    };
                    format!("{of} {unit}; the parent took {per_unit} each")
                }
                None => "(as the parent)".into(),
            };
            if !prior.ms.is_finite() {
                return Err("scaled duration exceeds the supported range");
            }
            Ok((prior.ms, explanation))
        })();
        match timing {
            Ok((ms, explanation)) => {
                total += ms;
                let join = if stage.of.is_some() { " — " } else { " " };
                lines.push(format!(
                    "{}: about {}{join}{explanation}",
                    stage.name,
                    duration(ms)
                ));
            }
            Err(reason) => {
                lines.push(format!("{}: unknown — {reason}", stage.name));
                unknown.push(stage.name);
            }
        }
    }
    lines.push(
        "Not included: queueing, provisioning, and changes in hardware or per-step work.".into(),
    );
    let none_timed = unknown.len() == planned;
    let bound = if unknown.is_empty() {
        lines.push(format!("Total: about {}", duration(total)));
        Some("about")
    } else if none_timed {
        lines.push(format!("Total: unknown ({} not timed)", unknown.join(", ")));
        None
    } else {
        lines.push(format!(
            "Total: at least {} ({} not timed)",
            duration(total),
            unknown.join(", ")
        ));
        Some("at least")
    };
    match price {
        Ok(Some(quote)) => {
            let hourly = usd(cost(quote, Per::Hour.millis() as i64));
            lines.push(format!(
                "Price: {hourly}/hr for {compute}, from {}",
                quote.source
            ));
            lines.push(match bound {
                Some(bound) => format!("Cost: {bound} {}", usd(cost(quote, total.round() as i64))),
                None => "Cost: unknown until a run times its stages".into(),
            });
        }
        Ok(None) => lines.push(format!("Cost: orx has no price for {compute}")),
        Err(error) => lines.push(format!("Cost: unknown for {compute}: {error:#}")),
    }
    if none_timed {
        lines.push("No parent timing covers these stages, so this run's duration and cost are unknown until it measures them. Tell the user so, with the hourly price when there is one, or run a short calibration before promising a duration or cost.".into());
    } else if !unknown.is_empty() {
        lines.push(format!("This is a floor: {} are not timed. Tell the user the total is unknown or run a short calibration before promising a duration or cost.", unknown.join(", ")));
    }
    lines.join("\n")
}
