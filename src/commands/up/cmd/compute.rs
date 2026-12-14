use crate::store::StoreExt;
use serde_json::Value;

use super::{Command, Cx, Method};
use crate::commands::up::compute_settings::{
    self as settings, AddSshHostReq, AddedHost, HfSettings, K8sSettings, ModalSettings, OkReply,
    RayPreflight, RayPreflightReq, RaySettings, SaveSshConfigReq, SaveSshDefaultReq,
    SaveSshSettingsReq, SavedModalToken, SetHfNamespaceReq, SetHfTokenReq, SetK8sSettingsReq,
    SetModalTokenReq, SetRaySettingsReq, SetSlurmSettingsReq, SetTinkerKeyReq, SetVercelReq,
    SlurmPreflightReq, SlurmSaveError, SlurmSettings, SshConfigFile, SshExecutionPreflight,
    SshMasterStatus, SshPreflightReq, SshSettings, TinkerSettings, VercelScopes, VercelScopesReq,
    VercelSettings,
};
use crate::commands::up::gpus::{self, GpuReport, GpusQuery};
use crate::commands::up::system_metrics::{self, SystemMetrics};
use crate::commands::up::{blocking_api, ApiError};
use crate::error::Result;
use crate::jobs::localbox::LocalHardware;
use crate::jobs::slurm::SlurmPreflight;
use crate::jobs::ssh::service::ActiveRuns;
use crate::store::Store;

commands!(
    Ssh,
    SaveSsh,
    SshDefault,
    SshConfig,
    SaveSshConfig,
    SshMaster,
    SshPreflight,
    AddSshHost,
    RemoveSshHost,
    Slurm,
    SaveSlurm,
    SlurmCheck,
    Ray,
    SaveRay,
    RayCheck,
    K8s,
    SaveK8s,
    Modal,
    SaveModal,
    Vercel,
    SaveVercel,
    VercelScopesCmd,
    Hf,
    SaveHf,
    SaveHfNamespace,
    Tinker,
    SaveTinker,
    Local,
    Configure,
    SshServiceRuns,
    Metrics,
    Gpus,
);

pub(crate) struct Ssh;

impl Command for Ssh {
    const NAME: &'static str = "compute.ssh";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/ssh";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = SshSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<SshSettings, ApiError> {
        settings::ssh_settings().await
    }
}

pub(crate) struct SaveSsh;

impl Command for SaveSsh {
    const NAME: &'static str = "compute.saveSsh";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ssh";
    type Cx = Cx;
    type Path = ();
    type Input = SaveSshSettingsReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SaveSshSettingsReq) -> Result<OkReply, ApiError> {
        settings::save_ssh_settings(req).await
    }
}

pub(crate) struct SshDefault;

impl Command for SshDefault {
    const NAME: &'static str = "compute.sshDefault";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ssh/default";
    type Cx = Cx;
    type Path = ();
    type Input = SaveSshDefaultReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SaveSshDefaultReq) -> Result<OkReply, ApiError> {
        settings::save_ssh_default(req).await
    }
}

pub(crate) struct SshConfig;

impl Command for SshConfig {
    const NAME: &'static str = "compute.sshConfig";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/ssh/config";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = SshConfigFile;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<SshConfigFile, ApiError> {
        settings::ssh_config().await
    }
}

pub(crate) struct SaveSshConfig;

impl Command for SaveSshConfig {
    const NAME: &'static str = "compute.saveSshConfig";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/settings/ssh/config";
    type Cx = Cx;
    type Path = ();
    type Input = SaveSshConfigReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SaveSshConfigReq) -> Result<OkReply, ApiError> {
        settings::save_ssh_config(req).await
    }
}

pub(crate) struct SshMaster;

impl Command for SshMaster {
    const NAME: &'static str = "compute.sshMaster";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/ssh/master";
    type Cx = Cx;
    type Path = ();
    type Input = SshPreflightReq;
    type Output = SshMasterStatus;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SshPreflightReq) -> Result<SshMasterStatus, ApiError> {
        settings::ssh_master_status(req).await
    }
}

pub(crate) struct SshPreflight;

impl Command for SshPreflight {
    const NAME: &'static str = "compute.sshPreflight";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ssh/preflight";
    type Cx = Cx;
    type Path = ();
    type Input = SshPreflightReq;
    type Output = SshExecutionPreflight;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        req: SshPreflightReq,
    ) -> Result<SshExecutionPreflight, ApiError> {
        settings::ssh_preflight(req).await
    }
}

pub(crate) struct AddSshHost;

impl Command for AddSshHost {
    const NAME: &'static str = "compute.addSshHost";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ssh/hosts";
    type Cx = Cx;
    type Path = ();
    type Input = AddSshHostReq;
    type Output = AddedHost;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: AddSshHostReq) -> Result<AddedHost, ApiError> {
        settings::add_compute_host(req).await
    }
}

pub(crate) struct RemoveSshHost;

impl Command for RemoveSshHost {
    const NAME: &'static str = "compute.removeSshHost";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/settings/ssh/hosts/{host}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, host: String, (): ()) -> Result<OkReply, ApiError> {
        settings::remove_compute_host(host).await
    }
}

pub(crate) struct Slurm;

impl Command for Slurm {
    const NAME: &'static str = "compute.slurm";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/slurm";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = SlurmSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<SlurmSettings, ApiError> {
        settings::slurm_settings().await
    }
}

pub(crate) struct SaveSlurm;

impl Command for SaveSlurm {
    const NAME: &'static str = "compute.saveSlurm";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/slurm";
    type Cx = Cx;
    type Path = ();
    type Input = SetSlurmSettingsReq;
    type Output = SlurmSettings;
    type Error = SlurmSaveError;

    async fn handle(
        _: Cx,
        (): (),
        req: SetSlurmSettingsReq,
    ) -> Result<SlurmSettings, SlurmSaveError> {
        settings::set_slurm_settings(req).await
    }
}

pub(crate) struct SlurmCheck;

impl Command for SlurmCheck {
    const NAME: &'static str = "compute.slurmPreflight";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/slurm/preflight";
    type Cx = Cx;
    type Path = ();
    type Input = SlurmPreflightReq;
    type Output = SlurmPreflight;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SlurmPreflightReq) -> Result<SlurmPreflight, ApiError> {
        settings::slurm_preflight(req).await
    }
}

pub(crate) struct Ray;

impl Command for Ray {
    const NAME: &'static str = "compute.ray";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/ray";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = RaySettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<RaySettings, ApiError> {
        settings::ray_settings().await
    }
}

pub(crate) struct SaveRay;

impl Command for SaveRay {
    const NAME: &'static str = "compute.saveRay";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ray";
    type Cx = Cx;
    type Path = ();
    type Input = SetRaySettingsReq;
    type Output = RaySettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetRaySettingsReq) -> Result<RaySettings, ApiError> {
        settings::set_ray_settings(req).await
    }
}

pub(crate) struct RayCheck;

impl Command for RayCheck {
    const NAME: &'static str = "compute.rayPreflight";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ray/preflight";
    type Cx = Cx;
    type Path = ();
    type Input = RayPreflightReq;
    type Output = RayPreflight;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: RayPreflightReq) -> Result<RayPreflight, ApiError> {
        Ok(settings::ray_preflight(req).await)
    }
}

pub(crate) struct K8s;

impl Command for K8s {
    const NAME: &'static str = "compute.k8s";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/k8s";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = K8sSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<K8sSettings, ApiError> {
        Ok(settings::k8s_settings().await)
    }
}

pub(crate) struct SaveK8s;

impl Command for SaveK8s {
    const NAME: &'static str = "compute.saveK8s";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/k8s";
    type Cx = Cx;
    type Path = ();
    type Input = SetK8sSettingsReq;
    type Output = K8sSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetK8sSettingsReq) -> Result<K8sSettings, ApiError> {
        settings::set_k8s_settings(req).await
    }
}

pub(crate) struct Modal;

impl Command for Modal {
    const NAME: &'static str = "compute.modal";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/modal";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ModalSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<ModalSettings, ApiError> {
        settings::modal_settings().await
    }
}

pub(crate) struct SaveModal;

impl Command for SaveModal {
    const NAME: &'static str = "compute.saveModal";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/modal";
    type Cx = Cx;
    type Path = ();
    type Input = SetModalTokenReq;
    type Output = SavedModalToken;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetModalTokenReq) -> Result<SavedModalToken, ApiError> {
        settings::set_modal_token(req).await
    }
}

pub(crate) struct Vercel;

impl Command for Vercel {
    const NAME: &'static str = "compute.vercel";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/vercel";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = VercelSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<VercelSettings, ApiError> {
        Ok(settings::vercel_settings().await)
    }
}

pub(crate) struct SaveVercel;

impl Command for SaveVercel {
    const NAME: &'static str = "compute.saveVercel";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/vercel";
    type Cx = Cx;
    type Path = ();
    type Input = SetVercelReq;
    type Output = VercelSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetVercelReq) -> Result<VercelSettings, ApiError> {
        settings::set_vercel(req).await
    }
}

pub(crate) struct VercelScopesCmd;

impl Command for VercelScopesCmd {
    const NAME: &'static str = "compute.vercelScopes";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/vercel/scopes";
    type Cx = Cx;
    type Path = ();
    type Input = VercelScopesReq;
    type Output = VercelScopes;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: VercelScopesReq) -> Result<VercelScopes, ApiError> {
        settings::vercel_scopes_route(req).await
    }
}

pub(crate) struct Hf;

impl Command for Hf {
    const NAME: &'static str = "compute.hf";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/hf";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = HfSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<HfSettings, ApiError> {
        Ok(settings::hf_token_status().await)
    }
}

pub(crate) struct SaveHf;

impl Command for SaveHf {
    const NAME: &'static str = "compute.saveHf";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/hf";
    type Cx = Cx;
    type Path = ();
    type Input = SetHfTokenReq;
    type Output = HfSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetHfTokenReq) -> Result<HfSettings, ApiError> {
        settings::configure_hf(Some(req.token), None).await
    }
}

pub(crate) struct SaveHfNamespace;

impl Command for SaveHfNamespace {
    const NAME: &'static str = "compute.saveHfNamespace";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/hf/namespace";
    type Cx = Cx;
    type Path = ();
    type Input = SetHfNamespaceReq;
    type Output = HfSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetHfNamespaceReq) -> Result<HfSettings, ApiError> {
        settings::configure_hf(None, Some(req.namespace)).await
    }
}

pub(crate) struct Tinker;

impl Command for Tinker {
    const NAME: &'static str = "compute.tinker";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/tinker";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = TinkerSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<TinkerSettings, ApiError> {
        settings::tinker_settings().await
    }
}

pub(crate) struct SaveTinker;

impl Command for SaveTinker {
    const NAME: &'static str = "compute.saveTinker";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/tinker";
    type Cx = Cx;
    type Path = ();
    type Input = SetTinkerKeyReq;
    type Output = TinkerSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetTinkerKeyReq) -> Result<TinkerSettings, ApiError> {
        settings::set_tinker_key(req).await
    }
}

pub(crate) struct Local;

impl Command for Local {
    const NAME: &'static str = "compute.local";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/local";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = LocalHardware;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<LocalHardware, ApiError> {
        settings::local_machine_settings().await
    }
}

pub(crate) struct Configure;

impl Command for Configure {
    const NAME: &'static str = "compute.configure";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/compute/configure/{backend}";
    type Cx = Cx;
    type Path = String;
    type Input = Value;
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, backend: String, body: Value) -> Result<Value, ApiError> {
        settings::configure(&backend, body).await
    }
}

pub(crate) struct SshServiceRuns;

impl Command for SshServiceRuns {
    const NAME: &'static str = "compute.sshServiceActiveRuns";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/ssh-service/active-runs";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ActiveRuns;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<ActiveRuns, ApiError> {
        blocking_api(|| Ok(crate::commands::remote_host::active_runs(&Store::open()?)?)).await
    }
}

pub(crate) struct Metrics;

impl Command for Metrics {
    const NAME: &'static str = "compute.systemMetrics";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/system/metrics";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = SystemMetrics;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<SystemMetrics, ApiError> {
        system_metrics::get_system_metrics().await
    }
}

pub(crate) struct Gpus;

impl Command for Gpus {
    const NAME: &'static str = "compute.gpus";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/compute/gpus";
    type Cx = Cx;
    type Path = ();
    type Input = GpusQuery;
    type Output = GpuReport;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), query: GpusQuery) -> Result<GpuReport, ApiError> {
        gpus::get_compute_gpus(query).await
    }
}
