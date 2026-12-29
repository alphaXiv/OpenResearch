import type {
  CodeTree as CodeTreeOutput,
  Commands,
  Routes,
  CreatedProject,
  FilePresentation,
  ProjectFileResponse,
  ProjectSettings,
  ProjectView,
  SearchScope,
  SidebarTotals,
  UploadedAttachment,
  FailureCause,
} from "./api.gen";


import type {
  StoredAgentSelection,
  SidebarCard as GeneratedSidebarCard,
  Contact,
  SetupCommand,
  SidebarSession,
  SessionCurrentRun,
  ChatActiveRun as GeneratedActiveRun,
  ChatSession as SessionView,
  SwarmDetail as GeneratedSwarmDetail,
  AcpDefinition,
  AfterQuit,
  AgentIcon,
  AgentIconColor,
  AgentLabel,
  AgentProfile,
  AlphaXivFolders,
  AlphaXivPage,
  ApiRun,
  ChangedFile,
  ChangedStatus,
  CitedMessage,
  ComputeDefault,
  ComputeSettings,
  ComputeTarget,
  ComputeTargetId,
  ComputeUsage,
  ConnectionView,
  GpuUsage,
  Harness,
  HarnessId,
  HarnessModel,
  HarnessOptions,
  HfSettings,
  HfTokenSource,
  HfValidationStatus,
  Instructions,
  Integration,
  MachineUsage,
  ModalSettings,
  ModalTokenSource,
  ModelName,
  ModelVariant,
  OpenCodeFormField,
  OpenResearchSettings,
  OptionChoice,
  PendingAgent,
  PendingRun,
  PendingSession,
  PendingWork,
  PendingWrite,
  PlanUsage,
  Preset,
  ProcessUsage,
  ProviderView,
  QueuedMessage,
  RestartReq,
  RunLogPage,
  RunStatus,
  SessionExperimentRow,
  SessionWorktree,
  SidebarCursor,
  SlurmSettings,
  SshHost,
  SshSettings,
  StoredSwarm,
  StoredSwarmPost,
  StoredSwarmQuestion,
  SwarmAgentConfig,
  SwarmConfig,
  SwarmMemberRow,
  SwarmSpendView,
  UiState,
  UsageLimit,
  UsageMachine,
  UsageReport,
  UsageTarget,
  UsageRun,
  UsagePlace,
  Cost,
  Instance as GeneratedInstance,
  NativeChatView,
  WireMessage,
  WirePart,
  WirePrompt,
  WireToolState,
} from "./api.gen";
export type {
  AcpDefinition,
  AfterQuit,
  AgentIcon,
  AgentIconColor,
  AgentLabel,
  AgentProfile,
  AlphaXivPage,
  ChangedFile,
  ChangedStatus,
  CitedMessage,
  ComputeDefault,
  ComputeSettings,
  ComputeTargetId,
  ComputeUsage,
  GpuUsage,
  Harness,
  HarnessId,
  HarnessModel,
  HarnessOptions,
  HfSettings,
  HfTokenSource,
  HfValidationStatus,
  Instructions,
  MachineUsage,
  ModalSettings,
  ModalTokenSource,
  ModelName,
  ModelVariant,
  OpenCodeFormField,
  OpenResearchSettings,
  OptionChoice,
  PendingAgent,
  PendingRun,
  PendingSession,
  PendingWork,
  PendingWrite,
  PlanUsage,
  ProcessUsage,
  QueuedMessage,
  RestartReq,
  RunStatus,
  SessionWorktree,
  SlurmSettings,
  SshHost,
  SshSettings,
  SwarmAgentConfig,
  SwarmConfig,
  UiState,
  UsageLimit,
  UsageMachine,
  UsageReport,
  UsageTarget,
  UsageRun,
  UsagePlace,
  Cost,
  UploadedAttachment,
};
type RunProjections = { contact?: RunContact | null; monitor?: RunMonitorSummary | null; outcome?: RunOutcome | null };
export type Run = Omit<ApiRun, keyof RunProjections> & RunProjections;
export type Instance = Omit<GeneratedInstance, keyof RunProjections> & RunProjections;
export type LogPage = RunLogPage;
export type Swarm = StoredSwarm;
export type SwarmMember = SwarmMemberRow;
export type SwarmQuestion = StoredSwarmQuestion;
export type SwarmPost = StoredSwarmPost;
export type SwarmSpend = Omit<SwarmSpendView, "computeUnpriced" | "computeRunning"> & {
  computeUnpriced?: number;
  computeRunning?: boolean;
};
export type LocalModelConnection = ConnectionView;
export type OpenCodeProvider = ProviderView;
export type OpenCodeIntegration = Integration;
export type AcpPreset = Preset;
export type ComputeTargetSummary = ComputeTarget;
export type AlphaXivFolder = AlphaXivFolders[number];
export type AlphaXivPaper = AlphaXivPage["papers"][number];
export type SidebarChatCursor = SidebarCursor;
export type FoundProvider = NonNullable<Harness["foundProviders"]>[number];
export type SessionExperiment = Omit<SessionExperimentRow, "currentRun"> & {
  currentRun: (Omit<SessionCurrentRun, keyof RunProjections> & RunProjections) | null;
};
export type ChatActiveRun = Omit<GeneratedActiveRun, "run"> & { run: Run };
export type ChatSession = SessionView & Partial<Omit<SidebarSession, keyof SessionView>>;
export type SwarmDetail = Omit<GeneratedSwarmDetail, "shownRuns" | "spend"> & {
  shownRuns: ChatShownRun[];
  spend: SwarmSpend;
};
export type SidebarCard = Omit<GeneratedSidebarCard, "session"> & { session?: ChatSession | null };

import type { WorkspaceClient } from "./client";
import { createRequests } from "./requests";
import { createChatApi } from "./chat";
import { createFilesApi } from "./files";
import { createOverleafApi } from "./overleaf";
import { createProjectsApi } from "./projects";
import { createRunsApi } from "./runs";
import { createSwarmsApi } from "./swarms";
import { createAgentsApi } from "./agents";
import { createComputeApi } from "./compute";
import { createRemoteApi } from "./remote";
import { createSettingsApi } from "./settings";
import type { WorkspaceInvalidation } from "@/queries/invalidation";

import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { fmtNumber } from "@/utils/i18n";
import type { ChatShownRun, RunMonitorSummary, RunOutcome } from "./runMonitorTypes";
import type { LitSource } from "@/utils/chat/worklog/orxCommand";
export type { LitSource };

export { fmtNumber } from "@/utils/i18n";

export const DEMO_PROJECT_ID = "demo_nanochat_v1";
export const isDemoProjectId = (id: string) => id.startsWith("demo_");
export const DEMO_MAIN_SESSION_ID = "chat_demo_nanochat_v1";
export const DEMO_FIGURE_SESSION_ID = "chat_demo_nanochat_figures_v1";
export const DEMO_LITERATURE_SESSION_ID = "chat_demo_nanochat_literature_v1";

export const DEMO_EXPERIMENT_LABELS: Record<string, string> = {
  [DEMO_MAIN_SESSION_ID]: "cpu_end_to_end",
  [DEMO_FIGURE_SESSION_ID]: "figures",
  [DEMO_LITERATURE_SESSION_ID]: "literature",
};
export const DEMO_OVERVIEW_ARTIFACT = "cpu-apple-silicon-pipeline-results.md";
export const DEMO_SEEDED_LEAF_IDS: Record<string, string> = {
  [DEMO_MAIN_SESSION_ID]: "msg_demo_nanochat_assistant_v1",
  [DEMO_FIGURE_SESSION_ID]: "msg_demo_nanochat_figures_assistant_v1",
  [DEMO_LITERATURE_SESSION_ID]: "msg_demo_nanochat_literature_assistant_v1",
};
export const DEMO_RUN_EXPERIMENT_PROMPT =
  "Run the proposed learning-rate probe experiment. Summarize its results using the recorded validation metric and comparison described by the experiment. If it produces an interactive HTML loss chart, show it inline using image syntax.";


export type Project = Omit<ProjectView, "icon"> & { icon?: ProjectIcon };





export type RunContact = Exclude<Contact, { type: "live" }>;








export type OnboardingSelection = StoredAgentSelection;

export type AgentSelection = StoredAgentSelection;











export type CreateProjectResult = Omit<CreatedProject, "project"> & { project: Project };






export type LogIdent = string;





export type CheckoutRoot = "worktree" | "clone" | "branch";

export interface CheckoutRef {
  sessionId?: string;
  ref?: string;
}


export type ProjectFile = Omit<ProjectFileResponse, "root"> & { root: CheckoutRoot };

export type AbsoluteFile = Omit<ProjectFile, "root">;

export type FileAction =
  { action: "rename"; newName: string } | { action: "duplicate" | "delete" };









export type OverleafResolution = "keep-local" | "take-overleaf";


export type CodeTree = CodeTreeOutput;




export const githubBranchUrl = (owner: string, repo: string, branch: string) =>
  `https://github.com/${owner}/${repo}/tree/${branch
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;




export type InstallChannel =
  | "installer"
  | "app-bundle"
  | "appimage"
  | "portable"
  | "cargo"
  | "homebrew"
  | "nix"
  | "unknown";




























export type RuntimeInfo = Routes["_orx.runtime"]["output"];

export type RemoteStopPreview = Routes["_orx.stop-host"]["output"];

export type { ProjectSettings };

export type SlurmDefaults = NonNullable<ProjectSettings["slurm"]>;

export type ProjectSettingsEdit = { [Key in Exclude<keyof ProjectSettings, "slurm">]?: ProjectSettings[Key] | null } & { slurm?: SlurmDefaults };









export interface FileTextBody {
  content: string;
  binary: boolean;
  truncated: boolean;
  version?: string;
}




export interface ArtifactFileMetadata {
  size: number;
  presentation: FilePresentation;
}










export type OnboardingStep = "welcome" | "environment" | "profile";
export type FirstActionSurface = "demo" | "project";
export type FirstAction =
  | "starter_click"
  | "typed_prompt"
  | "open_experiment"
  | "open_file"
  | "run_experiment"
  | "create_experiment"
  | "open_settings";

export type UiEvent =
  | { name: "demo_welcome_choice"; choice: "explore_demo" | "create_project" | "dismiss" }
  | { name: "onboarding_step_viewed"; step: OnboardingStep }
  | { name: "demo_experiment_started"; kind: "curated" | "run"; experiment: string }
  | { name: "project_starter_clicked"; slot: number }
  | { name: "first_action"; surface: FirstActionSurface; action: FirstAction }
  | { name: "model_callout"; kind: "release" | "free"; action: "shown" | "opened" | "dismissed"; model: string; harness: string }
  | { name: "model_picked"; section: "free" | "favorites" | "lab" | "older" | "search"; model: string; harness: string; new: boolean; free: boolean }
  | { name: "pane_opened"; pane: WorkspacePane }
  | { name: "announcement"; announcement: string; action: "shown" | "clicked" | "dismissed" };

export type WorkspacePane = "search" | "files" | "artifacts" | "experiments" | "terminal" | "compute" | "side_chat" | "changes" | "subagent" | "active_experiment";





export function harnessModelLabel(model: HarnessModel): string {
  if (!model.id.startsWith("orx-local-")) return model.displayName ? tidyModelName(model.displayName) : modelLabel(model.id);
  const provider = model.displayName?.split(" · ").slice(1).join(" · ").replace(/ \(local\)$/, "");
  const endpoint = provider === "OpenAI-compatible server" || provider === "Custom endpoint" || provider === "Custom Endpoint"
    ? m.local_models_custom_endpoint()
    : provider;
  const label = modelLabel(model.id.replace(/-(?:FP|BF)\d+$/i, ""));
  return endpoint ? `${label} · ${endpoint}` : label;
}



/**
 * Wire id for "send no explicit effort/variant — let the CLI and its own config
 * decide". Must match `REASONING_DEFAULT_ID` in `src/local/harness/options.rs`.
 */
export const REASONING_DEFAULT_ID = "default";

/**
 * The reasoning choices to show for a harness + model, and the id to treat as
 * the default.
 *
 * Per-model metadata wins when present (Codex's per-model tiers, OpenCode's
 * `variants`); otherwise the harness-wide list applies. A model that reports an
 * empty list genuinely has no reasoning control, so the picker is hidden — this
 * is why the absent/empty distinction matters and `?? []` would be wrong.
 */
export function reasoningFor(
  harness: Harness | undefined,
  modelId: string | null | undefined,
): { choices: OptionChoice[]; defaultId: string | null } {
  const model = harness?.models.find((m) => m.id === modelId);
  const choices = model?.reasoningLevels ?? harness?.options?.reasoningLevels ?? [];
  const modelDefault = model?.defaultReasoningLevel;
  const defaultId =
    modelDefault && choices.some((c) => c.id === modelDefault)
      ? modelDefault
      : choices.some((c) => c.id === REASONING_DEFAULT_ID)
        ? REASONING_DEFAULT_ID
        : (harness?.options?.defaultReasoningLevel ?? choices.at(0)?.id ?? null);
  return { choices, defaultId };
}

export const SERVICE_TIER_DEFAULT_ID = "default";

export function serviceTiersFor(
  harness: Harness | undefined,
  modelId: string | null | undefined,
): OptionChoice[] {
  if (harness?.id !== "codex") return [];
  const tiers = harness.models.find((model) => model.id === modelId)?.serviceTiers;
  if (!tiers?.length) return [];
  return [
    { id: SERVICE_TIER_DEFAULT_ID, label: m.service_tier_standard(), description: m.service_tier_default_speed() },
    ...tiers,
  ];
}

export function reconcileServiceTier(
  harness: Harness | undefined,
  modelId: string | null | undefined,
  current: string | null | undefined,
): string | null {
  if (!harness) return current ?? null;
  if (harness.id !== "codex") return null;
  const tiers = harness.models.find((model) => model.id === modelId)?.serviceTiers;
  if (tiers === undefined) return null;
  const choices = serviceTiersFor(harness, modelId);
  if (choices.length === 0) return SERVICE_TIER_DEFAULT_ID;
  return current != null && choices.some((choice) => choice.id === current)
    ? current
    : SERVICE_TIER_DEFAULT_ID;
}

export function reconcileReasoning(
  harness: Harness | undefined,
  modelId: string | null | undefined,
  current: string | null,
): string | null {
  // Harness not resolved yet — detection is async, and it can also fail. "We
  // don't know what this model offers" is not "this model offers nothing", so
  // leave the stored level alone; resetting it here would let a send that races
  // the harness fetch overwrite a deliberate choice.
  if (!harness) return current;
  const { choices, defaultId } = reasoningFor(harness, modelId);
  // A model with no reasoning control: the picker is hidden, so the user can no
  // longer clear a level themselves. Return the sentinel rather than `null` —
  // `null` reads as "no override supplied" and leaves whatever the session row
  // already holds in place, which would keep sending a stale level the model
  // never offered.
  if (choices.length === 0) return REASONING_DEFAULT_ID;
  return current && choices.some((c) => c.id === current) ? current : defaultId;
}



export type ProjectIcon = AgentIcon | { color?: AgentIconColor; file: string };





export type HarnessSetupCommands = SetupCommand;


export interface SkillInfo {
  name: string;
  disabled?: boolean;
  plugin?: string | null;
  harness?: string | null;
  description: string;
  source?: "builtin" | "user" | "project" | "command";
}




const MODEL_WORDS: Record<string, string> = { gpt: "GPT", glm: "GLM", oss: "OSS", deepseek: "DeepSeek", minimax: "MiniMax", longcat: "LongCat", mimo: "MiMo" };

export function modelLabel(id: string): string {
  const last = (id.split("/").pop() ?? id).replace(/^~/, "").replace(/^claude-/, "");
  const words: string[] = [];
  const nums: string[] = [];
  const version = () => {
    if (!nums.length) return;
    const number = nums.splice(0).join(".");
    if (words.at(-1) === "GPT" || words.at(-1) === "GLM") words.push(`${words.pop()}-${number}`);
    else words.push(number);
  };
  for (const part of last.split("-")) {
    if (/^\d+(\.\d+)?$/.test(part)) {
      nums.push(part);
    } else {
      version();
      words.push(MODEL_WORDS[part] ?? (/^\d+b$/.test(part) ? part.toUpperCase() : /^o\d+$/.test(part) ? part : part.charAt(0).toUpperCase() + part.slice(1)));
    }
  }
  version();
  return words.join(" ");
}

export function tidyModelName(name: string): string {
  const [model, ...owner] = name.replace(/[\u200B-\u200D\uFEFF]/g, "").split(" · ");
  const clean = model.replace(/\s+/g, " ").trim();
  if (!/[A-Z ]/.test(clean)) return [modelLabel(clean), ...owner].join(" · ");
  return [clean.split(/(\([^)]*\))/).map((part, index) => index % 2 ? part : part
    .replace(/(?<![A-Z]{2})-(?=[A-Z])|(?<=[a-z])-(?=\d)/g, " ")
    .replace(/(?<![\w-])(?!(?:and|for|the|via|with)\b)[a-z]{3,}\b/g, (word) => MODEL_WORDS[word] ?? word[0].toUpperCase() + word.slice(1))).join(""), ...owner].join(" · ");
}


export interface ToolInput {
  outputFiles?: string[];
  retryOwner?: "native" | "orx";
  attempt?: number;
  maximum?: number | null;
  nextRetryAt?: number | null;
  turnId?: string;
  errorKind?: string;
  cause?: FailureCause | null;
  harness?: HarnessId;
  profile?: string | null;
  recoveryAction?: "retry" | "continue";
  [k: string]: unknown;
}

export type ChatToolState = Omit<WireToolState, "input"> & { input?: ToolInput };

export type ChatPrompt = Omit<WirePrompt, "resolved" | "toolInput" | "swarmSetup"> & {
  resolved: boolean;
  toolInput?: Record<string, unknown>;
  swarmSetup?: SwarmSetupProposal;
};

export interface SwarmProposedAgent extends SwarmAgentConfig {
  role?: string | null;
}

export interface SwarmSetupProposal {
  title: string;
  goal: string;
  kickoffNotes?: string;
  sizingNote?: string;
  agents?: SwarmProposedAgent[];
  computeBackend?: string | null;
  maxConcurrentRuns?: number | null;
  spendLimitUsd?: number | null;
  computeSpendLimitUsd?: number | null;
  timeLimitMs?: number | null;
  autoPostRuns: boolean;
  assignReviewers: boolean;
  revision?: number;
}









export type { ChatShownRun as SwarmShownRun };

export type ChatPart = Omit<WirePart, "state" | "prompt" | "children"> & {
  name?: string;
  mediaType?: string;
  state?: ChatToolState | null;
  prompt?: ChatPrompt | null;
  children?: ChatPart[];
};

export type ChatMessage = Omit<WireMessage, "parts"> & { parts: ChatPart[]; uploadIds?: number[]; submitted?: boolean };
















export interface ChatSessionPatch {
  title?: string;
  archived?: boolean;
  notifyParent?: false;
  planMode?: boolean;
  goal?: string | null;
  agent?: AgentSelection;
  permissionMode?: string;
}

export type NativeChat = NativeChatView & Required<Pick<NativeChatView, "title" | "cwd">>;

export interface ChatSearchParams {
  q: string;
  scope: SearchScope;
  sessionId?: string;
  projectId?: string;
}
export type SidebarChatPage = { sessions: ChatSession[]; next: SidebarChatCursor | null; total?: number; totals?: SidebarTotals };

export interface TurnOptions {
  agent?: AgentSelection;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean;
  reasoningLevel?: string | null;
}






export function timeAgo(ms: number): string {
  const s = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  const format = new Intl.RelativeTimeFormat(getLocale(), { numeric: "always", style: "narrow" });
  if (s < 60) return format.format(-s, "second");
  const minutes = Math.floor(s / 60);
  if (minutes < 60) return format.format(-minutes, "minute");
  const h = Math.floor(minutes / 60);
  if (h < 24) return format.format(-h, "hour");
  return format.format(-Math.floor(h / 24), "day");
}

export function fmtDuration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return m.duration_seconds({ value: fmtNumber(s) });
  const minutes = Math.floor(s / 60);
  if (minutes < 60) return m.duration_minutes({ value: fmtNumber(minutes) });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return m.duration_hours_minutes({ hours: fmtNumber(hours), minutes: fmtNumber(minutes % 60) });
  return m.duration_days_hours({ days: fmtNumber(Math.floor(hours / 24)), hours: fmtNumber(hours % 24) });
}

export function fmtTokens(n: number): string {
  const number = new Intl.NumberFormat(getLocale(), { maximumFractionDigits: 1 });
  if (n < 1000) return number.format(Math.round(n));
  if (n < 999_950) return `${number.format(n / 1000)}k`;
  return `${number.format(n / 1_000_000)}M`;
}

export function shortId(id: string): string {
  return id.length > 10 ? `${id.slice(0, 10)}…` : id;
}

export function backendKind(backend: Run["backend"]): string {
  if (!backend) return "";
  if (typeof backend.kind === "string") return backend.kind;
  if (typeof backend.type === "string") return backend.type;
  return "";
}

export function backendDetail(backend: Run["backend"]): string {
  if (!backend) return "";
  if (typeof backend.flavor === "string" && backend.flavor) return backend.flavor;
  if (typeof backend.manifest === "string" && backend.manifest) return backend.manifest;
  if (backendKind(backend) === "ray_job" || backendKind(backend) === "openresearch_job") return "";
  if (typeof backend.namespace === "string" && backend.namespace) {
    const container = backend.sshContainer;
    if (container && typeof container === "object" && "reference" in container && typeof container.reference === "string") {
      return `${backend.namespace} / ${container.reference}`;
    }
    return backend.namespace;
  }
  return "";
}




export type OpenCodeAnswer = string | number | boolean;


export interface OpenCodeSignIn {
  attempt: string;
  url: string;
  mode: "auto" | "code";
  instructions: string;
}




export interface ShareChoice {
  chats: string[];
  logs: boolean;
  artifacts: boolean;
}

export interface OpenedSharedProject {
  project: Project;
  missingBranches: string[];
}



export type SharedSource = File | string | { link: string };

export type OperationProgress = Pick<Commands["operations.get"]["output"], "phase" | "bytes"> & { totalBytes: number | null };

export function createApi(
  client: WorkspaceClient,
  invalidation: WorkspaceInvalidation,
) {
  const requests = createRequests(client, invalidation);
  return {
    ...createChatApi(client, requests, invalidation),
    ...createFilesApi(client, requests),
    ...createOverleafApi(client, requests),
    ...createProjectsApi(client, requests, invalidation),
    ...createRunsApi(client, requests),
    ...createSwarmsApi(requests),
    ...createAgentsApi(requests),
    ...createComputeApi(requests),
    ...createRemoteApi(client, requests, invalidation),
    ...createSettingsApi(client, requests),
  };
}

export type Api = ReturnType<typeof createApi>;
