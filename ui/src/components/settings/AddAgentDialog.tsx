import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/mutations/settings";
import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, ChevronDown, CircleCheck, CreditCard, KeyRound, Search } from "lucide-react";
import { harnessModelLabel, tidyModelName, type AcpDefinition, type AgentIcon, type HarnessId, type HarnessModel, type OpenCodeAnswer, type OpenCodeFormField, type OpenCodeSignIn } from "@/api/api";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { fmtNumber } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { agentModelLines, modelsAvailable } from "@/utils/chat/modelSelection";
import { AgentIconButton, BRAND_ICON } from "./AgentIcon";
import { HarnessLogo, logoMark, ModelMark } from "./HarnessLogo";
import { HarnessSetup } from "./HarnessSetupDialog";
import { EndpointMark, LocalModelGuide, useLocalModelForm } from "./LocalModelSetup";
import { renderNote } from "@/components/chat/agentNote";
import { RefreshAgents, useAgentRefresh } from "./RefreshAgents";
import { Button, DialogActions, DialogActionsSlot, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, Input, Spinner, Switch } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { sortHarnesses, opencodeVersion, opencodeMajor } from "@/utils/harnesses";
import { type KeySignIn, type OAuthSignIn, type SignIn, type AgentTile, CODEX_KEY, CODEX, LABS, OPENROUTER, MORE_PROVIDERS, RECOMMENDED_TILES, NATIVE_LOGOS, providerIds, providerTile, keyKind } from "@/utils/agentProviders";
import { errorText } from "@/utils/errorText";
import { KeyField, SignedIn, MethodList, askedFields, SignInQuestions, OAuthPanel, AgentSignIn } from "./AgentSignInPanels";
import { TileMark, type Choice, ChoiceGrid } from "./AgentTiles";
import { useDatacenterWarning } from "./ClaudeDatacenterWarning";
import { StepBar } from "./StepBar";

function freeName(base: string, taken: string[]) {
  const names = new Set(taken.map((name) => name.toLowerCase()));
  let name = base;
  for (let n = 2; names.has(name.toLowerCase()); n++) name = `${base} ${n}`;
  return name;
}

type Step = "provider" | "signin" | "name";
const STEPS: Step[] = ["provider", "signin", "name"];

type Saved =
  | { kind: "profile"; id: string; name: string }
  | { kind: "own"; name: string }
  | { kind: "provider"; id: string; name: string; replaced?: boolean }
  | { kind: "endpoint"; id: string; model: string; name: string; replaced: boolean };

export type EnvAgentSeed = { provider: string; envKey: string; projectId?: string };

export type AddedAgent = { harness: HarnessId; profile?: string; provider?: string; name?: string };

export function AddAgentDialog({ remote, host, tile: opening, fromEnv, hideRecommended = false, confirm, cancel, isDisabled, onCustomAcp, onEditAcp, onAdding }: DialogContentProps<AddedAgent> & {
  remote: boolean;
  tile?: string;
  fromEnv?: EnvAgentSeed;
  hideRecommended?: boolean;
  host?: string;
  onCustomAcp: () => void;
  onEditAcp: (definition: AcpDefinition) => void;
  onAdding?: (key: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { getHarnessesQuery, getHarnessSetupCommandsQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, getUiStateQuery, listAcpHarnessesQuery, listAcpPresetsQuery, refreshHarness } = workspace.queries;
  const { workspaceKey, call } = workspace;
  const { showCustomDialog } = workspace.dialogs;

  const seedTile = fromEnv ? providerTile({ id: fromEnv.provider, name: fromEnv.provider }).tile : null;
  const seedMethod: KeySignIn | null = fromEnv && seedTile ? { kind: "key", id: fromEnv.provider, platform: seedTile.name } : null;

  const harnessQuery = useQuery(getHarnessesQuery());
  const definitions = useQuery(listAcpHarnessesQuery());
  const presets = useQuery(listAcpPresetsQuery());
  const setupCommands = useQuery(getHarnessSetupCommandsQuery());
  const providers = useQuery(getOpenCodeProvidersQuery());
  const endpoints = useQuery(getLocalModelsQuery());
  const uiState = useQuery(getUiStateQuery());
  const [step, setStep] = useState<Step>(fromEnv ? "signin" : "provider");
  const [tile, setTile] = useState<AgentTile | null>(seedTile);
  const [method, setMethod] = useState<SignIn | null>(seedMethod);
  const [key, setKey] = useState("");
  const [saved, setSaved] = useState<Saved | null>(null);
  const [signedIn, setSignedIn] = useState(false);
  const [held, setHeld] = useState(Boolean(fromEnv));
  const [runner, setRunner] = useState<"codex" | "opencode" | null>(null);
  const [oauth, setOauth] = useState<(OpenCodeSignIn & { replaced: boolean }) | null>(null);
  const [questions, setQuestions] = useState<{ signIn: OAuthSignIn; from: AgentTile; fields: OpenCodeFormField[] } | null>(null);
  const [answers, setAnswers] = useState<Partial<Record<string, OpenCodeAnswer>>>({});
  const [name, setName] = useState("");
  const [icon, setIcon] = useState<AgentIcon | null>(null);
  const [pinnedLogo, setPinnedLogo] = useState<string | null>(null);
  const [hideFreeModels, setHideFreeModels] = useState(true);
  const [checking, setChecking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [localFound, setLocalFound] = useState(false);
  const warnFirst = useDatacenterWarning(host);
  const endpoint = useLocalModelForm(isDisabled);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [actions, setActions] = useState<HTMLDivElement | null>(null);
  const formId = useId();
  const moreId = useId();
  const harnesses = sortHarnesses(harnessQuery.data ?? []);
  const opencode = harnesses.find((h) => h.id === "opencode");
  const acpAvailable = definitions.data !== undefined && !definitions.isError;
  const disabled = busy || isDisabled;

  const opencodeReady = opencodeMajor(opencode) >= 2;
  const integrations = useQuery({
    queryKey: workspaceKey("getOpenCodeIntegrations", opencode?.version),
    queryFn: ({ signal }) => call("opencode.integrations", null, null, signal),
    enabled: opencodeReady && (expanded || method?.kind === "opencode" || method?.kind === "oauth"),
    staleTime: 60_000,
  });
  const listing = tile?.methods.find((signIn) => signIn.kind === "opencode");
  const entry = listing && integrations.data?.find((item) => item.id === listing.id);
  const ways: (OAuthSignIn | KeySignIn)[] = entry && tile ? [
    ...entry.methods.flatMap((item): OAuthSignIn[] => item.type === "oauth" && item.id != null && item.label != null && !item.label.endsWith("(legacy)") ? [{ kind: "oauth", integration: entry.id, method: item.id, label: item.label }] : []),
    ...entry.methods.flatMap((item): KeySignIn[] => item.type === "key" ? [{ kind: "key", id: entry.id, platform: tile.name, keyUrl: listing.keyUrl }] : []),
  ] : [];

  const harnessFor = (signIn: SignIn) =>
    signIn.kind === "agent" || signIn.kind === "profile" || (signIn.kind === "key" && signIn.harness) ? harnesses.find((h) => h.id === signIn.harness && !h.profile)
      : signIn.kind === "native" ? harnesses.find((h) => h.logo === signIn.logo)
        : undefined;
  const offered = (candidate: AgentTile): AgentTile | null => {
    const methods = candidate.methods.filter((signIn) => !(signIn.kind === "agent" || signIn.kind === "profile" || signIn.kind === "native" || (signIn.kind === "key" && signIn.harness)) || harnessFor(signIn));
    return methods.length ? { ...candidate, methods } : null;
  };
  const shelf: AgentTile[] = (presets.data ?? []).flatMap((preset) => {
    const harness = harnesses.find((h) => h.setupUrl === preset.setupUrl);
    if (!harness || (harness.logo && NATIVE_LOGOS.has(harness.logo))) return [];
    return [{ id: harness.id, name: preset.name, mark: { harness: harness.id, logo: harness.logo }, methods: [{ kind: "agent", harness: harness.id }] }];
  });
  const endpointTile: AgentTile = {
    id: "endpoint", name: m.local_models_custom_endpoint(), mark: { icon: "endpoint" }, blurb: m.add_agent_endpoint_blurb, methods: [{ kind: "endpoint" }],
  };
  const localTile: AgentTile = {
    id: "local", name: m.local_models_guide_name(), mark: { icon: "local" }, blurb: m.local_models_guide_blurb, methods: [{ kind: "endpoint", guide: true }],
  };
  const customAcp: AgentTile = { id: "custom-acp", name: m.harness_custom_acp(), mark: { icon: "custom" }, methods: [] };

  const runsInCodex = method?.kind === "key" && !method.harness && method.id === CODEX_KEY.id && Boolean(harnessFor(CODEX_KEY));
  const running: SignIn | null = runsInCodex && runner === "codex" ? CODEX_KEY : method;
  const methodHarness = running ? harnessFor(running) : undefined;
  const recheck = useAgentRefresh(methodHarness?.id ?? "opencode", step);
  const workingAtStart = useRef(new Map<string, boolean>());
  if (methodHarness && !workingAtStart.current.has(methodHarness.id)) workingAtStart.current.set(methodHarness.id, methodHarness.agentReady && !methodHarness.authCheckFailed);
  const adding = saved?.kind === "profile" ? saved.id
    : saved?.kind === "own" ? methodHarness?.id ?? null
    : saved && !saved.replaced ? `opencode:${saved.id}`
    : (method?.kind === "agent" || method?.kind === "native") && methodHarness && !workingAtStart.current.get(methodHarness.id) ? methodHarness.id : null;
  const onAddingRef = useRef(onAdding);
  onAddingRef.current = onAdding;
  useEffect(() => { onAddingRef.current?.(adding); }, [adding]);
  useEffect(() => () => { onAddingRef.current?.(null); }, []);
  const backedByOpenCode = (running?.kind === "key" && !running.harness) || method?.kind === "oauth" || method?.kind === "opencode" || method?.kind === "endpoint";
  const profileEntry = saved?.kind === "profile" ? harnesses.find((h) => h.profile?.id === saved.id) : undefined;
  const agentEntry = saved?.kind === "profile" ? profileEntry : methodHarness;
  const modelsReady = !checking && (backedByOpenCode ? opencodeReady && !opencode?.catalogPending : Boolean(agentEntry?.agentReady));
  const takenNames = (except?: string) => [
    ...harnesses.flatMap((h) => h.profile ? [h.profile.name] : (h.id === "claude-code" || h.id === "codex") && (h.agentReady || h.authenticated || h.catalogPending) ? [h.label?.name ?? h.name] : []),
    ...(providers.data ?? []).filter((provider) => provider.id !== except).map((provider) => provider.name),
    ...(endpoints.data ?? []).filter((connection) => connection.id !== except).map((connection) => connection.name),
  ];

  useEffect(() => {
    const target = bodyRef.current?.querySelector<HTMLElement>("input:not([type=hidden]), [data-autofocus]") ?? bodyRef.current;
    target?.focus();
  }, [step, method, ways.length, held]);

  const backedByOpenCodeRef = useRef(backedByOpenCode);
  backedByOpenCodeRef.current = backedByOpenCode;
  useLayoutEffect(() => {
    if (step !== "name" || !backedByOpenCodeRef.current || !opencodeReady) return undefined;
    let current = true;
    setChecking(true);
    void refreshHarness("opencode").catch(() => {}).finally(() => { if (current) setChecking(false); });
    return () => { current = false; };
  }, [step, opencodeReady, refreshHarness]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try { await action(); }
    catch (cause) {
      setError(errorText(cause));
    }
    finally { setBusy(false); }
  };

  const addProfile = async (harness: "claude-code" | "codex", fallbackName: string) => {
    const agentName = harnesses.find((h) => h.id === harness && !h.profile)?.name ?? fallbackName;
    const profileName = freeName(agentName, takenNames());
    const { id } = await call("agentProfiles.create", null, { harness, name: profileName });
    setSaved({ kind: "profile", id, name: profileName });
    setName(profileName);
    return id;
  };
  const createProfile = (signIn: Extract<SignIn, { kind: "profile" }>, from: AgentTile) => run(async () => { await addProfile(signIn.harness, from.name); });
  const startOAuth = (signIn: OAuthSignIn, from: AgentTile, answer?: Record<string, OpenCodeAnswer>) => run(async () => {
    const known = integrations.data ?? await call("opencode.integrations", null, null);
    const target = known.find((item) => item.id === signIn.integration);
    const found = target?.methods.find((item) => item.type === "oauth" && (!signIn.method || item.id === signIn.method));
    const methodId = signIn.method ?? (found?.type === "oauth" ? found.id : undefined);
    if (!methodId) throw new Error(m.add_agent_oauth_unavailable({ name: from.name }));
    const fields = found?.type === "oauth" ? found.form : undefined;
    if (fields?.length && !answer) {
      setAnswers(Object.fromEntries(fields.flatMap((field) => field.default === undefined ? [] : [[field.key, field.default]])));
      setQuestions({ signIn, from, fields });
      return;
    }
    const recordName = freeName(from.name, takenNames(signIn.integration));
    setOauth({ ...await call("opencode.signIn.start", null, { integration: signIn.integration, method: methodId, name: recordName, ...(answer ? { answer } : {}) }), replaced: Boolean(target?.connected) });
    setName(recordName);
  });
  const begin = (signIn: SignIn | null, from: AgentTile, canSignIn = opencodeReady) => {
    if (signIn?.kind === "profile") {
      const own = harnesses.find((h) => h.id === signIn.harness && !h.profile);
      const ownSignIn = own && !own.authenticated && (!own.installed || own.id !== "claude-code" || own.loginEligible);
      const start = ownSignIn
        ? () => {
          const name = own.label?.name ?? own.name;
          setSaved({ kind: "own", name });
          setName(name);
        }
        : () => createProfile(signIn, from);
      if (signIn.harness === "claude-code") void warnFirst(start, () => leave("provider"));
      else start();
    }
    if (signIn?.kind === "oauth" && canSignIn) void startOAuth(signIn, from);
  };
  const choose = (signIn: SignIn | null, from = tile) => {
    setMethod(signIn);
    setLocalFound(false);
    setKey("");
    setSignedIn(false);
    setHeld(false);
    setRunner(null);
    setOauth(null);
    setQuestions(null);
    setError(null);
    if (from) begin(signIn, from);
  };
  const pick = (next: AgentTile) => {
    if (next.id === "custom-acp") { cancel(); onCustomAcp(); return; }
    setTile(next);
    choose(next.methods.length === 1 ? next.methods[0] : null, next);
    setStep("signin");
  };
  const opened = useRef(false);
  const openTile = useRef(() => {});
  openTile.current = () => {
    const start = opening && [...RECOMMENDED_TILES, endpointTile].find((candidate) => candidate.id === opening);
    const shown = start && offered(start);
    if (opened.current || !shown) return;
    opened.current = true;
    if (step === "provider") pick(shown);
  };
  useEffect(() => { openTile.current(); }, [harnessQuery.data]);
  const chooseOnlyWay = useRef(() => {});
  chooseOnlyWay.current = () => {
    if (method?.kind === "opencode" && ways.length === 1) choose(ways[0]);
  };
  useLayoutEffect(() => { chooseOnlyWay.current(); }, [method, ways.length]);
  const discard = async () => {
    if (oauth && !signedIn) await call("opencode.signIn.cancel", { attempt: oauth.attempt }, null).catch(() => {});
    if (saved?.kind === "profile") await call("agentProfiles.delete", { id: saved.id }, null);
    if (saved?.kind === "provider" && !saved.replaced) await call("opencode.providers.remove", { id: saved.id }, null);
    if (saved?.kind === "endpoint" && !saved.replaced) await call("localModels.remove", { id: saved.id }, { model: saved.model });
    setSaved(null);
    setOauth(null);
    setIcon(null);
    setPinnedLogo(null);
  };
  const discards = (target: Step | "choices" | "close") => target !== "name" && target !== "signin";
  const go = async (target: Step | "choices" | "close") => {
    setError(null);
    if (discards(target)) await discard();
    if (target === "close" || (target === "provider" && opening)) { cancel(); return; }
    if (target === "choices") { choose(listing ?? null); return; }
    if (target === "provider") { setTile(null); choose(null); }
    setHeld(false);
    setStep(target);
  };
  const leave = (target: Step | "choices" | "close") => {
    if (fromEnv || !signedIn || !saved || !discards(target)) { go(target).catch((cause: unknown) => setError(errorText(cause))); return; }
    showCustomDialog({ component: DiscardDialog, props: { trigger: target === "close" ? "close" : "back" }, onConfirm: () => go(target), onCancel: "close" });
  };
  const back = () => {
    if (step === "signin" && method?.kind === "endpoint" && endpoint.back()) return;
    if (step === "name") leave("signin");
    else if (held) { setHeld(false); setRunner(null); }
    else if (method && method.kind !== "opencode" && (listing ? ways : tile?.methods ?? []).length > 1) leave("choices");
    else leave("provider");
  };

  const saveKey = (signIn: KeySignIn) => run(async () => {
    if (!signIn.harness && saved?.kind === "profile") {
      await call("agentProfiles.delete", { id: saved.id }, null);
      setSaved(null);
    }
    const envSource = fromEnv && { envKey: fromEnv.envKey, projectId: fromEnv.projectId };
    if (signIn.harness) {
      const id = saved?.kind === "profile" ? saved.id : await addProfile(signIn.harness, tile?.name ?? signIn.platform);
      await (envSource ? call("agentProfiles.setKeyFromEnv", { id }, envSource) : call("agentProfiles.setKey", { id }, { apiKey: key.trim() }));
    } else if (saved?.kind === "provider") await call("opencode.providers.replaceKey", { id: saved.id }, { apiKey: key.trim() });
    else {
      const recordName = freeName(tile?.name ?? signIn.platform, takenNames());
      const { id } = await (envSource
        ? call("opencode.providers.addFromEnv", null, { provider: signIn.id, ...envSource, name: recordName })
        : call("opencode.providers.add", null, { provider: signIn.id, apiKey: key.trim(), name: recordName }));
      setSaved({ kind: "provider", id, name: recordName });
      setName(recordName);
    }
    setSignedIn(true);
    setHeld(false);
    setStep("name");
  });
  const connectEndpoint = () => run(async () => {
    const { request } = endpoint;
    if (!request) return;
    const { model, created } = await call("localModels.connect", null, request);
    const id = model.slice(0, model.indexOf("/"));
    const previous = saved?.kind === "endpoint" ? saved : null;
    const same = previous?.id === id && previous.model === request.model;
    if (previous && !same && !previous.replaced) await call("localModels.remove", { id: previous.id }, { model: previous.model });
    const connectionName = endpoints.data?.find((connection) => connection.id === id)?.name ?? request.name;
    const recordName = previous?.id === id ? name : freeName(connectionName, takenNames(id));
    setSaved({ kind: "endpoint", id, model: request.model, name: connectionName, replaced: previous && same ? previous.replaced : !created });
    setName(recordName);
    setSignedIn(true);
    setStep("name");
  });
  const finish = () => run(async () => {
    const trimmed = name.trim();
    if (saved && (trimmed !== saved.name || icon || pinnedLogo)) {
      const changes = { ...(trimmed !== saved.name ? { name: trimmed } : {}), ...(icon ? { icon } : {}), ...(pinnedLogo ? { logo: pinnedLogo } : {}) };
      await call("agents.edit", { key: saved.kind === "profile" ? saved.id : saved.kind === "own" ? methodHarness?.id ?? "" : `opencode:${saved.id}` }, changes);
    }
    const hiddenAgents = uiState.data?.hiddenAgents ?? [];
    const turnedOn = method?.kind === "agent" || method?.kind === "native" || saved?.kind === "own" ? methodHarness?.id : undefined;
    if (turnedOn && hiddenAgents.includes(turnedOn)) mutUpdateUiState.run(workspace, { hiddenAgents: hiddenAgents.filter((id) => id !== turnedOn) });
    if (tile?.id === "opencode-go" && uiState.data?.opencodeFreeModels && hideFreeModels)
      mutUpdateUiState.runWithOptions(workspace, { opencodeFreeModels: false }, { onSuccessData: () => void refreshHarness("opencode").catch(() => {}) });
    confirm(saved?.kind === "profile" && methodHarness ? { harness: methodHarness.id, profile: saved.id, name: trimmed }
      : backedByOpenCode ? { harness: "opencode", ...(saved && saved.kind !== "own" ? { provider: saved.id } : {}), name: trimmed }
        : { harness: methodHarness?.id ?? "opencode", name: trimmed });
  });

  const search = query.trim().toLowerCase();
  const recommended = RECOMMENDED_TILES.flatMap((candidate) => offered(candidate) ?? []);
  const labs = LABS.flatMap((candidate) => offered(candidate) ?? []);
  const routes = [OPENROUTER, localTile, endpointTile];
  const matches = (candidate: AgentTile) => [
    candidate.id,
    candidate.name,
    ...candidate.methods.flatMap((signIn) => signIn.kind === "key" ? [signIn.platform] : []),
    ...providerIds(candidate).flatMap((id) => [id, integrations.data?.find((item) => item.id === id)?.name ?? ""]),
  ].some((term) => term.toLowerCase().includes(search));
  const known = [...recommended, ...labs, ...routes, ...MORE_PROVIDERS];
  const later = (candidate: AgentTile) => Number(!candidate.name.toLowerCase().startsWith(search));
  const providerMatches = search ? [
    ...known.filter(matches),
    ...(integrations.data ?? [])
      .filter((item) => !known.some((candidate) => providerIds(candidate).includes(item.id)))
      .map((item) => providerTile(item).tile)
      .filter(matches)
      .sort((a, b) => later(a) - later(b) || a.name.localeCompare(b.name)),
  ] : MORE_PROVIDERS;
  const agentMatches = [...shelf, customAcp].filter(matches);
  const choice = (candidate: AgentTile, featured = false): Choice => ({
    key: candidate.id,
    name: candidate.name,
    blurb: featured || candidate.methods.length === 1 ? candidate.blurb?.() : undefined,
    mark: <TileMark tile={candidate} size={24} />,
    unavailable: (candidate.id === "custom-acp" || candidate.id.startsWith("acp:")) && !acpAvailable,
    select: () => pick(candidate),
  });

  const recordless = method !== null && (method.kind === "agent" || method.kind === "native");
  const stepLabels = [
    m.add_agent_step_provider(),
    tile?.methods[0]?.kind === "endpoint" ? m.add_agent_step_endpoint() : m.add_agent_step_sign_in(),
    recordless ? m.add_agent_step_models() : m.add_agent_step_name(),
  ];
  const logo = (size: number) => tile?.id === "endpoint" || (tile?.id === "local" && localFound) ? <EndpointMark server={endpoint.server} size={size} /> : tile && <TileMark tile={tile} size={size} />;

  const opencodeGate = (): ReactNode => {
    if (opencodeReady || (fromEnv && !harnessQuery.data)) return null;
    const commands = setupCommands.data?.opencode;
    if (remote || !opencode || !commands) return <p className="m-0 text-sm text-subtext">{m.settings_needs_opencode()}</p>;
    const ready = () => { if (tile && !fromEnv) begin(method, tile, true); };
    return <HarnessSetup key="opencode-install" harness={opencode} commands={commands} action="install" disabled={isDisabled} onReady={ready} />;
  };

  const harnessGate = (): ReactNode => {
    const commands = methodHarness && setupCommands.data?.[methodHarness.id];
    if (!methodHarness || (methodHarness.installed && !methodHarness.installBroken && methodHarness.authState !== "unsupported")) return null;
    if (remote || !commands) return <AgentSignIn harness={methodHarness} remote={remote} disabled={isDisabled} onReady={() => {}} onEdit={() => {}} />;
    return <HarnessSetup key={`${methodHarness.id}-install`} harness={methodHarness} commands={commands} disabled={isDisabled} installOnly onReady={() => {}} />;
  };

  const gate = step !== "signin" || (runsInCodex && !runner) ? null : backedByOpenCode ? opencodeGate() : method?.kind === "key" ? harnessGate() : null;
  const gated = Boolean(gate);
  const picking = step === "signin" && held && runsInCodex && !gate;
  const envSaving = Boolean(fromEnv) && step === "signin" && !gate && !picking;
  const loaded = !fromEnv || Boolean(harnessQuery.data && providers.data && endpoints.data);
  const loadFailed = loaded ? undefined : [harnessQuery, providers, endpoints].find((query) => query.isError && !query.data);
  const shownError = error ?? loadFailed?.error.message ?? null;
  const resumeSave = useRef(() => {});
  resumeSave.current = () => {
    if (held && (runner || !runsInCodex) && loaded && !gated && !signedIn && !busy && running?.kind === "key") void saveKey(running);
  };
  useEffect(() => { resumeSave.current(); }, [runner, gated, loaded]);
  const pickRunner = (next: "codex" | "opencode") => {
    if (next === runner) resumeSave.current();
    else setRunner(next);
  };
  const title = step === "provider" || !tile ? m.harness_add()
    : step === "name" || envSaving ? (recordless ? m.add_agent_models_title({ name: tile.name }) : m.add_agent_name_title())
      : tile.id === "local" ? m.local_models_guide_title()
      : tile.id === "endpoint" ? m.local_models_add()
        : m.add_agent_sign_in_title({ name: tile.name });
  let body: ReactNode;
  let primary: ReactNode = null;
  let retry: (() => void) | null = null;
  if (step === "provider" || !tile) {
    body = <>
      {(definitions.isError || presets.isError) && (
        <p role="alert" className="mt-0 mb-4 text-sm text-subtext">
          {m.acp_definitions_load_failed()}{" "}
          <Button variant="ghost" onClick={() => { void definitions.refetch(); void presets.refetch(); }}>{m.app_retry()}</Button>
        </p>
      )}
      {!hideRecommended && <>
        <h3 className="mt-0 mb-2 text-sm font-medium text-subtext">{m.add_agent_recommended()}</h3>
        <ChoiceGrid choices={recommended.map((candidate) => choice(candidate, true))} columns={3} featured />
      </>}
      <h3 className={cn("mb-2 text-sm font-medium text-subtext", hideRecommended ? "mt-0" : "mt-5")}>{m.add_agent_other_providers()}</h3>
      <ChoiceGrid choices={labs.map((candidate) => choice(candidate))} columns={4} />
      <div className="mt-2"><ChoiceGrid choices={routes.map((candidate) => choice(candidate))} columns={3} /></div>
      <h3 className="mt-5 mb-0">
        <button
          type="button"
          aria-expanded={expanded}
          aria-controls={moreId}
          onClick={() => setExpanded((open) => !open)}
          className="flex w-full items-center gap-2 rounded-md py-1 text-start text-sm font-medium text-subtext outline-none hover:text-text focus-visible:outline-2 focus-visible:outline-focus"
        >
          <ChevronDown size={14} className={cn("transition-transform", !expanded && "-rotate-90")} aria-hidden="true" />
          {m.add_agent_more()}
        </button>
      </h3>
      <div id={moreId} hidden={!expanded} className="mt-2">
        {expanded && <>
          <SearchField label={m.add_agent_search()} value={query} onChange={setQuery} />
          <div className="grid gap-4">
            {providerMatches.length > 0 && <div>
              <h4 className="mt-0 mb-2 text-xs font-medium text-subtext">{m.add_agent_more_providers()}</h4>
              <ChoiceGrid choices={providerMatches.map((candidate) => choice(candidate))} columns={3} />
            </div>}
            {search && integrations.isLoading && (
              <p role="status" className="m-0 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.add_agent_providers_loading()}</p>
            )}
            {search && integrations.isError && !integrations.data && (
              <p role="alert" className="m-0 text-sm text-subtext">
                {m.add_agent_providers_failed()}{" "}
                <Button variant="ghost" onClick={() => void integrations.refetch()}>{m.app_retry()}</Button>
              </p>
            )}
            {agentMatches.length > 0 && <div>
              <h4 className="mt-0 mb-2 text-xs font-medium text-subtext">{m.add_agent_more_agents()}</h4>
              <ChoiceGrid choices={agentMatches.map((candidate) => choice(candidate))} columns={3} />
            </div>}
            {!providerMatches.length && !agentMatches.length && !integrations.isLoading && (
              <p role="status" className="m-0 text-sm text-subtext">{m.add_agent_no_matches({ query: query.trim() })}</p>
            )}
          </div>
        </>}
      </div>
    </>;
  } else if (step === "signin" && !method) {
    const versusAgent = tile.methods.some((signIn) => signIn.kind === "native") && tile.methods.filter((signIn) => signIn.kind === "key" || signIn.kind === "oauth").length === 1;
    body = <MethodList methods={tile.methods.map((signIn) => {
      const harness = harnessFor(signIn);
      return signIn.kind === "key" && versusAgent ? { label: m.add_agent_opencode_recommended(), detail: signIn.plan ?? m.add_agent_key_with({ platform: signIn.platform }), mark: <HarnessLogo harness="opencode" size={20} />, select: () => choose(signIn) }
        : signIn.kind === "key" ? { label: keyKind(signIn), detail: signIn.plan ?? m.add_agent_api_key_detail({ platform: signIn.platform }), mark: signIn.plan ? <CreditCard size={20} /> : <KeyRound size={20} />, select: () => choose(signIn) }
        : signIn.kind === "native" ? { label: harness?.name ?? "", detail: signIn.key ? m.add_agent_native_key_detail({ lab: tile.name }) : m.add_agent_native_detail({ lab: tile.name }), mark: harness && <HarnessLogo harness={harness.id} logo={harness.logo} size={20} />, select: () => choose(signIn) }
          : (signIn.kind === "agent" || signIn.kind === "oauth" || signIn.kind === "profile") && signIn.plan ? { label: m.add_agent_subscription(), detail: signIn.kind === "agent" && signIn.via ? m.add_agent_subscription_in({ plan: signIn.plan, agent: signIn.via }) : signIn.plan, mark: <CreditCard size={20} />, select: () => choose(signIn) }
            : { label: harness?.name ?? "", detail: "", mark: null, select: () => choose(signIn) };
    })} disabled={disabled} />;
  } else if (picking) {
    const codex = harnessFor(CODEX_KEY);
    body = <>
      <p className="mt-0 mb-3 text-sm text-subtext">{m.add_agent_key_runner()}</p>
      <MethodList methods={[
      { label: codex?.name ?? CODEX.name, detail: m.add_agent_native_detail({ lab: tile.name }), mark: <HarnessLogo harness="codex" size={20} />, select: () => pickRunner("codex") },
      { label: opencode?.name ?? "OpenCode", detail: m.add_agent_opencode_detail({ lab: tile.name }), mark: <HarnessLogo harness="opencode" size={20} />, select: () => pickRunner("opencode") },
      ]} disabled={disabled} />
    </>;
  } else if (gate) {
    body = gate;
  } else if (step === "signin" && method?.kind === "opencode") {
    body = integrations.isError && !integrations.data ? (
      <p role="alert" className="m-0 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-accent-red">
        {integrations.error.message}
        <Button size="small" onClick={() => void integrations.refetch()} disabled={disabled}>{m.app_retry()}</Button>
      </p>
    ) : ways.length > 1 ? (
      <MethodList methods={ways.map((way) => way.kind === "oauth"
        ? { label: way.label ?? "", detail: "", mark: <CreditCard size={20} />, select: () => choose(way) }
        : { label: m.add_agent_api_key(), detail: m.add_agent_api_key_detail({ platform: way.platform }), mark: <KeyRound size={20} />, select: () => choose(way) })} disabled={disabled} />
    ) : (
      <p role="status" className="m-0 flex items-center gap-2 text-sm text-subtext">
        {!integrations.data || ways.length ? <><Spinner />{m.harness_setup_signin_starting()}</> : m.add_agent_provider_missing({ name: tile.name })}
      </p>
    );
  } else if (envSaving) {
    body = !shownError ? (
      <p role="status" className="m-0 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.add_agent_models_loading()}</p>
    ) : null;
    retry = error && running?.kind === "key" ? () => void saveKey(running) : null;
  } else if (step === "signin" && method?.kind === "key") {
    body = <form id={formId} className="flex flex-col gap-4" onSubmit={(event) => {
      event.preventDefault();
      if (disabled) return;
      if (key.trim() && runsInCodex && !signedIn) setHeld(true);
      else if (key.trim() && running?.kind === "key") void saveKey(running);
      else if (signedIn) setStep("name");
    }}>
      {signedIn && <SignedIn />}
      <KeyField method={method} name={tile.name} value={key} disabled={disabled} onChange={setKey} />
    </form>;
    primary = <Button type="submit" form={formId} variant="primary" disabled={(!key.trim() && !signedIn) || disabled}>{busy && <Spinner />}{m.onboarding_continue()}</Button>;
  } else if (step === "signin" && method?.kind === "oauth" && questions && !oauth) {
    const shown = askedFields(questions.fields, answers);
    const answered = Object.fromEntries(shown.flatMap((field) => {
      const answer = answers[field.key];
      return answer === undefined || answer === "" ? [] : [[field.key, answer]];
    }));
    body = <SignInQuestions formId={formId} fields={shown} answers={answers} disabled={disabled}
      onAnswer={(key, value) => setAnswers((current) => ({ ...current, [key]: value }))}
      onSubmit={() => void startOAuth(questions.signIn, questions.from, answered)} />;
    primary = <Button type="submit" form={formId} variant="primary" disabled={shown.some((field) => field.required && !(field.key in answered)) || disabled}>
      {busy && <Spinner />}{m.onboarding_continue()}
    </Button>;
  } else if (step === "signin" && method?.kind === "oauth") {
    body = signedIn ? <SignedIn /> : oauth ? (
      <OAuthPanel
        key={oauth.attempt}
        signIn={oauth}
        disabled={disabled}
        onComplete={() => {
          setSaved({ kind: "provider", id: method.integration, name, replaced: oauth.replaced });
          setSignedIn(true);
          setStep("name");
        }}
        onRetry={() => void startOAuth(method, tile)}
      />
    ) : busy ? (
      <p role="status" className="m-0 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.harness_setup_signin_starting()}</p>
    ) : null;
    retry = oauth || signedIn ? null : () => void startOAuth(method, tile);
    primary = <Button variant="primary" disabled={!signedIn || disabled} onClick={() => setStep("name")}>{m.onboarding_continue()}</Button>;
  } else if (step === "signin" && method?.kind === "endpoint" && method.guide && !localFound) {
    body = <LocalModelGuide disabled={disabled} onFound={(found) => { endpoint.adopt(found); setLocalFound(true); }} />;
  } else if (step === "signin" && method?.kind === "endpoint") {
    body = <form id={formId} onSubmit={(event) => {
      event.preventDefault();
      if (endpoint.canSubmit && !disabled) void (endpoint.found ? connectEndpoint() : endpoint.check());
    }}>
      {endpoint.fields}
      {endpoint.error && <p className="mt-4 mb-0 text-sm text-accent-red" role="alert">{endpoint.error}</p>}
    </form>;
    primary = <Button type="submit" form={formId} variant="primary" disabled={!endpoint.canSubmit || disabled}>
      {(busy || endpoint.busy) && <Spinner />}{endpoint.found ? m.onboarding_continue() : m.local_models_check()}
    </Button>;
  } else if (step === "signin" && method?.kind === "profile" && methodHarness) {
    const commands = setupCommands.data?.[methodHarness.id];
    const starting = <p role="status" className="m-0 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.harness_setup_signin_starting()}</p>;
    body = signedIn ? <SignedIn />
      : setupCommands.isError || (remote && !methodHarness.installed) ? <AgentSignIn harness={methodHarness} remote={remote} disabled={isDisabled} onReady={() => {}} onEdit={() => {}} />
        : !commands ? starting
        : saved?.kind === "profile" || saved?.kind === "own" ? (
          <HarnessSetup
            key={saved.kind === "profile" ? saved.id : saved.kind}
            harness={methodHarness}
            commands={commands}
            action={methodHarness.installed && !methodHarness.installBroken && methodHarness.authState !== "unsupported" ? "login" : undefined}
            profile={saved.kind === "profile" ? saved.id : undefined}
            disabled={isDisabled}
            onReady={() => { setSignedIn(true); setStep("name"); }}
          />
        ) : busy ? starting : null;
    retry = saved ? null : () => void createProfile(method, tile);
    primary = <Button variant="primary" disabled={!signedIn || disabled} onClick={() => setStep("name")}>{m.onboarding_continue()}</Button>;
  } else if (step === "signin" && method && methodHarness) {
    const ready = signedIn || (methodHarness.agentReady && !methodHarness.authCheckFailed);
    body = ready
      ? <SignedIn />
      : <AgentSignIn
          key={methodHarness.id}
          harness={methodHarness}
          commands={setupCommands.data?.[methodHarness.id]}
          remote={remote}
          disabled={isDisabled}
          definition={definitions.data?.find((item) => item.id === methodHarness.id)}
          formId={formId}
          onReady={() => { setSignedIn(true); setStep("name"); }}
          onEdit={(definition) => { cancel(); onEditAcp(definition); }}
        />;
    const keyForm = !ready && !remote && methodHarness.id.startsWith("acp:") && methodHarness.installed && !methodHarness.adapterMissing && Boolean(methodHarness.authEnvKey);
    primary = keyForm
      ? <Button type="submit" form={formId} variant="primary" disabled={disabled}>{m.onboarding_continue()}</Button>
      : <Button variant="primary" disabled={!ready || disabled} onClick={() => setStep("name")}>{m.onboarding_continue()}</Button>;
  } else if (step === "name") {
    const listed: HarnessModel[] =
      saved?.kind === "provider" ? opencode?.models.filter((model) => model.id.startsWith(`${saved.id}/`)) ?? []
        : saved?.kind === "endpoint" ? opencode?.models.filter((model) => model.id === `${saved.id}/${saved.model}`) ?? []
          : agentEntry?.models ?? [];
    const noModels = modelsReady && listed.length === 0;
    const recheckLabel = noModels || recheck.isPending || recheck.error ? m.onboarding_re_check() : null;
    body = <div className="space-y-5">
      {saved && (
        <div className="flex items-end gap-3">
          <AgentIconButton
            value={icon ?? BRAND_ICON}
            brand={logoMark(pinnedLogo ?? undefined) ?? logo}
            logo={pinnedLogo ?? undefined}
            onChange={(next, nextLogo) => {
              setIcon(next);
              if (nextLogo !== undefined) setPinnedLogo(nextLogo);
            }}
            disabled={disabled}
          />
          <label className="grid flex-1 gap-1 text-sm text-subtext">
            <span>{m.agent_name()}</span>
            <Input value={name} disabled={disabled} maxLength={80} onChange={(event) => setName(event.target.value)} />
          </label>
        </div>
      )}
      <div className="space-y-2">
        {backedByOpenCode && !opencodeReady ? (
          <p className="m-0 text-sm text-subtext">{m.settings_needs_opencode()}</p>
        ) : !modelsReady ? (
          <p role="status" className="m-0 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.add_agent_models_loading()}</p>
        ) : noModels ? (
          <p role="status" className="m-0 text-sm text-accent-amber">
            {saved?.kind === "endpoint" ? m.local_models_config_restricted() : backedByOpenCode ? m.add_agent_models_none() : m.settings_no_models()}
          </p>
        ) : (
          <ModelList models={listed} harness={methodHarness?.id} owner={saved?.kind === "provider" ? saved.name : undefined} />
        )}
        <DialogActions>
          <RefreshAgents refresh={recheck} disabled={disabled} label={recheckLabel} />
        </DialogActions>
      </div>
      {tile.id === "opencode-go" && uiState.data?.opencodeFreeModels && (
        <div className="flex items-center gap-3">
          <div className="min-w-0 flex-1">
            <div className="text-sm">{m.add_agent_hide_free_models()}</div>
            <p className="m-0 text-sm text-subtext">{m.add_agent_hide_free_models_detail()}</p>
          </div>
          <Switch type="button" checked={hideFreeModels} aria-label={m.add_agent_hide_free_models()} disabled={disabled} onClick={() => setHideFreeModels(!hideFreeModels)} />
        </div>
      )}
      {backedByOpenCode && opencodeReady && <p className="m-0 text-xs text-subtext">{m.settings_runs_on_opencode({ version: opencodeVersion(opencode) ?? "2" })}</p>}
    </div>;
    const label = saved ? name.trim() : tile.name;
    primary = <Button variant="primary" disabled={!modelsReady || !label || disabled || recheck.isPending} onClick={() => void finish()}>
      {busy && <Spinner />}{m.add_agent_finish({ name: label })}
    </Button>;
  }
  if (!error && loadFailed) retry = () => void loadFailed.refetch();

  const index = STEPS.indexOf(step);
  const canGoBack = index > 0 && !fromEnv;

  return (
    <DialogContent
      initialFocus={() => bodyRef.current?.querySelector<HTMLElement>("input:not([type=hidden]), [data-autofocus]") ?? bodyRef.current}
      className="flex max-h-[calc(100vh_-_40px)] w-180 flex-col p-0 text-text"
    >
      <div className="shrink-0 border-b border-border px-5 pt-5 pb-4">
        <DialogTitle className="m-0 flex items-center gap-2.5 text-xl font-medium">
          {step === "signin" && !envSaving && logo(22)}
          {title}
        </DialogTitle>
        {step !== "provider" && !fromEnv && <StepBar labels={stepLabels} current={index} disabled={disabled} onStep={(target) => leave(STEPS[target])} />}
      </div>
      <div ref={bodyRef} tabIndex={-1} className="min-h-0 flex-1 overflow-y-auto px-5 py-4 outline-none">
        <DialogActionsSlot value={actions}>{body}</DialogActionsSlot>
        {shownError && (
          <p role="alert" className="mt-4 mb-0 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-accent-red first:mt-0">
            {renderNote(shownError)}
            {retry && <Button size="small" onClick={retry} disabled={disabled}>{m.app_retry()}</Button>}
          </p>
        )}
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-t border-border px-5 py-3">
        {canGoBack && <Button variant="ghost" onClick={back} disabled={disabled}><ArrowLeft size={14} />{m.onboarding_back()}</Button>}
        <div className="ms-auto flex flex-wrap items-center justify-end gap-2">
          <div ref={setActions} className="contents" />
          <Button onClick={() => leave("close")} disabled={disabled}>{m.settings_page_cancel()}</Button>
          {primary}
        </div>
      </div>
    </DialogContent>
  );
}

function SearchField({ label, value, onChange }: { label: string; value: string; onChange: (value: string) => void }) {
  return (
    <label className="relative mb-3 block">
      <span className="sr-only">{label}</span>
      <Search size={14} className="pointer-events-none absolute start-2.5 top-1/2 -translate-y-1/2 text-muted" aria-hidden="true" />
      <Input
        type="search"
        autoComplete="off"
        spellCheck={false}
        placeholder={label}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        className="ps-8 [&::-webkit-search-cancel-button]:hidden"
      />
    </label>
  );
}

function ModelList({ models, harness, owner }: { models: HarnessModel[]; harness?: HarnessId; owner?: string }) {
  const own = (model: HarnessModel) => owner && model.displayName?.endsWith(` · ${owner}`) ? { ...model, displayName: model.displayName.slice(0, -` · ${owner}`.length) } : model;
  const lines = agentModelLines(harness ?? "opencode", models.map(own));
  if (lines.length <= 1) {
    const { model } = lines[0].offers[0];
    return <p className="m-0 flex items-center gap-2 text-sm wrap-anywhere"><ModelMark model={model} harness={harness} size={16} />{models.length === 1 ? harnessModelLabel(model) : tidyModelName(lines[0].label)}</p>;
  }
  const shown = lines.slice(0, 10);
  return <div>
    <p className="m-0 mb-2 flex items-center gap-2 text-sm"><CircleCheck size={16} className="text-accent-green" />{modelsAvailable(lines.length)}</p>
    <ul className="m-0 grid list-none grid-cols-2 gap-x-6 gap-y-1.5 rounded-lg border border-border bg-surface px-4 py-3 text-sm text-subtext">
      {shown.map((line) => <li key={line.key} className="flex min-w-0 items-center gap-2 wrap-anywhere"><ModelMark model={line.offers[0].model} harness={harness} size={14} />{tidyModelName(line.label)}</li>)}
    </ul>
    {lines.length > shown.length && <p className="m-0 mt-2 text-xs text-subtext">{m.add_agent_models_more({ count: fmtNumber(lines.length - shown.length) })}</p>}
  </div>;
}

function DiscardDialog({ trigger, confirm, cancel, isDisabled, isPending, errorMessage }: DialogContentProps<void> & { trigger: "back" | "close" }) {
  const keepRef = useRef<HTMLButtonElement>(null);
  return <DialogContent initialFocus={keepRef}>
    <DialogHeader>
      <DialogTitle>{trigger === "back" ? m.add_agent_discard_back_title() : m.add_agent_discard_close_title()}</DialogTitle>
      <DialogDescription>{m.add_agent_discard_description()}</DialogDescription>
    </DialogHeader>
    {errorMessage && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{errorMessage}</p>}
    <DialogFooter>
      <Button variant="danger" onClick={() => confirm()} disabled={isDisabled}>
        {isPending && <Spinner />}{trigger === "back" ? m.add_agent_discard_back() : m.add_agent_discard_close()}
      </Button>
      <Button ref={keepRef} variant="primary" onClick={cancel} disabled={isDisabled}>{m.add_agent_continue_setup()}</Button>
    </DialogFooter>
  </DialogContent>;
}
