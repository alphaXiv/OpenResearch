import type { ComputeTargetId, SaveSshSettingsReq, SetK8sSettingsReq, SetRaySettingsReq, SetSlurmSettingsReq, SetVercelReq } from "./api.gen";
import type { Requests } from "./requests";

export function createComputeApi({ json, request, call }: Requests) {
  const listEngineHosts = (signal?: AbortSignal) => call("compute.hosts", null, null, signal);

  const retryEngineHost = (alias: string) => call("compute.retryHost", { alias }, null);

  const getHfSettings = (signal?: AbortSignal) => call("settings.hf", null, null, signal);

  const saveHfToken = (token: string) => call("settings.setHf", null, { token });
  const saveHfNamespace = (namespace: string | null) => call("settings.setHfNamespace", null, { namespace });

  const getTinkerSettings = (signal?: AbortSignal) => call("settings.tinker", null, null, signal);
  const saveTinkerKey = (key: string) => call("settings.setTinker", null, { key });

  const getK8sSettings = (signal?: AbortSignal) => call("settings.k8s", null, null, signal);

  const saveK8sSettings = (body: SetK8sSettingsReq) =>
    call("settings.setK8s", null, body);

  const getModalSettings = (signal?: AbortSignal) => call("settings.modal", null, null, signal);
  const saveModalToken = (tokenId: string, tokenSecret: string) =>
    call("settings.setModal", null, { tokenId, tokenSecret });

  const getVercelSettings = (signal?: AbortSignal) => call("settings.vercel", null, null, signal);
  const getVercelScopes = (token: string | null, teamId: string | null) =>
    call("settings.vercelScopes", null, { token, teamId });
  const saveVercelSetup = (setup: SetVercelReq) =>
    call("settings.setVercel", null, setup);

  const getSshSettings = (signal?: AbortSignal) => call("settings.ssh", null, null, signal);
  const saveSshHost = (body: SaveSshSettingsReq) =>
    call("settings.saveSsh", null, body);
  const saveSshDefault = (host: string | null) => call("settings.sshDefault", null, { host });
  const testSshExecution = (host: string, container: string | null) =>
    call("settings.sshPreflight", null, { host, container });

  const getSshConfig = (signal?: AbortSignal) => call("settings.sshConfig", null, null, signal);

  const saveSshConfig = (content: string, previousContent: string) =>
    call("settings.saveSshConfig", null, { content, previousContent });

  const addComputeHost = (command: string) =>
    call("settings.addSshHost", null, { command }).then((r) => r.host);

  const removeComputeHost = (host: string) => call("settings.removeSshHost", { host }, null);

  const getSshMasterStatus = (host: string, signal?: AbortSignal) =>
    call("settings.sshMaster", null, { host }, signal);

  const getSlurmSettings = (signal?: AbortSignal) => call("settings.slurm", null, null, signal);

  const saveSlurmSettings = (body: SetSlurmSettingsReq) => call("settings.setSlurm", null, body);

  const getRaySettings = (signal?: AbortSignal) => call("settings.ray", null, null, signal);

  const saveRaySettings = (body: SetRaySettingsReq) =>
    call("settings.setRay", null, body);

  const rayPreflight = (address?: string) =>
    call("settings.rayPreflight", null, { address: address ?? null });

  const getComputeSettings = (projectId?: string, signal?: AbortSignal) =>
    call("settings.compute", null, { projectId }, signal);

  const setComputeDefault = (body: {
    backend: ComputeTargetId | null;
    flavor?: string | null;
  }) => call("settings.setComputeDefault", null, body);

  const getPublicNetwork = (signal?: AbortSignal) => call("settings.network", null, null, signal);

  const getLocalMachine = (signal?: AbortSignal) => call("settings.local", null, null, signal);

  const addOpenResearchSshKey = () => call("settings.addOpenresearchSshKey", null, null);

  const getOpenResearchSettings = (signal?: AbortSignal) =>
    call("settings.openresearch", null, null, signal);

  const getSystemMetrics = (signal?: AbortSignal) =>
    call("system.metrics", null, null, signal);

  const getComputeUsage = (signal?: AbortSignal, backend?: string) =>
    request("compute.usage", null, { backend }, { signal })
      .then((r) => r.status === 404 ? null : json(r, "compute.usage"));

  return {
    listEngineHosts,
    retryEngineHost,
    getHfSettings,
    saveHfToken,
    saveHfNamespace,
    getTinkerSettings,
    saveTinkerKey,
    getK8sSettings,
    saveK8sSettings,
    getModalSettings,
    saveModalToken,
    getVercelSettings,
    getVercelScopes,
    saveVercelSetup,
    getSshSettings,
    saveSshHost,
    saveSshDefault,
    testSshExecution,
    getSshConfig,
    saveSshConfig,
    getSshMasterStatus,
    addComputeHost,
    removeComputeHost,
    getSlurmSettings,
    saveSlurmSettings,
    getRaySettings,
    saveRaySettings,
    rayPreflight,
    getComputeSettings,
    setComputeDefault,
    getLocalMachine,
    getPublicNetwork,
    getOpenResearchSettings,
    addOpenResearchSshKey,
    getSystemMetrics,
    getComputeUsage,
  };
}
