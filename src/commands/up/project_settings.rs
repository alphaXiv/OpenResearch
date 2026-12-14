use super::*;
use crate::store::{ComputeDefault, SlurmDefaults};

pub(super) fn compute_default(target: ComputeDefault) -> Result<ComputeDefault> {
    let backend = target.backend.trim().to_string();
    let flavor = target
        .flavor
        .map(|flavor| flavor.trim().to_string())
        .filter(|flavor| !flavor.is_empty());
    local::validate_compute_default(&backend, flavor.as_deref())?;
    Ok(ComputeDefault { backend, flavor })
}

pub(super) fn nonempty(value: String) -> Option<String> {
    Some(value.trim().to_string()).filter(|value| !value.is_empty())
}

pub(super) fn slurm_defaults(defaults: SlurmDefaults) -> Result<SlurmDefaults> {
    let checked = |flag: &str, value: Option<String>| -> Result<Option<String>> {
        let Some(value) = value.and_then(nonempty) else {
            return Ok(None);
        };
        crate::jobs::slurm::parse_value(flag, &value)?;
        Ok(Some(value))
    };
    Ok(SlurmDefaults {
        account: checked("--account", defaults.account)?,
        partition: checked("--partition", defaults.partition)?,
        qos: checked("--qos", defaults.qos)?,
    })
}

pub(super) fn k8s_namespace(namespace: String) -> Result<String> {
    let label = namespace.len() <= 63
        && namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !namespace.starts_with('-')
        && !namespace.ends_with('-');
    if !label {
        return Err(anyhow!(
            "'{namespace}' isn't a Kubernetes namespace. Use lowercase letters, digits and -, up to 63 characters."
        ));
    }
    Ok(namespace)
}

pub(super) fn lit_sources(mut names: Vec<String>) -> Result<Vec<String>> {
    if let Some(unknown) = names.iter().find(|name| {
        !<crate::LitSource as clap::ValueEnum>::value_variants()
            .iter()
            .any(|source| source.as_str() == name.as_str())
    }) {
        return Err(anyhow!("Unknown literature source '{unknown}'."));
    }
    names.sort();
    names.dedup();
    Ok(names)
}
