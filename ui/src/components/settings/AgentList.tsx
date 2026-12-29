import { useContext, useState } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { formatAcpCommand } from "@/utils/chat/acp";
import { AcpAuthDialog } from "./AcpAuthDialog";
import { HarnessSetupDialog, useAgentSignIn } from "./HarnessSetupDialog";
import { RefreshAgents, useAgentRefresh } from "./RefreshAgents";
import { AcpHarnessDialog } from "./AcpHarnessDialog";
import type { SetupAction } from "@/utils/harnessSetupState";
import { KeyDialog } from "./KeyDialog";
import { useQuery } from "@tanstack/react-query";
import { mutUpdateUiState, mutSaveAcpHarness, mutRemoveLocalModel, mutRemoveAcpHarness } from "@/mutations/settings";
import { Link2, Plus, SquareTerminal } from "lucide-react";
import type { AcpDefinition, FoundProvider, AgentProfile, Harness, LocalModelConnection, OpenCodeProvider } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { claudeProviderLabel } from "@/utils/claudeProvider";
import { foundProviderMark, harnessMark, listedSignedOut, pickerAgents, providerMark } from "@/components/chat/pickerAgents";
import { BrandMark } from "./HarnessLogo";
import { agentModelLines, harnessKey, keptInstall, modelsAvailable } from "@/utils/chat/modelSelection";
import { Button, LoadingRow, Spinner, Switch, type BadgeVariant } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { KV_CLASS_NAME, SETTINGS_NOTE_CLASS_NAME, SECTION_CLASS_NAME } from "./settingsClassNames";
import { settingsCommandPath, RunnableNote, CommandRunTerminal } from "./RunnableNote";
import { useCommandRun } from "@/hooks/useCommandRun";
import { harnessSetupPath, sortHarnesses, canConfigureHarness, opencodeVersion } from "@/utils/harnesses";
import { type RecordChanges, ModelCount, RecordRow, EndpointRow, type FreeModelsInstall, FreeModelsRow } from "./AgentRows";
import { CODEX_KEY, RECOMMENDED_TILES, providerTile, providerRank, profileTile, keyKind } from "@/utils/agentProviders";
import { TileMark, ChoiceGrid } from "./AgentTiles";
import { type AddedAgent, AddAgentDialog } from "./AddAgentDialog";
import { OpenCodeSignInDialog } from "./AgentSignInPanels";

function harnessStatus(h: Harness): { cls: string; variant: BadgeVariant; label: string } {
  if (h.catalogPending) return { cls: "warn", variant: "warning", label: m.onboarding_checking() };
  if (h.authCheckFailed) return { cls: "warn", variant: "warning", label: m.settings_page_unable_to_verify() };
  if (h.id.startsWith("acp:") && h.authState === "needsLogin") return { cls: "warn", variant: "warning", label: m.acp_auth_setup_needed() };
  if (h.id.startsWith("acp:") && h.authState === "ready") return { cls: "ok", variant: "success", label: h.authEnvKey ? m.onboarding_api_key() : m.settings_page_ready_to_use() };
  if (h.agentReady && !h.authenticated && h.authMethod !== "local") return { cls: "warn", variant: "warning", label: m.onboarding_not_signed_in() };
  if (h.agentReady) return { cls: "ok", variant: "success", label: h.authMethod === "thirdParty" || claudeProviderLabel(h) ? m.settings_page_ready_to_use() : h.authMethod === "local" ? m.onboarding_ready() : m.settings_page_signed_in() };
  if (!h.installed) return { cls: "warn", variant: "warning", label: m.settings_page_not_installed() };
  if (h.installBroken) return { cls: "warn", variant: "warning", label: m.settings_page_install_broken() };
  if (h.authMethod === "local") return { cls: "warn", variant: "warning", label: m.onboarding_server_unavailable() };
  if (h.needsConfigRepair || h.authState === "unknown") return { cls: "warn", variant: "warning", label: m.settings_page_unable_to_verify() };
  if (h.authState === "unsupported") return { cls: "warn", variant: "warning", label: m.settings_page_update_required() };
  return { cls: "warn", variant: "warning", label: m.settings_page_not_signed_in() };
}

function AuthLabel({ h }: { h: Harness }) {
  if (h.id === "opencode" && h.agentReady && !h.authenticated && !h.authMethod) return <>{m.settings_free_models_no_sign_in()}</>;
  const provider = claudeProviderLabel(h);
  if (provider) return <>{provider}</>;
  if (!h.authMethod) return <>—</>;
  if (h.authMethod === "local") return <>{m.projects_local()}</>;
  if (h.authMethod === "thirdParty") return <>{m.settings_providers()}</>;
  return <>{h.authMethod === "oauth" ? m.settings_oauth_login() : m.onboarding_api_key()}</>;
}

export function AgentList({ remote, host, onboarding }: {
  remote: boolean;
  host?: string;
  onboarding?: {
    host?: string;
    onAdded: (added: AddedAgent) => void;
    freeModels: FreeModelsInstall & { installing: boolean };
  };
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();
  const { showCustomDialog, showConfirmDialog } = workspace.dialogs;
  const { getHarnessesQuery, getHarnessSetupCommandsQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, getUiStateQuery, listAcpHarnessesQuery, refreshHarnesses, refreshHarness } = workspace.queries;
  const { workspaceKey, queryClient, api } = workspace;

  const harnessesOptions = getHarnessesQuery();
  const { data: harnesses = null, error: harnessesError } = useQuery(harnessesOptions);
  const refresh = useAgentRefresh();
  const providersOptions = getOpenCodeProvidersQuery();
  const providers = useQuery(providersOptions);
  const endpointsOptions = getLocalModelsQuery();
  const endpoints = useQuery(endpointsOptions);
  const [active, setActive] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const setupRun = useCommandRun();
  const signIn = useAgentSignIn();
  const setupCommands = useQuery(getHarnessSetupCommandsQuery());
  const definitions = useQuery(listAcpHarnessesQuery());
  const presets = useQuery({ queryKey: workspaceKey("getAcpPresets"), queryFn: api.listAcpPresets });
  const { data: uiState } = useQuery(getUiStateQuery());
  const withAlert = async (action: () => Promise<unknown>) => {
    try { await action(); }
    catch (error) { showAlert(error instanceof Error ? error.message : String(error), "error"); }
  };

  const load = (retryRejected = false) => {
    void refreshHarnesses(true, retryRejected).catch(() => {});
  };

  const orderedHarnesses = sortHarnesses(harnesses ?? []);
  const opencode = orderedHarnesses.find((h) => h.id === "opencode");
  const records = [...(providers.data ?? [])].sort((a, b) => providerRank(a) - providerRank(b));
  const works = (h: Harness) => h.agentReady && !h.authCheckFailed;
  const recorded = (id: string) => id === "opencode"
    || records.some((record) => record.id === id || record.canonical === id)
    || Boolean(endpoints.data?.some((connection) => connection.id === id));
  const signIns = opencode && works(opencode) ? [...(opencode.account?.split(", ") ?? []), ...opencode.models.map((model) => model.id.split("/")[0])] : [];
  const found: FoundProvider[] = !opencode?.installed ? []
    : opencode.foundProviders ?? [...new Set(signIns)].filter((id) => id && !recorded(id)).map((id) => ({ id, sources: ["catalog"], removable: false }));
  const kept = (h: Harness) => Boolean(h.profile || keptInstall(h) || definitions.data?.some((definition) => definition.id === h.id));
  const signedIn = (h: Harness) => !(h.profile || keptInstall(h)) || h.authState !== "needsLogin" || listedSignedOut(h);
  const rows = orderedHarnesses
    .filter((h) => harnessKey(h) !== adding && signedIn(h))
    .filter((h) => kept(h) || listedSignedOut(h)
      || (h.id === "opencode" ? (records.length > 0 || found.length > 0) && (h.installBroken || h.needsConfigRepair || (!h.agentReady && !h.catalogPending)) : works(h)))
    .filter((h, index, all) => h.profile || !h.setupUrl || all.findIndex((other) => other.setupUrl === h.setupUrl) === index);
  const offersFreeModels = opencode?.installed && !opencode.installBroken;
  const freeModels = opencode?.models.filter((model) => model.id.startsWith("opencode/")) ?? [];
  const listed = (provider: string) => `opencode:${provider}` !== adding;
  const empty = rows.length === 0 && !records.length && !endpoints.data?.length && !found.length && !offersFreeModels;

  const openAcp = (definition?: AcpDefinition) => showCustomDialog({
    component: AcpHarnessDialog,
    props: {
      customOnly: !definition,
      definition,
      onSaved: (id) => {
        onboarding?.onAdded({ harness: id });
        load(true);
      },
    },
    onConfirm: (save) => save(),
    onCancel: "close",
  });
  const openAuth = (harness: Harness) => showCustomDialog({
    component: AcpAuthDialog,
    props: { remote, harness },
    onConfirm: () => {},
    onCancel: "close",
  });
  const openSetup = (harness: Harness, options: { action?: SetupAction } = {}) => {
    const commands = queryClient.getQueryData(getHarnessSetupCommandsQuery().queryKey)?.[harness.id];
    if (remote || !commands) return;
    showCustomDialog({
      component: HarnessSetupDialog,
      props: { harness, commands, onAuth: openAuth, ...options },
      onConfirm: () => {},
      onCancel: "close",
    });
  };
  const openReplaceKey = (provider: OpenCodeProvider) => {
    const { tile, key } = providerTile(provider);
    const save = async (apiKey: string) => {
      await api.replaceOpenCodeProviderKey(provider.id, apiKey);
      void refreshHarness("opencode").catch(() => {});
    };
    showCustomDialog({
      component: KeyDialog,
      props: { name: provider.name, icon: provider.icon ?? undefined, tile, method: key, save },
      onConfirm: (run) => run(),
      onCancel: "close",
    });
  };
  const openCodexKey = (profile: Pick<AgentProfile, "id" | "name" | "icon">, adding = false) => {
    const save = async (apiKey: string) => { await api.setAgentProfileKey(profile.id, apiKey); };
    showCustomDialog({
      component: KeyDialog,
      props: { name: profile.name, icon: profile.icon, tile: profileTile("codex"), method: CODEX_KEY, adding, save },
      onConfirm: (run) => run(),
      onCancel: "close",
    });
  };
  const signInAgain = async (provider: OpenCodeProvider) => {
    const start = async () => {
      const method = (await api.getOpenCodeIntegrations()).find((item) => item.id === provider.id)?.methods.find((item) => item.type === "oauth");
      if (!method?.id) throw new Error(m.add_agent_oauth_unavailable({ name: provider.name }));
      return api.startOpenCodeSignIn({ integration: provider.id, method: method.id, name: provider.name, ...(provider.icon ? { icon: provider.icon } : {}) });
    };
    await withAlert(async () => {
      const first = await start();
      showCustomDialog({
        component: OpenCodeSignInDialog,
        props: { name: provider.name, first, start },
        onConfirm: () => { void refreshHarness("opencode").catch(() => {}); },
        onCancel: "disable",
      });
    });
  };
  const confirmRemove = (name: string, action: () => Promise<unknown>, description = m.settings_remove_agent_description()) => showConfirmDialog({
    title: m.settings_remove_agent_title({ name }),
    description,
    destructive: true,
    confirmLabel: m.chat_panel_remove(),
    onConfirm: async () => { await action(); },
    onCancel: "close",
  });
  const openAdd = (tile?: string) => showCustomDialog({
    component: AddAgentDialog,
    props: { remote, host: onboarding?.host ?? host, tile, hideRecommended: Boolean(onboarding), onCustomAcp: () => openAcp(), onEditAcp: openAcp, onAdding: setAdding },
    onConfirm: (added) => onboarding?.onAdded(added),
    onCancel: "disable",
  });
  const saver = (write: (changes: RecordChanges) => Promise<unknown>, queryKey: readonly unknown[]) => async (changes: RecordChanges) => {
    await write(changes);
    await queryClient.refetchQueries({ queryKey });
  };

  const hidden = uiState?.hiddenAgents ?? [];
  const legacyFound = hidden.includes("opencode") ? found.map((provider) => `opencode:${provider.id}`) : [];
  const turnedOff = new Set([...hidden, ...legacyFound]);
  const othersOn = (turningOff?: string) => {
    const agents = pickerAgents((harnesses ?? []).map((h) => ({ ...h, off: false, offProviders: [] })), records, endpoints.data ?? []);
    return agents.some((agent) => agent.provider !== "opencode" && agent.key !== turningOff && !turnedOff.has(agent.key));
  };
  const switchAgent = (key: string, on: boolean) => {
    if (!uiState) return;
    const current = [...hidden.filter((id) => id !== "opencode" || !key.startsWith("opencode:")), ...(key.startsWith("opencode:") ? legacyFound : [])];
    const hiddenAgents = on ? current.filter((id) => id !== key) : [...new Set([...current, key])];

    const freeModelsBack = !on && !othersOn(key) && !uiState.opencodeFreeModels;
    const reload = freeModelsBack ? () => load() : () => void queryClient.invalidateQueries({ queryKey: getHarnessesQuery().queryKey });
    mutUpdateUiState.runWithOptions(workspace, { hiddenAgents, ...(freeModelsBack ? { opencodeFreeModels: true } : {}) }, { onSuccessData: reload });
  };
  const freeModelsLocked = !othersOn();
  const agentSwitch = (key: string, name: string) => uiState && (
    <Switch type="button" checked={!turnedOff.has(key)} aria-label={m.settings_agent_use({ name })} onClick={() => switchAgent(key, turnedOff.has(key))} />
  );

  const expandable = !onboarding;
  const rowProps = (id: string) => ({
    expandable,
    expanded: active === id,
    controls: elementId(`agent-details-${id}`),
    onToggle: () => setActive((current) => current === id ? null : id),
  });
  const saveLabel = (key: string, ownName: string, queryKey: readonly unknown[], definition?: AcpDefinition) => saver(async ({ name, icon, logo }) => {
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
  }, queryKey);

  const harnessRow = (h: Harness) => {
    const commands = setupCommands.data?.[h.id];
    const status = harnessStatus(h);
    const signedOut = !h.catalogPending && (!h.agentReady || Boolean(h.authCheckFailed));
    const available = modelsAvailable(agentModelLines(h.id, h.models).length);
    const openSignIn = h.authState === "needsLogin" ? signIn(h) : undefined;
    const signInButton = openSignIn && (
      <Button size="small" onClick={openSignIn} aria-haspopup="dialog">{m.harness_setup_login()}</Button>
    );
    if (h.profile) {
      const { profile } = h;
      const remove = () => confirmRemove(profile.name, () => api.removeAgentProfile(profile.id));
      const account = [h.accountName ?? h.account, h.plan].filter(Boolean).join(" · ") || (h.authMethod === "apiKey" ? m.onboarding_api_key() : status.label);
      return (
        <RecordRow
          key={profile.id}
          {...rowProps(profile.id)}
          {...harnessMark(h)}
          name={profile.name}
          detail={signedOut ? status.label : h.agentReady && h.models.length > 0 ? `${account} · ${available}` : account}
          warn={signedOut}
          off={turnedOff.has(profile.id)}
          action={<>{signInButton}{agentSwitch(profile.id, profile.name)}</>}
          logo={profile.logo}
          onRemove={remove}
          onSave={saver((changes) => api.updateAgent(profile.id, changes), harnessesOptions.queryKey)}
        >
          <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
            {h.account && <><span className="k">{m.settings_page_account()}</span><span className="v">{h.account}</span></>}
            {h.plan && <><span className="k">{m.settings_page_plan()}</span><span className="v">{h.plan}</span></>}
            <span className="k">{m.settings_page_version()}</span>
            <span className="v">{h.version ?? "—"}{h.managed && ` · ${m.settings_page_installed_by_openresearch()}`}</span>
            <span className="k">{m.settings_page_agent_models()}</span>
            <span className="v">{h.models.length > 0 ? <ModelCount harness={h.id} models={h.models} /> : h.agentReady ? m.settings_no_models() : m.settings_none()}</span>
          </div>
          <div className="mt-3 flex items-center gap-2">
            {!remote && h.id === "codex" && h.authMethod === "apiKey" && <Button size="small" onClick={() => openCodexKey(profile)} aria-haspopup="dialog">{m.settings_replace_key()}</Button>}
            <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
          </div>
        </RecordRow>
      );
    }
    const acp = definitions.data?.find((definition) => definition.id === h.id);
    const action = !openSignIn && !h.agentReady && !h.catalogPending && !h.id.startsWith("acp:") && Boolean(canConfigureHarness(h, remote, commands));
    const noModels = h.agentReady && !h.models.length;
    const account = [h.accountName, h.plan].filter(Boolean).join(" · ") ||
      (h.accountLoading
        ? m.onboarding_loading_account()
        : claudeProviderLabel(h) ||
          (h.authMethod === "apiKey" ? m.onboarding_api_key() : h.authMethod === "local" ? m.projects_local() : status.label));
    const detail = h.authCheckFailed || !h.agentReady
        ? status.label
        : noModels ? m.settings_no_models()
        : `${account} · ${available}`;
    const ownName = presets.data?.find((preset) => preset.setupUrl === h.setupUrl)?.name ?? h.name;
    const name = h.label?.name ?? ownName;
    const switchable = h.id !== "opencode";
    const replaceKey = h.id.startsWith("acp:") && Boolean(h.authEnvKey) && h.agentReady && !h.catalogPending;
    const showCodexKey = !remote && h.id === "codex" && Boolean(h.authEnvKey) && (h.authState === "needsLogin" || h.authMethod === "apiKey");
    const remove = acp ? () => confirmRemove(name, () => mutRemoveAcpHarness.runAsHeadlessPromise(workspace, acp.id, {}))
      : keptInstall(h) ? () => confirmRemove(name, async () => { await api.removeHarnessInstall(h.id); await refreshHarness(h.id).catch(() => {}); })
      : undefined;
    return (
      <RecordRow
        key={h.id}
        {...rowProps(h.id)}
        {...harnessMark(h)}
        name={name}
        detail={detail}
        off={switchable && turnedOff.has(h.id)}
        warn={Boolean(h.authCheckFailed) || (!h.agentReady && !h.catalogPending) || noModels}
        action={<>
          {signInButton}
          {action && (
            <Button size="small" onClick={() => openSetup(h)} disabled={!commands} aria-haspopup="dialog">
              <SquareTerminal size={14} />
              {h.authState === "unsupported" ? m.harness_setup_update() : m.harness_setup_install()}
            </Button>
          )}
          {switchable && agentSwitch(h.id, name)}
        </>}
        logo={h.label?.logo}
        onRemove={remove}
        onSave={saveLabel(h.id, ownName, harnessesOptions.queryKey, acp)}
      >
        {((!remote && h.adapterMissing) || (h.id.startsWith("acp:") && !h.adapterMissing && !h.agentReady && !h.catalogPending) || acp) && (
          <div className="mb-3 flex items-center gap-2.5">
            {!remote && h.adapterMissing && <Button size="small" onClick={() => openSetup(h)} disabled={!commands} aria-haspopup="dialog"><SquareTerminal size={14} />{m.acp_install_adapter()}</Button>}
            {h.id.startsWith("acp:") && !h.adapterMissing && !h.agentReady && !h.catalogPending && <Button size="small" onClick={() => openAuth(h)} aria-haspopup="dialog">{status.label}</Button>}
            {acp && <><Button size="small" onClick={() => openAcp(acp)}>{m.activity_edit()}</Button><Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button></>}
          </div>
        )}
        <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
          {(acp || !h.managed) && (
            <>
              <span className="k">{acp ? m.acp_executable() : m.settings_page_binary()}</span>
              <span className="v">{acp ? formatAcpCommand(acp.executable, acp.arguments ?? []) : h.binPath ?? m.settings_not_found_on_path()}</span>
            </>
          )}
          <span className="k">{m.settings_page_version()}</span>
          <span className="v">{h.version ?? "—"}{h.managed && ` · ${m.settings_page_installed_by_openresearch()}`}</span>
          {(h.authMethod === "apiKey" || h.authMethod === "thirdParty" || h.authMethod === "local" || claudeProviderLabel(h)) && (
            <>
              <span className="k">{m.settings_page_auth()}</span>
              <span className="v"><AuthLabel h={h} /></span>
            </>
          )}
          {h.account && h.id !== "opencode" && (
            <>
              <span className="k">{m.settings_page_account()}</span>
              <span className="v">{h.account}</span>
            </>
          )}
          {h.org && (
            <>
              <span className="k">{m.settings_page_org()}</span>
              <span className="v">{h.org}</span>
            </>
          )}
          <span className="k">{m.settings_page_agent_models()}</span>
          <span className="v">
            {h.catalogPending
              ? m.onboarding_checking()
              : h.models.length > 0
              ? <ModelCount harness={h.id} models={h.models} />
              : noModels ? m.settings_no_models() : m.settings_none()}
          </span>
        </div>
        {acp ? (h.agentNote || !h.agentReady ? <p className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}>{h.agentNote ?? m.acp_setup_help()}</p> : null) : <RunnableNote
          note={h.agentNote}
          className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}
          disabled={remote}
          resolve={(command) => harnessSetupPath(h, commands, command) ?? settingsCommandPath(command)}
          onRun={(command, path) => setupRun.start(command, path, h.id)}
        />}
        {!h.installed && h.needsConnectionAdapter && <p className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}>{m.acp_adapter_help({ name: h.name })}</p>}
        {(replaceKey || showCodexKey || (remove && !acp)) && (
          <div className="mt-3 flex items-center gap-2">
            {showCodexKey && <Button size="small" onClick={() => openCodexKey({ id: h.id, name, icon: h.label?.icon }, h.authMethod !== "apiKey")} aria-haspopup="dialog">{h.authMethod === "apiKey" ? m.settings_replace_key() : m.onboarding_api_key()}</Button>}
            {replaceKey && <Button size="small" onClick={() => openAuth(h)} aria-haspopup="dialog">{m.settings_replace_key()}</Button>}
            {remove && !acp && <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>}
          </div>
        )}
      </RecordRow>
    );
  };

  const providerRow = (provider: OpenCodeProvider) => {
    const { key } = providerTile(provider);
    const kind = provider.kind === "oauth" ? m.add_agent_signed_in() : key ? keyKind(key) : m.add_agent_api_key();
    const installs = !opencode?.installed && !remote && opencode && setupCommands.data?.opencode;
    const models = opencode?.models.filter((model) => model.id.startsWith(`${provider.id}/`)) ?? [];
    const missing = Boolean(opencode?.installed && !opencode.catalogPending && models.length === 0);
    const lineCount = agentModelLines("opencode", models).length;
    const remove = () => confirmRemove(provider.name, () => api.removeOpenCodeProvider(provider.id));
    const detail = !opencode?.installed ? m.settings_needs_opencode()
      : opencode.catalogPending ? m.common_checking()
        : lineCount > 0 ? modelsAvailable(lineCount)
          : m.settings_no_models();
    return (
      <RecordRow
        key={provider.id}
        {...rowProps(`provider:${provider.id}`)}
        {...providerMark(provider)}
        name={provider.name}
        detail={`${kind} · ${detail}`}
        off={turnedOff.has(`opencode:${provider.id}`)}
        warn={missing}
        action={<>
          {installs && <Button size="small" onClick={() => openSetup(opencode)} aria-haspopup="dialog"><SquareTerminal size={14} />{m.harness_setup_install()}</Button>}
          {agentSwitch(`opencode:${provider.id}`, provider.name)}
        </>}
        logo={provider.logo ?? undefined}
        onRemove={remove}
        onSave={saver((changes) => api.updateAgent(`opencode:${provider.id}`, changes), providersOptions.queryKey)}
      >
        <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
          {provider.keyEnding && <><span className="k">{m.onboarding_api_key()}</span><span className="v">{m.settings_key_ending({ ending: provider.keyEnding })}</span></>}
          {opencode?.installed && (
            <>
              <span className="k">{m.settings_page_version()}</span>
              <span className="v">{m.settings_runs_on_opencode({ version: opencodeVersion(opencode) ?? "—" })}{opencode.managed && ` · ${m.settings_page_installed_by_openresearch()}`}</span>
            </>
          )}
          {models.length > 0 && <><span className="k">{m.settings_page_agent_models()}</span><span className="v"><ModelCount harness="opencode" models={models} /></span></>}
        </div>
        <div className="mt-3 flex items-center gap-2">
          {!remote && provider.kind === "key" && <Button size="small" onClick={() => openReplaceKey(provider)} aria-haspopup="dialog">{m.settings_replace_key()}</Button>}
          {!remote && provider.kind === "oauth" && missing && <Button size="small" onClick={() => void signInAgain(provider)} aria-haspopup="dialog">{m.harness_setup_login()}</Button>}
          <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
        </div>
      </RecordRow>
    );
  };

  const endpointRow = (connection: LocalModelConnection) => (
    <EndpointRow
      key={connection.id}
      {...rowProps(`endpoint:${connection.id}`)}
      connection={connection}
      harnessReady={opencode?.agentReady ?? false}
      availableModels={opencode?.models.map((model) => model.id) ?? []}
      checking={opencode?.catalogPending ?? false}
      unknown={Boolean(harnessesError)}
      disabled={remote}
      off={turnedOff.has(`opencode:${connection.id}`)}
      action={agentSwitch(`opencode:${connection.id}`, connection.name)}
      onSave={saver((changes) => api.updateAgent(`opencode:${connection.id}`, changes), endpointsOptions.queryKey)}
      onRemove={() => confirmRemove(connection.name, () => mutRemoveLocalModel.runAsHeadlessPromise(workspace, connection.id, {}))}
    />
  );

  const foundRow = (provider: FoundProvider) => {
    const key = `opencode:${provider.id}`;
    const look = foundProviderMark(provider);
    const models = opencode?.models.filter((model) => model.id.startsWith(`${provider.id}/`)) ?? [];
    const lineCount = agentModelLines("opencode", models).length;
    const has = (source: FoundProvider["sources"][number]) => provider.sources.includes(source);
    const where = has("config") ? m.settings_found_config()
      : has("auth") ? m.settings_found_signed_in()
        : m.settings_found_opencode();
    const count = opencode?.catalogPending ? m.common_checking()
      : lineCount > 0 ? modelsAvailable(lineCount) : m.settings_no_models();
    const file = provider.configPath && <code className="wrap-anywhere">{provider.configPath}</code>;
    const remove = provider.removable && !remote && !opencode?.catalogPending
      ? () => confirmRemove(look.name, () => api.removeFoundProvider(provider.id), m.settings_remove_found_description())
      : undefined;
    return (
      <RecordRow
        key={key}
        {...rowProps(key)}
        icon={look.icon}
        brand={look.brand}
        name={look.name}
        detail={`${where} · ${count}`}
        off={turnedOff.has(key)}
        warn={false}
        action={agentSwitch(key, look.name)}
        logo={provider.label?.logo}
        onRemove={remove}
        onSave={saveLabel(key, look.name, harnessesOptions.queryKey)}
      >
        <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
          {provider.baseUrl && <><span className="k">{m.local_models_address()}</span><span className="v wrap-anywhere">{provider.baseUrl}</span></>}
          {provider.env?.length ? (
            <>
              <span className="k">{m.onboarding_api_key()}</span>
              <span className="v">{provider.env.join(", ")}</span>
            </>
          ) : null}
          {file && <><span className="k">{m.settings_found_config_file()}</span><span className="v">{file}</span></>}
          {models.length > 0 && <><span className="k">{m.settings_page_agent_models()}</span><span className="v"><ModelCount harness="opencode" models={models} /></span></>}
        </div>
        {!provider.removable && provider.configPath && <p className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}>{m.settings_found_config_note({ path: ltr(provider.configPath) })}</p>}
        {remove && (
          <div className="mt-3 flex items-center gap-2">
            <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
          </div>
        )}
      </RecordRow>
    );
  };

  const addButton = <Button onClick={() => openAdd()} disabled={!harnesses} aria-haspopup="dialog"><Plus size={14} />{m.harness_add()}</Button>;
  const anyAdded = rows.length > 0 || records.length > 0 || Boolean(endpoints.data?.length) || found.length > 0;
  const otherProviders = (
    <span aria-hidden="true" className="flex shrink-0">
      {(["deepseek", "kimi", "grok"] as const).map((brand) => (
        <span key={brand} className="-ms-2 grid size-6 place-items-center rounded-full border border-border bg-background first:ms-0">
          <BrandMark brand={brand} size={14} />
        </span>
      ))}
    </span>
  );
  const list = onboarding ? (
    <>
      <h3 className={cn(SECTION_CLASS_NAME, "mt-0")}>{m.onboarding_installed()}</h3>
      {/* Shown as on while OpenCode installs: onboarding waits for it before a first chat that needs it. */}
      <FreeModelsRow expandable={false} models={freeModels} locked={freeModelsLocked} install={offersFreeModels || onboarding.freeModels.installing ? undefined : onboarding.freeModels} onChange={() => load()} />
      {rows.map(harnessRow)}
      {records.filter((provider) => listed(provider.id)).map(providerRow)}
      {found.filter((provider) => listed(provider.id)).map(foundRow)}
      {endpoints.data?.filter((connection) => listed(connection.id)).map(endpointRow)}
      <h3 className={cn(SECTION_CLASS_NAME, "mt-8")}>{anyAdded ? m.onboarding_sign_in_more_accounts() : m.onboarding_sign_in_ai_provider()}</h3>
      <ChoiceGrid featured columns={3} choices={RECOMMENDED_TILES.map((tile) => ({ key: tile.id, name: tile.name, blurb: tile.blurb?.(), mark: <TileMark tile={tile} size={24} />, select: () => openAdd(tile.id) }))} />
      <div className="mt-2">
        <ChoiceGrid columns={2} choices={[
          { key: "endpoint", name: m.local_models_custom_endpoint(), blurb: m.add_agent_endpoint_blurb(), mark: <Link2 size={24} className="shrink-0" aria-hidden="true" />, select: () => openAdd("endpoint") },
          { key: "other", name: m.add_agent_other_providers(), blurb: m.onboarding_other_providers_blurb(), mark: otherProviders, select: () => openAdd() },
        ]} />
      </div>
    </>
  ) : empty && definitions.data && !definitions.isError ? (
    <p className="text-sm text-subtext">{m.harness_none_added()}</p>
  ) : (
    <div className="mt-5">
      {offersFreeModels && <FreeModelsRow models={freeModels} locked={freeModelsLocked} onChange={() => load()} />}
      {rows.map(harnessRow)}
      {records.filter((provider) => listed(provider.id)).map(providerRow)}
      {found.filter((provider) => listed(provider.id)).map(foundRow)}
      {endpoints.data?.filter((connection) => listed(connection.id)).map(endpointRow)}
    </div>
  );

  const catalogError = !harnesses && harnessesError;
  const retry = catalogError || (onboarding && (refresh.isPending || refresh.error));
  const refreshLabel = retry ? m.app_retry() : onboarding ? null : m.settings_page_refresh();

  return (
    <>
      {catalogError && !refresh.error && <p role="alert" className="text-sm text-accent-red">{catalogError.message}</p>}
      <div className="my-3 flex flex-wrap items-start gap-2 empty:hidden">
        {!onboarding && addButton}
        <RefreshAgents refresh={refresh} label={refreshLabel} />
      </div>
      {definitions.isError && <p role="alert" className="text-sm text-accent-red">{m.acp_definitions_load_failed()} <Button variant="ghost" onClick={() => void definitions.refetch()}>{m.app_retry()}</Button></p>}
      {harnesses ? list : !catalogError && (
        <LoadingRow><Spinner /> {m.settings_page_detecting_harnesses()}</LoadingRow>
      )}
      {setupRun.run && <CommandRunTerminal run={setupRun.run} onComplete={() => load(true)} onClose={setupRun.clear} />}
    </>
  );
}
