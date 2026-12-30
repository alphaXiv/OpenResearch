import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/mutations/settings";
import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { useQuery, type QueryClient } from "@tanstack/react-query";
import { ArrowLeft, Check, ChevronDown, CircleCheck, CreditCard, KeyRound, Laptop, Link2, Plus, Search, TriangleAlert } from "lucide-react";
import {
  harnessModelLabel,
  tidyModelName,
  type AcpDefinition,
  type AgentIcon,
  type Harness,
  type HarnessId,
  type HarnessModel,
  type HarnessSetupCommands,
  type OpenCodeAnswer,
  type OpenCodeFormField,
  type OpenCodeProvider,
  type OpenCodeSignIn,
} from "@/api/api";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { fmtNumber, ltr } from "@/utils/i18n";

import { m } from "@/paraglide/messages.js";
import { agentModelLines, modelsAvailable } from "@/utils/chat/modelSelection";
import { AcpAuth } from "./AcpAuthDialog";
import { AgentIconButton, BRAND_ICON } from "./AgentIcon";
import { BrandMark, HarnessLogo, logoMark, ModelMark, type Brand } from "./HarnessLogo";
import { DeviceCode, HarnessSetup, SignInSteps } from "./HarnessSetupDialog";
import { EndpointMark, LocalModelGuide, useLocalModelForm } from "./LocalModelSetup";
import { renderNote } from "@/components/chat/agentNote";
import { RefreshAgents, useAgentRefresh } from "./RefreshAgents";
import { Button, DialogActions, DialogActionsSlot, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, Input, Spinner, Switch } from "@/components/ui";
import { cn } from "@/components/ui/cn";

export function sortHarnesses(harnesses: Harness[]) {
  const rank = (h: Harness) => (h.id === "claude-code" ? 0 : h.id === "codex" ? 1 : h.id === "opencode" ? 2 : 3) * 2 + (h.profile ? 1 : 0);
  return [...harnesses].sort((a, b) => rank(a) - rank(b));
}

export function canConfigureHarness(harness: Harness, remote: boolean, commands?: HarnessSetupCommands) {
  if (harness.needsConfigRepair) return false;
  if (harness.id.startsWith("acp:") && harness.installed && !harness.adapterMissing) return true;
  if (!commands || (harness.logo === "zcode-acp-server" && !harness.installed && !harness.adapterMissing)) return false;
  const signIn = harness.authState === "needsLogin" && (harness.id !== "claude-code" || harness.loginEligible);
  if (remote) return signIn && harness.installed && !harness.installBroken && !harness.adapterMissing;
  return !harness.installed || harness.installBroken || harness.adapterMissing || harness.authState === "unsupported" || signIn;
}

export function opencodeVersion(opencode: Harness | undefined) {
  return opencode?.version?.split(/\s+/).map((token) => token.replace(/^v/, "")).find((token) => /^\d+\.\d+\.\d+/.test(token));
}

export function opencodeMajor(opencode: Harness | undefined) {
  return opencode?.installed && !opencode.installBroken ? Number(opencodeVersion(opencode)?.split(".")[0] ?? 0) : 0;
}

export type KeySignIn = { kind: "key"; id: string; platform: string; keyUrl?: string; plan?: string; harness?: "codex" };
type OAuthSignIn = { kind: "oauth"; integration: string; method?: string; plan?: string; label?: string };

type SignIn =
  | KeySignIn
  | OAuthSignIn
  | { kind: "opencode"; id: string; keyUrl?: string }
  | { kind: "profile"; harness: "claude-code" | "codex"; plan?: string }
  | { kind: "agent"; harness: HarnessId; plan?: string; via?: string }
  | { kind: "native"; logo: string; key?: true }
  | { kind: "endpoint"; guide?: true };

export type AgentTile = {
  id: string;
  name: string;
  mark: { brand: Brand } | { harness: HarnessId; logo?: string } | { icon: "endpoint" | "local" | "custom" } | { letter: string };
  blurb?: () => string;
  methods: SignIn[];
};

const CLAUDE: AgentTile = { id: "claude-code", name: "Claude Code", mark: { harness: "claude-code" }, blurb: m.add_agent_claude_blurb, methods: [{ kind: "profile", harness: "claude-code" }] };
const OPENAI_KEY: KeySignIn = { kind: "key", id: "openai", platform: "OpenAI", keyUrl: "https://platform.openai.com/api-keys" };
export const CODEX_KEY: KeySignIn = { ...OPENAI_KEY, harness: "codex" };
const CODEX: AgentTile = {
  id: "codex", name: "OpenAI Codex", mark: { harness: "codex" }, blurb: m.add_agent_codex_plan_or_key,
  methods: [{ kind: "profile", harness: "codex", plan: "ChatGPT" }, CODEX_KEY],
};
const OPENCODE_GO: AgentTile = {
  id: "opencode-go", name: "OpenCode Go", mark: { harness: "opencode" }, blurb: m.add_agent_opencode_go_blurb,
  methods: [{ kind: "key", id: "opencode-go", platform: "OpenCode Go", keyUrl: "https://opencode.ai/console" }],
};
const LABS: AgentTile[] = [
  {
    id: "deepseek", name: "DeepSeek", mark: { brand: "deepseek" },
    methods: [
      { kind: "key", id: "deepseek", platform: "DeepSeek", keyUrl: "https://platform.deepseek.com/api_keys" },
      { kind: "native", logo: "dsh", key: true },
    ],
  },
  {
    id: "kimi", name: "Kimi", mark: { brand: "kimi" },
    methods: [
      { kind: "key", id: "kimi-code-plan-global", plan: "Kimi Code membership", platform: "Kimi", keyUrl: "https://www.kimi.ai/code/console" },
      { kind: "key", id: "moonshotai", platform: "Moonshot", keyUrl: "https://platform.kimi.ai/console/api-keys" },
      { kind: "native", logo: "kimi" },
    ],
  },
  {
    id: "grok", name: "Grok", mark: { brand: "grok" },
    methods: [
      { kind: "oauth", integration: "xai", plan: "SuperGrok or X Premium+" },
      { kind: "key", id: "xai", platform: "xAI", keyUrl: "https://console.x.ai" },
      { kind: "native", logo: "grok" },
    ],
  },
  { id: "cursor", name: "Cursor", mark: { harness: "cursor" }, methods: [{ kind: "agent", harness: "cursor" }] },
  {
    id: "glm", name: "GLM", mark: { brand: "zai" },
    methods: [
      { kind: "key", id: "zai-coding-plan", plan: "GLM Coding Plan", platform: "Z.ai", keyUrl: "https://z.ai/subscribe" },
      { kind: "key", id: "zai", platform: "Z.ai", keyUrl: "https://z.ai/manage-apikey/apikey-list" },
      { kind: "native", logo: "zcode-acp-server" },
    ],
  },
  {
    id: "qwen", name: "Qwen", mark: { brand: "qwen" },
    methods: [{ kind: "key", id: "alibaba", platform: "Alibaba Cloud", keyUrl: "https://modelstudio.console.alibabacloud.com/ap-southeast-1/settings/api-key" }],
  },
  {
    id: "minimax", name: "MiniMax", mark: { brand: "minimax" },
    methods: [
      { kind: "key", id: "minimax-coding-plan", plan: "MiniMax M Plan", platform: "MiniMax", keyUrl: "https://platform.minimax.io/console/plan" },
      { kind: "key", id: "minimax", platform: "MiniMax", keyUrl: "https://platform.minimax.io/console/keys" },
      { kind: "native", logo: "mcode" },
    ],
  },
  {
    id: "gemini", name: "Gemini", mark: { brand: "gemini" },
    methods: [
      { kind: "agent", harness: "antigravity", plan: "Google AI plan", via: "Antigravity" },
      { kind: "key", id: "google", platform: "Google AI Studio", keyUrl: "https://aistudio.google.com/apikey" },
    ],
  },
];
const OPENROUTER: AgentTile = {
  id: "openrouter", name: "OpenRouter", mark: { brand: "openrouter" }, blurb: m.add_agent_openrouter_blurb,
  methods: [{ kind: "key", id: "openrouter", platform: "OpenRouter", keyUrl: "https://openrouter.ai/keys" }],
};
const listedTile = (id: string, name: string, mark: AgentTile["mark"], keyUrl?: string): AgentTile => ({ id, name, mark, methods: [{ kind: "opencode", id, keyUrl }] });
const MORE_PROVIDERS = [
  listedTile("github-copilot", "GitHub Copilot", { brand: "github-copilot" }),
  { id: "openai", name: "OpenAI", mark: { harness: "codex" }, methods: [{ kind: "oauth", integration: "openai", plan: "ChatGPT" }, OPENAI_KEY] } satisfies AgentTile,
  listedTile("anthropic", "Anthropic", { brand: "anthropic" }, "https://platform.claude.com/settings/keys"),
  listedTile("huggingface", "Hugging Face", { brand: "huggingface" }, "https://huggingface.co/settings/tokens"),
  listedTile("amazon-bedrock", "Amazon Bedrock", { brand: "bedrock" }, "https://console.aws.amazon.com/bedrock/home#/api-keys"),
  listedTile("groq", "Groq", { brand: "groq" }, "https://console.groq.com/keys"),
  listedTile("cerebras", "Cerebras", { brand: "cerebras" }, "https://cloud.cerebras.ai"),
  listedTile("togetherai", "Together AI", { brand: "together" }, "https://api.together.ai/settings/api-keys"),
  listedTile("fireworks-ai", "Fireworks AI", { brand: "fireworks" }, "https://app.fireworks.ai/settings/users/api-keys"),
  listedTile("mistral", "Mistral", { brand: "mistral" }, "https://console.mistral.ai/api-keys"),
  listedTile("nvidia", "NVIDIA", { brand: "nvidia" }, "https://build.nvidia.com/settings/api-keys"),
  listedTile("vercel", "Vercel AI Gateway", { brand: "vercel" }, "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai%2Fapi-keys"),
  listedTile("ollama-cloud", "Ollama Cloud", { brand: "ollama" }, "https://ollama.com/settings/keys"),
  listedTile("deepinfra", "DeepInfra", { brand: "deepinfra" }, "https://deepinfra.com/dash/keys"),
  listedTile("baseten", "Baseten", { brand: "baseten" }, "https://app.baseten.co/settings/api_keys"),
  {
    id: "thinkingmachines", name: "Thinking Machines", mark: { brand: "thinkingmachines" },
    methods: [{ kind: "key", id: "thinkingmachines", platform: "Tinker", keyUrl: "https://tinker-console.thinkingmachines.ai/keys" }],
  } satisfies AgentTile,
];
const PROVIDER_TILES = [OPENCODE_GO, ...LABS, OPENROUTER, ...MORE_PROVIDERS];
export const RECOMMENDED_TILES = [CLAUDE, CODEX, OPENCODE_GO];
const NATIVE_LOGOS = new Set(LABS.flatMap((tile) => tile.methods.flatMap((method) => method.kind === "native" ? [method.logo] : [])));
const PROVIDER_MARKS: Record<string, AgentTile["mark"]> = {
  moonshotai: { brand: "moonshot" }, kimi: { brand: "kimi" }, zhipuai: { brand: "zai" }, alibaba: { brand: "qwen" }, minimax: { brand: "minimax" }, opencode: { harness: "opencode" },
};

function providerIds(tile: AgentTile) {
  return tile.methods.flatMap((method) => (method.kind === "key" && !method.harness) || method.kind === "opencode" ? [method.id] : method.kind === "oauth" ? [method.integration] : []);
}

export function providerTile(provider: Pick<OpenCodeProvider, "id" | "canonical" | "name"> & Partial<Pick<OpenCodeProvider, "kind">>): { tile: AgentTile; key?: KeySignIn } {
  const id = provider.canonical ?? provider.id;
  const tile = PROVIDER_TILES.find((candidate) => providerIds(candidate).includes(id));
  if (!tile) {
    const variant = Object.entries(PROVIDER_MARKS).find(([base]) => id === base || id.startsWith(`${base}-`));
    return { tile: listedTile(id, provider.name, variant?.[1] ?? { letter: provider.name.slice(0, 1).toUpperCase() }) };
  }
  if (provider.kind !== "key") return { tile };
  const signIn = tile.methods.find((method) => ((method.kind === "key" && !method.harness) || method.kind === "opencode") && method.id === id);
  if (signIn?.kind === "opencode") return { tile, key: { kind: "key", id, platform: tile.name, keyUrl: signIn.keyUrl } };
  return { tile, key: signIn?.kind === "key" ? signIn : undefined };
}

export function providerRank(provider: Pick<OpenCodeProvider, "id" | "canonical">) {
  const id = provider.canonical ?? provider.id;
  const index = PROVIDER_TILES.findIndex((tile) => providerIds(tile).includes(id));
  return index < 0 ? Number.MAX_SAFE_INTEGER : index;
}

export function profileTile(harness: HarnessId) {
  return harness === "codex" ? CODEX : CLAUDE;
}

function freeName(base: string, taken: string[]) {
  const names = new Set(taken.map((name) => name.toLowerCase()));
  let name = base;
  for (let n = 2; names.has(name.toLowerCase()); n++) name = `${base} ${n}`;
  return name;
}

export function KeyField({ method, name, value, disabled, onChange, inputRef }: {
  method?: KeySignIn;
  name: string;
  value: string;
  disabled: boolean;
  onChange: (value: string) => void;
  inputRef?: Ref<HTMLInputElement>;
}) {
  return (
    <div className="flex flex-col gap-2">
      <label className="grid gap-1.5 text-sm text-subtext">
        <span>{method?.plan ? m.add_agent_plan_key_label({ plan: method.plan }) : m.provider_key_label({ name: method?.platform ?? name })}</span>
        <Input ref={inputRef} type="password" autoComplete="off" spellCheck={false} value={value} disabled={disabled} onChange={(event) => onChange(event.target.value)} />
      </label>
      {method?.keyUrl && <a href={method.keyUrl} target="_blank" rel="noreferrer" className="self-start text-sm text-accent-blue-strong underline">{m.provider_key_get()}</a>}
    </div>
  );
}

export function keyKind(method: KeySignIn) {
  return method.plan ? m.add_agent_subscription() : m.add_agent_api_key();
}

export function TileMark({ tile, size }: { tile: AgentTile; size: number }) {
  if ("brand" in tile.mark) return <BrandMark brand={tile.mark.brand} size={size} />;
  if ("harness" in tile.mark) return <HarnessLogo harness={tile.mark.harness} logo={tile.mark.logo} size={size} />;
  if ("letter" in tile.mark) {
    return <span aria-hidden="true" className="grid shrink-0 place-items-center font-semibold leading-none" style={{ width: size, height: size, fontSize: size * 0.75 }}>{tile.mark.letter}</span>;
  }
  if (tile.mark.icon === "custom") return <Plus size={size} className="shrink-0" aria-hidden="true" />;
  if (tile.mark.icon === "local") return <Laptop size={size} className="shrink-0" aria-hidden="true" />;
  return <Link2 size={size} className="shrink-0" aria-hidden="true" />;
}

type Step = "provider" | "signin" | "name";
const STEPS: Step[] = ["provider", "signin", "name"];

type Saved =
  | { kind: "profile"; id: string; name: string }
  | { kind: "own"; name: string }
  | { kind: "provider"; id: string; name: string; replaced?: boolean }
  | { kind: "endpoint"; id: string; model: string; name: string; replaced: boolean };

export type EnvAgentSeed = { provider: string; envKey: string; projectId?: string };

const ENV_VAR_PROVIDERS: Record<string, string> = {
  OPENAI_API_KEY: "openai",
  ANTHROPIC_API_KEY: "anthropic",
  OPENROUTER_API_KEY: "openrouter",
  GEMINI_API_KEY: "google",
  GOOGLE_API_KEY: "google",
  GOOGLE_GENERATIVE_AI_API_KEY: "google",
  DEEPSEEK_API_KEY: "deepseek",
  XAI_API_KEY: "xai",
  GROQ_API_KEY: "groq",
  MOONSHOT_API_KEY: "moonshotai",
  ZAI_API_KEY: "zai",
  ZHIPU_API_KEY: "zai",
  DASHSCOPE_API_KEY: "alibaba",
  MINIMAX_API_KEY: "minimax",
  HF_TOKEN: "huggingface",
  TINKER_API_KEY: "thinkingmachines",
  CEREBRAS_API_KEY: "cerebras",
  TOGETHER_API_KEY: "togetherai",
  FIREWORKS_API_KEY: "fireworks-ai",
  MISTRAL_API_KEY: "mistral",
  NVIDIA_API_KEY: "nvidia",
  AI_GATEWAY_API_KEY: "vercel",
  OLLAMA_API_KEY: "ollama-cloud",
  DEEPINFRA_API_KEY: "deepinfra",
  BASETEN_API_KEY: "baseten",
};

export function envVarProvider(envKey: string): string | undefined {
  return ENV_VAR_PROVIDERS[envKey];
}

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
  const { getHarnessesQuery, getHarnessSetupCommandsQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, getUiStateQuery, listAcpHarnessesQuery, refreshHarness } = workspace.queries;
  const { workspaceKey, api } = workspace;
  const { showCustomDialog } = workspace.dialogs;

  const seedTile = fromEnv ? providerTile({ id: fromEnv.provider, name: fromEnv.provider }).tile : null;
  const seedMethod: KeySignIn | null = fromEnv && seedTile ? { kind: "key", id: fromEnv.provider, platform: seedTile.name } : null;

  const harnessQuery = useQuery(getHarnessesQuery());
  const definitions = useQuery(listAcpHarnessesQuery());
  const presets = useQuery({ queryKey: workspaceKey("getAcpPresets"), queryFn: api.listAcpPresets });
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
    queryFn: ({ signal }) => api.getOpenCodeIntegrations(signal),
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
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    finally { setBusy(false); }
  };

  const addProfile = async (harness: "claude-code" | "codex", fallbackName: string) => {
    const agentName = harnesses.find((h) => h.id === harness && !h.profile)?.name ?? fallbackName;
    const profileName = freeName(agentName, takenNames());
    const { id } = await api.createAgentProfile({ harness, name: profileName });
    setSaved({ kind: "profile", id, name: profileName });
    setName(profileName);
    return id;
  };
  const createProfile = (signIn: Extract<SignIn, { kind: "profile" }>, from: AgentTile) => run(async () => { await addProfile(signIn.harness, from.name); });
  const startOAuth = (signIn: OAuthSignIn, from: AgentTile, answer?: Record<string, OpenCodeAnswer>) => run(async () => {
    const known = integrations.data ?? await api.getOpenCodeIntegrations();
    const target = known.find((item) => item.id === signIn.integration);
    const found = target?.methods.find((item) => item.type === "oauth" && (!signIn.method || item.id === signIn.method));
    const methodId = signIn.method ?? (found?.type === "oauth" ? found.id : undefined);
    if (!methodId) throw new Error(m.add_agent_oauth_unavailable({ name: from.name }));
    const fields = found?.type === "oauth" ? found.form : undefined;
    if (fields?.some((field) => !field.hidden) && !answer) {
      setAnswers(defaultAnswers(fields));
      setQuestions({ signIn, from, fields });
      return;
    }
    const recordName = freeName(from.name, takenNames(signIn.integration));
    setOauth({ ...await api.startOpenCodeSignIn({ integration: signIn.integration, method: methodId, name: recordName, answer: answer ?? defaultAnswers(fields ?? []) }), replaced: Boolean(target?.connected) });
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
    if (oauth && !signedIn) await api.cancelOpenCodeSignIn(oauth.attempt).catch(() => {});
    if (saved?.kind === "profile") await api.removeAgentProfile(saved.id);
    if (saved?.kind === "provider" && !saved.replaced) await api.removeOpenCodeProvider(saved.id);
    if (saved?.kind === "endpoint" && !saved.replaced) await api.removeLocalModel(saved.id, saved.model);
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
    if (fromEnv || !signedIn || !saved || !discards(target)) { go(target).catch((cause: unknown) => setError(cause instanceof Error ? cause.message : String(cause))); return; }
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
      await api.removeAgentProfile(saved.id);
      setSaved(null);
    }
    const envSource = fromEnv && { envKey: fromEnv.envKey, projectId: fromEnv.projectId };
    if (signIn.harness) {
      const id = saved?.kind === "profile" ? saved.id : await addProfile(signIn.harness, tile?.name ?? signIn.platform);
      await (envSource ? api.setAgentProfileKeyFromEnv(id, envSource) : api.setAgentProfileKey(id, key.trim()));
    } else if (saved?.kind === "provider") await api.replaceOpenCodeProviderKey(saved.id, key.trim());
    else {
      const recordName = freeName(tile?.name ?? signIn.platform, takenNames());
      const { id } = await (envSource
        ? api.addOpenCodeProviderFromEnv({ provider: signIn.id, ...envSource, name: recordName })
        : api.addOpenCodeProvider({ provider: signIn.id, apiKey: key.trim(), name: recordName }));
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
    const { model, created } = await api.connectLocalModel(request);
    const id = model.slice(0, model.indexOf("/"));
    const previous = saved?.kind === "endpoint" ? saved : null;
    const same = previous?.id === id && previous.model === request.model;
    if (previous && !same && !previous.replaced) await api.removeLocalModel(previous.id, previous.model);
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
      await api.updateAgent(saved.kind === "profile" ? saved.id : saved.kind === "own" ? methodHarness?.id ?? "" : `opencode:${saved.id}`, changes);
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
    const { shown, answered, complete } = readAnswers(questions.fields, answers);
    body = <SignInQuestions formId={formId} fields={shown} answers={answers} disabled={disabled}
      onAnswer={(key, value) => setAnswers((current) => ({ ...current, [key]: value }))}
      onSubmit={() => void startOAuth(questions.signIn, questions.from, answered)} />;
    primary = <Button type="submit" form={formId} variant="primary" disabled={!complete || disabled}>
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

const warnedHosts = new WeakMap<QueryClient, Set<string>>();

export function useDatacenterWarning(host: string | undefined) {
  const { queryClient, queries, dialogs } = useWorkspace();
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  return async (proceed: () => unknown, back: () => void) => {
    const warned = warnedHosts.get(queryClient) ?? new Set<string>();
    warnedHosts.set(queryClient, warned);
    if (!host || warned.has(host)) return proceed();
    const network = await queryClient.query(queries.getPublicNetworkQuery()).catch(() => null);
    if (!mounted.current) return undefined;
    warned.add(host);
    if (!network?.isDatacenter) return proceed();
    dialogs.showCustomDialog({ component: ClaudeDatacenterWarning, props: { host, ip: network.ip }, onConfirm: async () => { await proceed(); }, onCancel: back });
    return undefined;
  };
}

function ClaudeDatacenterWarning({ host, ip, confirm, cancel }: DialogContentProps<void> & { host: string; ip: string }) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  return <DialogContent role="alertdialog" initialFocus={cancelRef} className="w-140 max-w-full p-6">
    <TriangleAlert size={36} className="mb-4 text-accent-amber" aria-hidden="true" />
    <DialogTitle className="mb-3 text-2xl text-accent-amber">{m.remote_claude_datacenter_title()}</DialogTitle>
    <p className="mb-5 text-base text-text">{m.remote_claude_datacenter_description({ host: ltr(host), ip: ltr(ip) })}</p>
    <div className="flex justify-end gap-2">
      <Button ref={cancelRef} variant="primary" onClick={cancel}>{m.common_cancel()}</Button>
      <Button onClick={() => confirm()}>{m.remote_claude_datacenter_continue()}</Button>
    </div>
  </DialogContent>;
}

export function StepBar({ labels, current, disabled, onStep }: { labels: string[]; current: number; disabled: boolean; onStep: (index: number) => void }) {
  return (
    <ol className="m-0 mt-4 grid list-none auto-cols-fr grid-flow-col gap-1 rounded-xl border border-border bg-surface p-1">
      {labels.map((label, index) => {
        const done = index < current;
        return (
          <li key={index}>
            <button
              type="button"
              disabled={!done || disabled}
              aria-current={index === current ? "step" : undefined}
              onClick={() => onStep(index)}
              className={cn(
                "flex w-full items-center gap-2 rounded-lg border px-3 py-1.5 text-start text-sm outline-none focus-visible:outline-2 focus-visible:outline-focus disabled:cursor-default",
                index === current ? "border-border bg-background text-text" : "border-transparent",
                done ? "text-text [&:hover:not(:disabled)]:bg-hover-subtle" : index > current && "text-subtext",
              )}
            >
              <span className={cn(
                "grid size-5 shrink-0 place-items-center rounded-full text-xs font-medium",
                done ? "bg-primary text-background" : index === current ? "border border-primary text-primary" : "border border-border",
              )}>
                {done ? <Check size={12} strokeWidth={3} aria-hidden="true" /> : index + 1}
              </span>
              {label}
            </button>
          </li>
        );
      })}
    </ol>
  );
}

function SignedIn() {
  return <p role="status" className="m-0 flex items-center gap-2 text-sm"><CircleCheck size={16} className="text-accent-green" />{m.add_agent_signed_in()}</p>;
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

function MethodList({ methods, disabled }: { methods: { label: string; detail: string; mark: ReactNode; select: () => void }[]; disabled: boolean }) {
  return <div className="grid gap-2">
    {methods.map((method, index) => (
      <button
        key={index}
        type="button"
        data-autofocus={index === 0 || undefined}
        disabled={disabled}
        onClick={method.select}
        className="flex items-center gap-3.5 rounded-xl border border-border bg-background px-4 py-3.5 text-start text-text outline-none hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus focus-visible:outline-offset-2 disabled:cursor-default disabled:opacity-50 [&>svg]:shrink-0 [&>svg]:text-subtext"
      >
        {method.mark}
        <span className="grid">
          <span className="text-sm font-medium">{method.label}</span>
          {method.detail && <span className="text-xs text-subtext">{method.detail}</span>}
        </span>
      </button>
    ))}
  </div>;
}

function askedFields(fields: OpenCodeFormField[], answers: Partial<Record<string, OpenCodeAnswer>>) {
  return fields.filter((field) => (field.when ?? []).every((rule) => {
    const answer = answers[rule.key];
    return answer !== undefined && (rule.op === "eq") === (answer === rule.value);
  }));
}

export function defaultAnswers(fields: OpenCodeFormField[]): Record<string, OpenCodeAnswer> {
  return Object.fromEntries(fields.flatMap((field) => field.default === undefined ? [] : [[field.key, field.default]]));
}

function readAnswers(fields: OpenCodeFormField[], answers: Partial<Record<string, OpenCodeAnswer>>) {
  const asked = askedFields(fields, answers);
  const answered: Record<string, OpenCodeAnswer> = Object.fromEntries(asked.flatMap((field) => {
    const answer = answers[field.key];
    return answer === undefined || answer === "" ? [] : [[field.key, answer]];
  }));
  return { shown: asked.filter((field) => !field.hidden), answered, complete: asked.every((field) => !field.required || field.key in answered) };
}

function SignInQuestions({ formId, fields, answers, disabled, onAnswer, onSubmit }: {
  formId: string;
  fields: OpenCodeFormField[];
  answers: Partial<Record<string, OpenCodeAnswer>>;
  disabled: boolean;
  onAnswer: (key: string, value: OpenCodeAnswer) => void;
  onSubmit: () => void;
}) {
  return <form id={formId} className="grid gap-5" onSubmit={(event) => { event.preventDefault(); onSubmit(); }}>
    {fields.map((field) => {
      const title = field.title ?? field.key;
      if (field.options?.length) {
        return <div key={field.key} role="radiogroup" aria-label={title} className="grid gap-2">
          <span className="text-sm text-subtext">{title}</span>
          {field.options.map((option, index) => (
            <button
              key={option.value}
              type="button"
              role="radio"
              aria-checked={answers[field.key] === option.value}
              data-autofocus={index === 0 || undefined}
              disabled={disabled}
              onClick={() => onAnswer(field.key, option.value)}
              className="flex items-center gap-3 rounded-xl border border-border bg-background px-4 py-3 text-start text-text outline-none hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus aria-checked:border-primary aria-checked:bg-surface disabled:opacity-50"
            >
              <span aria-hidden="true" className="grid size-4 shrink-0 place-items-center rounded-full border border-border">
                {answers[field.key] === option.value && <span className="size-2 rounded-full bg-primary" />}
              </span>
              <span className="grid">
                <span className="text-sm font-medium">{option.label}</span>
                {option.description && <span className="text-xs text-subtext">{option.description}</span>}
              </span>
            </button>
          ))}
        </div>;
      }
      const numeric = field.type === "number" || field.type === "integer";
      return <label key={field.key} className="grid gap-1 text-sm text-subtext">
        <span>{title}</span>
        <Input
          type={numeric ? "number" : "text"}
          autoComplete="off"
          spellCheck={false}
          placeholder={field.placeholder}
          value={String(answers[field.key] ?? "")}
          disabled={disabled}
          onChange={(event) => onAnswer(field.key, numeric ? Number(event.target.value) : event.target.value)}
        />
        {field.description && <span className="text-xs">{field.description}</span>}
      </label>;
    })}
  </form>;
}

function OAuthPanel({ signIn, disabled, onComplete, onRetry }: {
  signIn: OpenCodeSignIn;
  disabled: boolean;
  onComplete: () => void;
  onRetry: () => void;
}) {
  const { getOpenCodeSignIn, sendOpenCodeSignInCode } = useWorkspace().api;
  const codeId = useId();
  const [status, setStatus] = useState<{ status: "pending" | "complete" | "failed" | "expired"; message?: string }>({ status: "pending" });
  const [code, setCode] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [misses, setMisses] = useState(0);
  const completeRef = useRef(onComplete);
  completeRef.current = onComplete;

  useEffect(() => {
    if (status.status !== "pending") return undefined;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void getOpenCodeSignIn(signIn.attempt, controller.signal).then((next) => {
        setMisses(0);
        setStatus(next);
        if (next.status === "complete") completeRef.current();
      }, (cause: unknown) => {
        if (controller.signal.aborted) return;
        if (misses < 4) setMisses(misses + 1);
        else setStatus({ status: "failed", message: cause instanceof Error ? cause.message : String(cause) });
      });
    }, 1500 * 2 ** misses);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [signIn.attempt, status, misses, getOpenCodeSignIn]);

  const send = async () => {
    if (!code.trim() || sending) return;
    setSending(true);
    try {
      await sendOpenCodeSignInCode(signIn.attempt, code.trim());
      setSent(true);
    } catch (cause) {
      setStatus({ status: "failed", message: cause instanceof Error ? cause.message : String(cause) });
    } finally { setSending(false); }
  };

  const ended = status.status === "failed" || status.status === "expired";
  const deviceCode = signIn.mode === "auto" ? /\bcode:?\s+([A-Z0-9]{3,}(?:-[A-Z0-9]{3,})+)\b/i.exec(signIn.instructions)?.[1] : undefined;
  return <div className="flex flex-col gap-3">
    <SignInSteps url={signIn.url} message={deviceCode ? m.add_agent_oauth_device_steps : signIn.mode === "code" ? m.harness_setup_signin_steps_code : m.harness_setup_signin_steps} />
    {deviceCode ? <DeviceCode code={deviceCode} /> : signIn.mode === "auto" && signIn.instructions && <p className="m-0 text-sm text-subtext select-text wrap-anywhere">{renderNote(signIn.instructions)}</p>}
    {signIn.mode === "code" && !ended && (
      <form className="grid gap-1.5" onSubmit={(event) => { event.preventDefault(); void send(); }}>
        <label htmlFor={codeId} className="text-sm text-subtext">{m.harness_setup_signin_code()}</label>
        <div className="flex gap-2">
          <Input id={codeId} autoComplete="off" spellCheck={false} className="font-mono" value={code} disabled={disabled} onChange={(event) => { setCode(event.target.value); setSent(false); }} />
          <Button type="submit" disabled={!code.trim() || sending || sent || disabled}>{sending && <Spinner />}{m.chat_panel_send()}</Button>
        </div>
      </form>
    )}
    {ended ? (
      <p role="alert" className="m-0 flex flex-wrap items-center gap-2 text-sm text-accent-red">
        {status.message ?? (status.status === "expired" ? m.add_agent_oauth_expired() : m.add_agent_oauth_failed())}
        <Button size="small" onClick={onRetry} disabled={disabled}>{m.app_retry()}</Button>
      </p>
    ) : (
      <p role="status" className="m-0 flex min-h-5 items-center gap-2 text-sm text-subtext">
        <Spinner />{sent ? m.harness_setup_signin_checking_code() : m.harness_setup_signin_waiting()}
      </p>
    )}
  </div>;
}

export function OpenCodeSignInDialog({ name, fields, first, start, confirm, cancel, isDisabled }: DialogContentProps<void> & {
  name: string;
  fields: OpenCodeFormField[];
  first: OpenCodeSignIn | null;
  start: (answer: Record<string, OpenCodeAnswer>) => Promise<OpenCodeSignIn>;
}) {
  const { cancelOpenCodeSignIn } = useWorkspace().api;
  const formId = useId();
  const [signIn, setSignIn] = useState(first);
  const [answers, setAnswers] = useState<Partial<Record<string, OpenCodeAnswer>>>(() => defaultAnswers(fields));
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { shown, answered, complete } = readAnswers(fields, answers);
  const disabled = isDisabled || starting;
  const closed = useRef(false);
  const begin = async () => {
    setError(null);
    setStarting(true);
    try {
      const next = await start(answered);
      if (closed.current) await cancelOpenCodeSignIn(next.attempt).catch(() => {});
      else setSignIn(next);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally { setStarting(false); }
  };
  return <DialogContent className="w-140 p-5 text-text">
    <DialogTitle className="m-0 mb-4 text-xl font-medium">{m.add_agent_sign_in_title({ name })}</DialogTitle>
    {signIn ? <OAuthPanel
      key={signIn.attempt}
      signIn={signIn}
      disabled={disabled}
      onComplete={() => confirm()}
      onRetry={() => void begin()}
    /> : <SignInQuestions formId={formId} fields={shown} answers={answers} disabled={disabled}
      onAnswer={(key, value) => setAnswers((current) => ({ ...current, [key]: value }))}
      onSubmit={() => void begin()} />}
    {error && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{error}</p>}
    <div className="mt-5 flex justify-end gap-2">
      <Button onClick={() => {
        closed.current = true;
        if (signIn) void cancelOpenCodeSignIn(signIn.attempt).catch(() => {});
        cancel();
      }} disabled={isDisabled}>{m.settings_page_cancel()}</Button>
      {!signIn && <Button type="submit" form={formId} variant="primary" disabled={!complete || disabled}>{starting && <Spinner />}{m.onboarding_continue()}</Button>}
    </div>
  </DialogContent>;
}

function AgentSignIn({ harness, commands, remote, disabled, definition, formId, onReady, onEdit }: {
  harness: Harness;
  commands?: HarnessSetupCommands;
  remote: boolean;
  disabled: boolean;
  definition?: AcpDefinition;
  formId?: string;
  onReady: () => void;
  onEdit: (definition: AcpDefinition) => void;
}) {
  const [auth, setAuth] = useState<Harness | null>(null);
  const refresh = useAgentRefresh();

  if (auth || (harness.id.startsWith("acp:") && harness.installed && !harness.adapterMissing)) {
    return <AcpAuth harness={auth ?? harness} remote={remote} disabled={disabled} formId={formId} onReady={onReady} />;
  }
  if (canConfigureHarness(harness, remote, commands) && commands) {
    return <HarnessSetup key="setup" harness={harness} commands={commands} disabled={disabled} onReady={onReady} onAuth={setAuth} />;
  }
  const needsZCode = harness.logo === "zcode-acp-server" && !harness.installed && !harness.adapterMissing;
  return <div className="space-y-4">
    <p className="m-0 text-sm text-subtext" role="status">
      {needsZCode ? m.harness_zcode_required() : renderNote(harness.agentNote) ?? m.harness_install_help({ name: harness.name })}
    </p>
    {harness.setupUrl && (
      <p className="m-0 text-sm">
        <a href={needsZCode ? "https://zcode.z.ai/en/docs/install" : harness.setupUrl} target="_blank" rel="noreferrer" className="text-accent-blue-strong underline">{m.acp_setup_docs()}</a>
      </p>
    )}
    <DialogActions className="flex flex-wrap items-start gap-2">
      <RefreshAgents refresh={refresh} disabled={disabled} />
      {definition && !harness.setupUrl && <Button onClick={() => onEdit(definition)}>{m.activity_edit()}</Button>}
    </DialogActions>
  </div>;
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

type Choice = {
  key: string;
  name: string;
  blurb?: string;
  mark: ReactNode;
  unavailable?: boolean;
  select: () => void;
};

export function ChoiceGrid({ choices, columns, featured = false }: { choices: Choice[]; columns: 2 | 3 | 4; featured?: boolean }) {
  return (
    <div className={cn("grid gap-2", columns === 4 ? "grid-cols-2 sm:grid-cols-4" : columns === 3 ? "grid-cols-1 sm:grid-cols-3" : "grid-cols-1 sm:grid-cols-2")}>
      {choices.map((choice) => (
        <button
          key={choice.key}
          type="button"
          aria-disabled={choice.unavailable || undefined}
          onClick={() => { if (!choice.unavailable) choice.select(); }}
          className={cn(
            "flex w-full items-center gap-3 rounded-lg border border-border bg-background p-3 text-start text-sm outline-none hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus focus-visible:outline-offset-2 aria-disabled:cursor-not-allowed aria-disabled:opacity-50",
            featured ? "min-h-16" : "min-h-12",
          )}
        >
          {choice.mark}
          <span className="flex min-w-0 flex-col">
            <span className="font-medium">{choice.name}</span>
            {choice.blurb && <span className="text-xs text-subtext">{choice.blurb}</span>}
          </span>
        </button>
      ))}
    </div>
  );
}
