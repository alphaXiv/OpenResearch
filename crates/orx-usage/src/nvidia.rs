use crate::{Failure, GpuProcess, GpuUsage, Run};

pub(crate) const PROGRAM: &str = "nvidia-smi";
const GPU_QUERY: &str = "--query-gpu=index,uuid,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,power.limit";
const APP_QUERY: &str = "--query-compute-apps=gpu_uuid,pid,used_memory,process_name";
const FORMAT: &str = "--format=csv,noheader,nounits";
const MIB: f64 = 1024.0 * 1024.0;

pub(crate) fn gpus(run: &Run) -> Result<Vec<GpuUsage>, Failure> {
    run.run(PROGRAM, &[GPU_QUERY, FORMAT])
        .map(|out| parse_gpus(&out))
}

pub(crate) fn fill(run: &Run, usage: &mut crate::MachineUsage) {
    let mut gpus = match gpus(run) {
        Ok(gpus) if gpus.is_empty() => return,
        Ok(gpus) => gpus,
        Err(Failure::Missing) => return,
        Err(failure) => return usage.gap("the NVIDIA GPUs", PROGRAM, &failure),
    };

    match run.run(PROGRAM, &[APP_QUERY, FORMAT]) {
        Ok(out) => {
            let (owners, processes): (Vec<String>, Vec<GpuProcess>) =
                parse_apps(&out).into_iter().unzip();
            #[cfg(target_os = "linux")]
            let processes = crate::linux::describe(run, processes);
            for gpu in &mut gpus {
                let held: Vec<GpuProcess> = owners
                    .iter()
                    .zip(&processes)
                    .filter(|(owner, _)| gpu.uuid.as_deref() == Some(owner.as_str()))
                    .map(|(_, process)| process.clone())
                    .collect();
                let attributable = cfg!(target_os = "linux") || held.is_empty();
                gpu.processes = attributable.then_some(held);
            }
        }
        Err(failure) => usage.gap("the processes on the NVIDIA GPUs", PROGRAM, &failure),
    }
    usage.gpus.extend(gpus);
}

fn value(field: &str) -> Option<f64> {
    field.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn mib(field: &str) -> Option<u64> {
    value(field).map(|mib| (mib * MIB) as u64)
}

pub(crate) fn parse_gpus(out: &str) -> Vec<GpuUsage> {
    out.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            if fields.len() < 9 {
                return None;
            }
            let tail = &fields[fields.len() - 6..];
            Some(GpuUsage {
                index: fields[0].parse().ok()?,
                name: fields[2..fields.len() - 6].join(","),
                uuid: Some(fields[1].to_owned()).filter(|uuid| !uuid.is_empty()),
                shared_memory: false,
                utilization: value(tail[0]),
                memory_used_bytes: mib(tail[1]),
                memory_total_bytes: mib(tail[2]),
                temperature_c: value(tail[3]),
                power_watts: value(tail[4]),
                power_limit_watts: value(tail[5]),
                processes: None,
            })
        })
        .collect()
}

fn parse_apps(out: &str) -> Vec<(String, GpuProcess)> {
    out.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, ',').map(str::trim);
            let owner = fields.next()?.to_owned();
            let pid = Some(fields.next()?.parse().ok()?);
            let memory_bytes = mib(fields.next()?);
            let name = fields.next().unwrap_or_default();
            let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
            Some((
                owner,
                GpuProcess {
                    pid,
                    user: None,
                    command: Some(base.to_owned()).filter(|base| !base.is_empty()),
                    run_id: None,
                    memory_bytes,
                },
            ))
        })
        .collect()
}
