import type { AcpDefinition, OpenCodeProvider } from "@/api/api";
import type { RecordChanges } from "@/components/settings/AgentRows";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutSaveAcpHarness, mutRemoveLocalModel, mutRemoveAcpHarness } from "@/mutations/settings";

export function useAgentActions() {
  const workspace = useWorkspace();
  const { queryClient, api } = workspace;
  const { getHarnessesQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, refreshHarnesses, refreshHarness } = workspace.queries;

  const load = (retryRejected = false) => {
    void refreshHarnesses(true, retryRejected).catch(() => {});
  };
  const refreshOpenCode = () => { void refreshHarness("opencode").catch(() => {}); };

  const saver = (write: (changes: RecordChanges) => Promise<unknown>, queryKey: readonly unknown[]) => async (changes: RecordChanges) => {
    await write(changes);
    await queryClient.refetchQueries({ queryKey });
  };
  const saveProfile = (id: string) => saver((changes) => api.updateAgent(id, changes), getHarnessesQuery().queryKey);
  const saveProvider = (id: string) => saver((changes) => api.updateAgent(`opencode:${id}`, changes), getOpenCodeProvidersQuery().queryKey);
  const saveEndpoint = (id: string) => saver((changes) => api.updateAgent(`opencode:${id}`, changes), getLocalModelsQuery().queryKey);
  const saveLabel = (key: string, ownName: string, definition?: AcpDefinition) => saver(async ({ name, icon, logo }) => {
    if (definition && name !== undefined) {
      const { id, ...fields } = definition;
      await mutSaveAcpHarness.runAsHeadlessPromise(workspace, { ...fields, name }, id, {});
    }
    const label = {
      ...(name !== undefined && !definition ? { name: name === ownName ? null : name } : {}),
      ...(icon ? { icon } : {}),
      ...(logo !== undefined ? { logo } : {}),
    };
    if (Object.keys(label).length) await api.updateAgent(key, label);
  }, getHarnessesQuery().queryKey);

  const replaceProviderKey = async (id: string, apiKey: string) => {
    await api.replaceOpenCodeProviderKey(id, apiKey);
    refreshOpenCode();
  };
  const setProfileKey = async (id: string, apiKey: string) => { await api.setAgentProfileKey(id, apiKey); };
  const startProviderSignIn = async (provider: OpenCodeProvider) => {
    const method = (await api.getOpenCodeIntegrations()).find((item) => item.id === provider.id)?.methods.find((item) => item.type === "oauth");
    if (!method?.id) throw new Error(m.add_agent_oauth_unavailable({ name: provider.name }));
    return api.startOpenCodeSignIn({ integration: provider.id, method: method.id, name: provider.name, ...(provider.icon ? { icon: provider.icon } : {}) });
  };

  return {
    load,
    refreshOpenCode,
    saveProfile,
    saveProvider,
    saveEndpoint,
    saveLabel,
    replaceProviderKey,
    setProfileKey,
    startProviderSignIn,
    removeProfile: (id: string) => api.removeAgentProfile(id),
    removeAcp: (id: AcpDefinition["id"]) => mutRemoveAcpHarness.runAsHeadlessPromise(workspace, id, {}),
    removeInstall: async (id: string) => { await api.removeHarnessInstall(id); await refreshHarness(id).catch(() => {}); },
    removeProvider: (id: string) => api.removeOpenCodeProvider(id),
    removeEndpoint: (id: string) => mutRemoveLocalModel.runAsHeadlessPromise(workspace, id, {}),
    removeFoundProvider: (id: string) => api.removeFoundProvider(id),
  };
}
