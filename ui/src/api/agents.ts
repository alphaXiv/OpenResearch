import type { AcpDefinition, AgentIcon, ClearLimitRequest, Connect, HarnessId, Probe, ResetRequest } from "./api.gen";
import type { OpenCodeAnswer } from "./api";
import type { Requests } from "./requests";

export function createAgentsApi({ refuse, json, request, call }: Requests) {
  const getUsage = (chat: string | null, signal?: AbortSignal) =>
    request("usage.get", null, { chat }, { signal }).then((r) => r.status === 404 ? null : json(r, "usage.get"));

  const refreshUsage = () => call("usage.refresh", null, {}).then(() => undefined);

  const resetUsage = (body: ResetRequest) =>
    call("usage.reset", null, body).then((r) => r.outcome);

  const clearUsageLimit = (body: ClearLimitRequest) =>
    call("usage.limit.clear", null, body).then(() => undefined);

  const allowClaudeRootFullAccess = () =>
    call("harnesses.claude.allowRootFullAccess", null, null);

  const getHarnessSetupCommands = (signal?: AbortSignal) =>
    call("harnesses.setup.commands", null, null, signal);

  const getHarnesses = (refresh = false, retryRejected = false, signal?: AbortSignal, harness?: HarnessId) => {
    const query = { refresh: refresh ? 1 : null, retry: retryRejected ? 1 : null, harness: harness ?? null };
    return call("harnesses.list", null, query, signal).then((r) => {
      for (const model of r.harnesses.flatMap((h) => h.models)) model.parsed.variant.speed ??= model.parsed.variant.fast ? "fast" : null;
      return r.harnesses;
    });
  };

  const listAcpHarnesses = () => call("harnesses.acp.list", null, null);
  const listAcpPresets = () => call("harnesses.acp.presets", null, null);
  const saveAcpHarness = (definition: Omit<AcpDefinition, "id">, id?: string) => (id
    ? call("harnesses.acp.update", { id }, definition)
    : call("harnesses.acp.create", null, definition));
  const removeAcpHarness = (id: string) => call("harnesses.acp.delete", { id }, null);
  const saveAcpKey = (id: string, apiKey: string) => call("harnesses.acp.saveKey", { id }, { apiKey });
  const removeHarnessInstall = (id: HarnessId) => request("harnesses.install.remove", { id }, null).then(async (response) => {
    if (!response.ok) await refuse(response);
  });
  const testAcpHarness = (definition: Omit<AcpDefinition, "id">) =>
    call("harnesses.acp.test", null, definition);
  const getLocalModels = (signal?: AbortSignal) => call("localModels.list", null, null, signal);
  const discoverLocalModels = (request: Probe) => call("localModels.discover", null, request);
  const connectLocalModel = (request: Connect) => call("localModels.connect", null, request);
  const checkLocalModel = (id: string) => call("localModels.check", { id }, null);
  const removeLocalModel = (id: string, model?: string) => call("localModels.remove", { id }, { model });

  const createAgentProfile = (body: { harness: "claude-code" | "codex"; name: string; icon?: AgentIcon }) => call("agentProfiles.create", null, body);
  const updateAgent = (key: string, body: { name?: string | null; icon?: AgentIcon | null; logo?: string | null }) => call("agents.edit", { key }, body);
  const removeAgentProfile = (id: string) => call("agentProfiles.delete", { id }, null);
  const setAgentProfileKey = (id: string, apiKey: string) => call("agentProfiles.setKey", { id }, { apiKey });
  const setAgentProfileKeyFromEnv = (id: string, body: { envKey: string; projectId?: string }) => call("agentProfiles.setKeyFromEnv", { id }, body);

  const getOpenCodeProviders = (signal?: AbortSignal) => call("opencode.providers.list", null, null, signal);
  const addOpenCodeProvider = (body: { provider: string; apiKey: string; name: string; icon?: AgentIcon }) => call("opencode.providers.add", null, body);
  const addOpenCodeProviderFromEnv = (body: { provider: string; envKey: string; projectId?: string; name: string; icon?: AgentIcon }) =>
    call("opencode.providers.addFromEnv", null, body);
  const replaceOpenCodeProviderKey = (id: string, apiKey: string) => call("opencode.providers.replaceKey", { id }, { apiKey });
  const removeOpenCodeProvider = (id: string) => call("opencode.providers.remove", { id }, null);
  const removeFoundProvider = (id: string) => call("opencode.foundProviders.remove", { id }, null);
  const getOpenCodeIntegrations = (signal?: AbortSignal) => call("opencode.integrations", null, null, signal);
  const startOpenCodeSignIn = (body: { integration: string; method: string; name: string; icon?: AgentIcon; answer?: Record<string, OpenCodeAnswer> }) =>
    call("opencode.signIn.start", null, body);
  const getOpenCodeSignIn = (attempt: string, signal?: AbortSignal) =>
    call("opencode.signIn.status", { attempt }, null, signal);
  const sendOpenCodeSignInCode = (attempt: string, code: string) => call("opencode.signIn.code", { attempt }, { code });
  const cancelOpenCodeSignIn = (attempt: string) => call("opencode.signIn.cancel", { attempt }, null);

  return {
    getUsage,
    refreshUsage,
    resetUsage,
    clearUsageLimit,
    allowClaudeRootFullAccess,
    getHarnessSetupCommands,
    getHarnesses,
    listAcpHarnesses,
    listAcpPresets,
    saveAcpHarness,
    removeAcpHarness,
    saveAcpKey,
    removeHarnessInstall,
    testAcpHarness,
    getLocalModels,
    discoverLocalModels,
    connectLocalModel,
    checkLocalModel,
    removeLocalModel,
    createAgentProfile,
    updateAgent,
    removeAgentProfile,
    setAgentProfileKey,
    setAgentProfileKeyFromEnv,
    getOpenCodeProviders,
    addOpenCodeProvider,
    addOpenCodeProviderFromEnv,
    replaceOpenCodeProviderKey,
    removeOpenCodeProvider,
    removeFoundProvider,
    getOpenCodeIntegrations,
    startOpenCodeSignIn,
    getOpenCodeSignIn,
    sendOpenCodeSignInCode,
    cancelOpenCodeSignIn,
  };
}
