import { LogPageUnavailable } from "./logWindow";
import {
  commands,
  type ControlSwarmBody,
  type ResetRequest,
  type ClearLimitRequest,
  type SetK8sSettingsReq,
  type SetVercelReq,
  type SaveSshSettingsReq,
  type SetRaySettingsReq,
  type SetGitSettingsReq,
  type UploadSkillReq,
  type Probe,
  type Connect,
  type SetSlurmSettingsReq,
  type AccountFailureKind,
  type CodeTree as CodeTreeOutput,
  type Commands,
  type CreatedProject,
  type CreateProjectReq,
  type ErrorDetail,
  type FilePresentation,
  type LitSourcesSettings,
  type ProjectFileResponse,
  type ProjectRuns,
  type ProjectView,
  type ProjectWithGit as ProjectWithGitOutput,
  type PublishedProject,
  type ReleaseChannel,
  type SearchScope,
  type SendMessageResult,
  type SidebarTotals,
  type UnlistedCode,
  type DataDirValidation,
  type FailureCause,
  type RemoteInstallPathsInfo,
  type RemoteSessionInfo,
  type RunBannerLevel,
  type EnvRequestVar,
  type AttachmentRef,
  type OrxSource,
  type RespondReq,
  type SetEnvVarReq,
  type TextAnnotation,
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
  ComputeDefault,
  ComputeSettings,
  ComputeTarget,
  ComputeTargetId,
  ConnectionView,
  GpuMachine,
  GpuReport,
  Harness,
  HarnessId,
  HarnessModel,
  HarnessOptions,
  HfSettings,
  HfTokenSource,
  HfValidationStatus,
  Instructions,
  Integration,
  Me,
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
  PlanUsage,
  Preset,
  ProcessSample,
  ProviderView,
  QueuedMessage,
  ReportView,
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
  SystemMetrics,
  UiState,
  UsageLimit,
  UsageReport,
  Instance as GeneratedInstance,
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
  ComputeDefault,
  ComputeSettings,
  ComputeTargetId,
  Harness,
  HarnessId,
  HarnessModel,
  HarnessOptions,
  HfSettings,
  HfTokenSource,
  HfValidationStatus,
  Instructions,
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
  PlanUsage,
  QueuedMessage,
  RestartReq,
  RunStatus,
  SessionWorktree,
  SlurmSettings,
  SshHost,
  SshSettings,
  SwarmAgentConfig,
  SwarmConfig,
  SystemMetrics,
  UiState,
  UsageLimit,
  UsageReport,
};
type RunProjections = { contact?: RunContact | null; monitor?: RunMonitorSummary | null; outcome?: RunOutcome | null };
export type Run = Omit<ApiRun, keyof RunProjections> & RunProjections;
export type Instance = Omit<GeneratedInstance, keyof RunProjections> & RunProjections;
export type LogPage = RunLogPage;
export type ChatReport = ReportView;
export type Swarm = StoredSwarm;
export type SwarmMember = SwarmMemberRow;
export type SwarmQuestion = StoredSwarmQuestion;
export type SwarmPost = StoredSwarmPost;
export type SwarmSpend = Omit<SwarmSpendView, "computeUnpriced" | "computeRunning"> & {
  computeUnpriced?: number;
  computeRunning?: boolean;
};
export type SystemProcessSample = ProcessSample;
export type ComputeGpus = GpuReport;
export type ComputeMachine = GpuMachine;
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

import { ConnectionLostError, type WorkspaceClient } from "./queries/client";
import type { WorkspaceInvalidation } from "./queries/invalidation";

import type { GlobalWorkspace, ProjectWorkspace } from "./workspaceState";
import { m } from "./paraglide/messages.js";
import { getLocale } from "./paraglide/runtime.js";
import { fmtNumber, ltr } from "./i18n";
import type { ChartEdit, ChatShownRun, Flag, RunMonitor, RunMonitorSummary, RunOutcome } from "./runMonitor/types";
import type { LitSource } from "./orxCommand";
export type { LitSource };

export { fmtNumber } from "./i18n";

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

export class FileChangedError extends Error {
  readonly currentVersion: string | null;
  readonly exists: boolean;

  constructor(
    message: string,
    currentVersion: string | null,
    exists: boolean,
  ) {
    super(message);
    this.name = "FileChangedError";
    this.currentVersion = currentVersion;
    this.exists = exists;
  }
}

export type Project = Omit<ProjectView, "icon"> & { icon?: ProjectIcon };




export type RunContact = Exclude<Contact, { type: "live" }>;


export class RejectedResponseError extends Error {}

export class UnconfirmedSendError extends Error {}

export class LookTooSoonError extends RejectedResponseError {
  constructor(message: string, readonly notBefore: number) {
    super(message);
  }
}

export class UnlistedError extends RejectedResponseError {
  constructor(message: string, readonly code: UnlistedCode) {
    super(message);
  }
}

export class FieldErrors extends RejectedResponseError {
  constructor(message: string, readonly fields: Record<string, string[]>) {
    super(message);
  }
}


export type OnboardingSelection = StoredAgentSelection;

export type AgentSelection = StoredAgentSelection;







export interface ChatReportRoute {
  harness: HarnessId;
  profile: string | null;
  model: string;
}

export type ChatReportChoice = { same: true } | ChatReportRoute;




export type CreateProjectResult = Omit<CreatedProject, "project"> & { project: Project };






export type LogIdent = string;





export type CheckoutRoot = "worktree" | "clone" | "branch";

export interface CheckoutRef {
  sessionId?: string;
  ref?: string;
}

const checkoutQuery = (opts: CheckoutRef, params: URLSearchParams = new URLSearchParams()) => {
  if (opts.sessionId) params.set("sessionId", opts.sessionId);
  if (opts.ref) params.set("ref", opts.ref);
  return params;
};

export type ProjectFile = Omit<ProjectFileResponse, "root"> & { root: CheckoutRoot };

export type AbsoluteFile = Omit<ProjectFile, "root">;

export type FileAction =
  { action: "rename"; newName: string } | { action: "duplicate" | "delete" };









export type OverleafResolution = "keep-local" | "take-overleaf";


export type CodeTree = Omit<CodeTreeOutput, "root"> & { root: CheckoutRoot };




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




























export type BuildChannel = "production" | "development";

export type RuntimeInfo =
  | { kind: "local"; version: string; buildChannel: BuildChannel }
  | { kind: "ssh"; version: string; buildChannel: BuildChannel; session: RemoteSessionInfo };

export interface RemoteStopPreview {
  instanceId: string;
  activeTurnCount: number;
  queuedMessageCount: number;
  pendingPermissionCount: number;
  activeRunCount: number;
  attachmentCount: number;
}















export interface ProjectSettings {
  compute?: ComputeDefault;
  agent?: AgentSelection;
  disabledLitSources?: LitSource[];
  slurm?: SlurmDefaults;
  k8sNamespace?: string;
}

export interface SlurmDefaults {
  account?: string;
  partition?: string;
  qos?: string;
}

export type ProjectSettingsEdit = { [Key in Exclude<keyof ProjectSettings, "slurm">]?: ProjectSettings[Key] | null } & { slurm?: SlurmDefaults };




export class OpenResearchAccountError extends Error {
  constructor(public kind: AccountFailureKind, public apiUrl: string, public status: number | null) { super(kind); }
}

export class AlphaXivNotConnectedError extends Error {}




export interface FileTextBody {
  content: string;
  binary: boolean;
  truncated: boolean;
  version?: string;
}

export const FILE_PREVIEW_BYTES = 512 * 1024;

const decodeFileText = (bytes: ArrayBuffer, truncated: boolean): FileTextBody => {
  const view = new Uint8Array(bytes);
  if (view.includes(0)) return { content: "", binary: true, truncated };
  try {
    const decoder = new TextDecoder("utf-8", { fatal: true });
    const content = decoder.decode(view, { stream: truncated });
    return { content, binary: false, truncated };
  } catch {
    return { content: "", binary: true, truncated };
  }
};

const isFilePresentation = (value: string | null): value is FilePresentation =>
  value === "image" || value === "audio" || value === "video" || value === "pdf" ||
  value === "text" || value === "unknown" || value === "download";

export interface ArtifactFileMetadata {
  size: number;
  presentation: FilePresentation;
}


export interface ChatLitSources {
  disabledLitSources: LitSource[] | null;
}




type ProjectWithGit = Omit<ProjectWithGitOutput, "project"> & { project: Project };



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

type UiEvent =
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


export interface ChatToolState {
  status: "running" | "completed" | "error";
  input?: {
    command?: string;
    commandArgv?: string[];
    outputFiles?: string[];
    filePath?: string;
    description?: string;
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
  };
  output?: string;
  error?: string;
  title?: string;
}

export interface ChatQuestionOption {
  label: string;
  description?: string;
}

export interface ChatPrompt {
  nativeChoices?: { id: string; label: string; kind: string }[];
  kind: "plan" | "permission" | "question" | "env" | "instructions" | "swarm_setup";
  resolved: boolean;
  plan?: string;
  synthesized?: boolean;
  tool?: string;
  toolInput?: Record<string, unknown>;
  question?: string;
  header?: string;
  options?: ChatQuestionOption[];
  multiSelect?: boolean;
  planExit?: boolean;
  answers?: string[];
  approved?: boolean;
  note?: string;
  annotations?: TextAnnotation[];
  answeredBy?: string;
  nativeId?: string;
  variables?: EnvRequestVar[];
  instructionsVersion?: string;
  diff?: string;
  swarmSetup?: SwarmSetupProposal;
}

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



export interface ComputeGpu {
  index: number;
  runId: string | null;
  busy: boolean | null;
  utilization: number | null;
  memoryUsedBytes: number | null;
  memoryTotalBytes: number | null;
  powerWatts: number | null;
  temperatureC: number | null;
}









export interface ChatPart {
  id: string;
  type: string; // text | reasoning | tool | prompt | image | steer
  phase?: "commentary" | "final_answer";
  text?: string;
  name?: string;
  mediaType?: string;
  tool?: string;
  state?: ChatToolState;
  prompt?: ChatPrompt;
  children?: ChatPart[];
  orx?: OrxSource;
  sentAt?: number | null;
}


export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  parts: ChatPart[];
  createdAt: number;
  completedAt?: number | null;
  parentId?: string | null;
  uploadIds?: number[];
}

export interface UploadedAttachment {
  fileName: string;
  displayName: string;
  size: number;
}















export interface ChatSessionPatch {
  title?: string;
  archived?: boolean;
  notifyParent?: false;
  planMode?: boolean;
  goal?: string | null;
  agent?: AgentSelection;
  permissionMode?: string;
}

export interface NativeChat {
  harness: HarnessId;
  nativeId: string;
  title: string | null;
  cwd: string | null;
  updatedAt: number;
}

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

export type CitedMessage = { projectId: string | null; sessionId: string; messageId: string; harness: HarnessId | null; preview: string };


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

export interface OperationProgress {
  phase: "downloading" | "unpacking" | "opening" | "preparing" | "uploading";
  bytes: number;
  totalBytes: number | null;
}

interface OperationStatus<T> extends OperationProgress {
  result: T | null;
  error: string | null;
}

export function createApi(
  client: WorkspaceClient,
  invalidation: WorkspaceInvalidation,
) {
  const {
    workspaceScope,
    isCurrentScope,
    replaceWorkspace,
    url,
    request: fetch,
  } = client;
  const { invalidateWrite, invalidateProject, invalidateProjects, invalidateRemote, removeSession, removeProject } = invalidation;

  async function json<T>(res: Response): Promise<T> {
    if (!res.ok) {
      const text = await res.text().catch(() => "");
      let message = text;
      try {
        const parsed: unknown = JSON.parse(text);
        if (typeof parsed === "object" && parsed !== null && "error" in parsed && typeof parsed.error === "string") {
          const detail = parsed as ErrorDetail;
          message = detail.error;
          if (res.status === 409 && "code" in detail && detail.code === "fileChanged")
            throw new FileChangedError(message, detail.currentVersion ?? null, detail.exists);
          if (res.status === 409 && "notBefore" in detail) throw new LookTooSoonError(message, detail.notBefore);
          if (res.status === 400 && "code" in detail && detail.code !== "fileChanged") throw new UnlistedError(message, detail.code);
          if (res.status === 400 && "fields" in detail) throw new FieldErrors(message, detail.fields);
        }
      } catch (error) {
        if (error instanceof FileChangedError || error instanceof RejectedResponseError) throw error;
      }
      const ErrorType = res.status >= 400 && res.status < 500 ? RejectedResponseError : Error;
      throw new ErrorType(message || `HTTP ${res.status}`);
    }
    const data = await (res.json() as Promise<T>);
    if (!isCurrentScope(workspaceScope()))
      throw new DOMException("Workspace changed", "AbortError");
    return data;
  }

  const get = <T>(url: string, signal?: AbortSignal) => fetch(url, { signal }).then((r) => json<T>(r));
  async function write(
    url: string,
    init: RequestInit,
    invalidate?: (scope: ReturnType<typeof workspaceScope>) => void,
  ): Promise<Response> {
    const scope = workspaceScope();
    const response = await fetch(url, init);
    if (!isCurrentScope(scope)) throw new DOMException("Workspace changed", "AbortError");
    if (response.ok || response.status === 409) invalidate?.(scope);
    return response;
  }
  const writeJson = <T>(method: string, url: string, body?: unknown, invalidate?: (scope: ReturnType<typeof workspaceScope>) => void) =>
    write(url, {
      method,
      headers: body === undefined ? {} : { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    }, invalidate).then((r) => json<T>(r));

  function request<K extends keyof typeof commands>(
    name: K,
    params: Commands[K]["params"],
    input: Commands[K]["input"],
    init: { signal?: AbortSignal; keepalive?: boolean } = {},
  ): Promise<Response> {
    const { method, path: template, query: inQuery = false }: { method: string; path: string; query?: boolean } = commands[name];
    const entries = (value: unknown): [string, unknown][] => (typeof value === "object" && value !== null ? Object.entries(value) : []);
    const values = new Map(entries(params));
    const path = template.replace(/\{\*?(\w+)\}/g, (_, key: string) => {
      const value = values.get(key);
      if (typeof value !== "string" && typeof value !== "number") throw new Error(`${template} needs ${key}`);
      return encodeURIComponent(value);
    });
    const invalidate = (scope: ReturnType<typeof workspaceScope>) => invalidateWrite(name, params, scope);
    if (inQuery || method === "GET" || method === "DELETE") {
      const query = new URLSearchParams();
      for (const [key, value] of entries(input)) {
        if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") query.set(key, String(value));
      }
      const target = query.size ? `${path}?${query}` : path;
      if (method === "GET") return fetch(target, { signal: init.signal });
      return write(target, { method, ...init }, invalidate);
    }
    return write(path, {
      method,
      ...init,
      headers: input === null ? {} : { "content-type": "application/json" },
      body: input === null ? undefined : JSON.stringify(input),
    }, invalidate);
  }

  const checkout = (opts: CheckoutRef) => ({ sessionId: opts.sessionId || null, ref: opts.ref || null });

  const call = <K extends keyof typeof commands>(
    name: K,
    params: Commands[K]["params"],
    input: Commands[K]["input"],
    signal?: AbortSignal,
  ) => request(name, params, input, { signal }).then((r) => json<Commands[K]["output"]>(r));

  const projectFileUrl = (
    projectId: string,
    path: string,
    opts: CheckoutRef = {},
  ) =>
    url(
      `/api/projects/${projectId}/file/raw?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
    );

  const absoluteFileUrl = (path: string) =>
    url(`/api/files/abs/raw?path=${encodeURIComponent(path)}`);

  const viewPath = (path: string) => path.split("/").map(encodeURIComponent).join("/");

  const projectFileViewUrl = (projectId: string, path: string, opts: CheckoutRef = {}) => {
    const root = opts.ref ? `ref:${opts.ref}` : opts.sessionId ? `session:${opts.sessionId}` : "checkout";
    return url(`/api/projects/${projectId}/view/${encodeURIComponent(root)}/${viewPath(path)}`);
  };

  const artifactViewUrl = (projectId: string, path: string) =>
    url(`/api/projects/${projectId}/view/artifacts/${viewPath(path)}`);

  const absoluteFileViewUrl = (path: string) =>
    url(`/api/files/abs/view/${viewPath(path)}`);

  const overleafUploadUrl = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    url(
      `/api/projects/${projectId}/file/overleaf/upload?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
    );

  function trackioRunUrl(trackio: ProjectRuns | undefined, runId: string, embed?: { theme: string }) {
    if (!trackio?.dashboardUrl || !trackio.runs.includes(runId)) return null;
    const query = new URLSearchParams({ project: trackio.project, runs: runId });
    if (trackio.dashboardSign) query.set("__sign", trackio.dashboardSign);
    if (embed) {
      query.set("sidebar", "hidden");
      query.set("navbar", "hidden");
      query.set("__theme", embed.theme);
    }
    return `${trackio.dashboardUrl}/?${query}`;
  }

  const artifactUrl = (projectId: string, path: string) =>
    url(
      `/api/projects/${projectId}/files/file?path=${encodeURIComponent(path)}`,
    );

  const runImageUrl = (runId: string, path: string, version: string) =>
    url(`/api/runs/${encodeURIComponent(runId)}/media?path=${encodeURIComponent(path)}&v=${encodeURIComponent(version)}`);

  const chatAttachmentUrl = (name: string) =>
    url(`/api/chat/attachments/${name.split("/").map(encodeURIComponent).join("/")}`);

  const uploadChatAttachment = (
    file: File,
    opts: { onProgress?: (loaded: number, total: number) => void; signal?: AbortSignal } = {},
  ): Promise<UploadedAttachment> =>
    new Promise((resolve, reject) => {
      if (opts.signal?.aborted) {
        reject(new DOMException("Upload aborted", "AbortError"));
        return;
      }
      const target = url(`/api/chat/attachments?name=${encodeURIComponent(file.name)}`);
      const xhr = new XMLHttpRequest();
      const abort = () => xhr.abort();
      opts.signal?.addEventListener("abort", abort, { once: true });
      const unsubscribe = client.subscribeReplacement(abort);
      const cleanup = () => {
        opts.signal?.removeEventListener("abort", abort);
        unsubscribe();
      };
      xhr.open("POST", target);
      xhr.setRequestHeader("Content-Type", file.type || "application/octet-stream");
      xhr.upload.onprogress = (event) => {
        const total = event.lengthComputable && event.total > 0 ? event.total : file.size;
        opts.onProgress?.(Math.min(event.loaded, total), total);
      };
      xhr.onload = () => {
        cleanup();
        if (xhr.status >= 200 && xhr.status < 300) {
          try {
            resolve(JSON.parse(xhr.responseText) as UploadedAttachment);
          } catch {
            reject(new Error(m.chat_attachment_upload_failed({ name: ltr(file.name) })));
          }
          return;
        }
        let message = "";
        try {
          const parsed = JSON.parse(xhr.responseText) as { error?: string };
          if (typeof parsed.error === "string") message = parsed.error;
        } catch {
          message = xhr.responseText.trim();
        }
        const ErrorType = xhr.status >= 400 && xhr.status < 500 ? RejectedResponseError : Error;
        reject(new ErrorType(message || `HTTP ${xhr.status}`));
      };
      xhr.onerror = () => {
        cleanup();
        reject(new ConnectionLostError(m.request_connection_lost()));
      };
      xhr.onabort = () => {
        cleanup();
        reject(new DOMException("Upload aborted", "AbortError"));
      };
      xhr.send(file);
    });

  const listProjects = (signal?: AbortSignal) =>
    call("projects.list", null, null, signal).then((r) => r.projects as Project[]);

  const listProjectActivity = (signal?: AbortSignal) =>
    call("projects.activity", null, null, signal).then((r) => r.activity);

  const getUiState = (signal?: AbortSignal) => call("settings.uiState.get", null, null, signal);

  const getModelFeed = (signal?: AbortSignal) => call("modelFeed", null, null, signal);

  const getAnnouncement = (signal?: AbortSignal) =>
    call("announcement.get", null, null, signal).then(({ announcement }) => announcement ?? null);

  const dismissAnnouncement = (id: string) => call("announcement.dismiss", null, { id });

  const getProjectUiState = (projectId: string, signal?: AbortSignal) =>
    call("projects.uiState.get", { id: projectId }, null, signal).then((r) => r as ProjectWorkspace | null);

  const saveProjectUiState = (projectId: string, state: ProjectWorkspace, keepalive = false) =>
    request("projects.uiState.set", { id: projectId }, state, { keepalive }).then((r) => json<ProjectWorkspace>(r));
  const saveGlobalWorkspace = (workspace: GlobalWorkspace, keepalive = false) =>
    request("settings.uiState.set", null, { workspace }, { keepalive }).then((r) => json<UiState>(r));

  const updateUiState = (body: {
    workspace?: GlobalWorkspace;
    tourCompleted?: boolean;
    preferredAgent?: AgentSelection;
    nestedDelegation?: boolean;
    opencodeFreeModels?: boolean;
    opencodeReviewModel?: string;
    favoriteModels?: string[];
    hiddenModels?: string[];
    hiddenAgents?: string[];
    modelSectionOrder?: string[];
    collapsedModelSections?: string[];
    runBanner?: RunBannerLevel;
    runWatching?: boolean;
    statusForNewChats?: boolean;
    keepResearching?: boolean;
    seenNudges?: string[];
    machineIcon?: AgentIcon | null;
    machineNames?: Record<string, string>;
  }) => call("settings.uiState.set", null, body);

  const completeOnboarding = (selection: OnboardingSelection) =>
    call("onboarding.complete", null, selection).then((r) => r as { project: Project; selection: OnboardingSelection });

  const getProjectPathStatus = (path = "", signal?: AbortSignal) =>
    call("projectPath.status", null, { path: path || null }, signal);

  const installGit = () => call("git.install", null, null);

  const pickProjectFolder = () =>
    call("projectPath.pick", null, null).then((result) => result.path ?? null);

  const createProject = (body: CreateProjectReq) =>
    call("projects.create", null, body) as Promise<CreateProjectResult>;

  const searchPapers = (q: string, signal?: AbortSignal) =>
    call("papers.search", null, { q }, signal).then((r) => r.papers);

  const githubAccount = (signal?: AbortSignal) => call("github.account", null, null, signal);
  const githubOrganizations = (signal?: AbortSignal) => call("github.organizations", null, null, signal);

  const githubProjectRepoPreview = (name: string, signal?: AbortSignal) =>
    call("github.projectRepoPreview", null, { name }, signal);

  const repoAccess = (owner: string, repo: string, signal?: AbortSignal) =>
    call("github.repoAccess", null, { owner, repo }, signal);

  const resolvePaper = (id: string, signal?: AbortSignal) =>
    call("papers.resolve", null, { id }, signal).then((r) => r.paper);

  const createScratchProject = () =>
    call("projects.createScratch", null, null).then((r) => r.project as Project);

  const moveChatToProject = (sessionId: string, body: { name: string; path: string; project?: string; scratch?: boolean }) =>
    call("chats.moveToProject", { id: sessionId }, body) as Promise<{ pending: true } | { pending: false; project: Project }>;

  const cancelChatProjectMove = (sessionId: string, requestedAt?: number) =>
    call("chats.cancelProjectMove", { id: sessionId }, { requestedAt }).then(() => undefined);

  const updateProject = (projectId: string, body: { runCommand?: string; name?: string; icon?: ProjectIcon | null }) =>
    call("projects.update", { id: projectId }, body).then((r) => r.project as Project);

  const prewarmStarterPrompts = (body: {
    name: string;
    paperId?: string;
    path?: string;
    locale: string;
    starterAgent?: Pick<AgentSelection, "harness" | "model" | "profile">;
  }) => call("projects.prewarmStarterPrompts", null, body);

  const getProjectStarterPrompts = (
    projectId: string,
    harness: HarnessId,
    model: string | null,
    locale: string,
    profile: string | null,
    signal?: AbortSignal,
  ) =>
    call("projects.starterPrompts", { id: projectId }, { harness, model: model || null, profile: profile || null, locale }, signal);

  const deleteProject = (projectId: string, deleteArtifacts = false) =>
    call("projects.delete", { id: projectId }, { deleteArtifacts }).then((r) => {
      removeProject(projectId);
      return r.artifactsError ?? undefined;
    });

  const listExperiments = (projectId: string, signal?: AbortSignal) =>
    call("experiments.list", { id: projectId }, null, signal).then((r) => r.experiments);

  const getSessionExperiments = (sessionId: string, signal?: AbortSignal) =>
    call("chats.experiments", { id: sessionId }, null, signal).then((r) => r.experiments as SessionExperiment[]);

  const deleteExperiment = (id: string) =>
    call("experiments.delete", { id }, null);
  const setExperimentArchived = (id: string, direction: "ancestors" | "descendants" | "only", archived: boolean) =>
    call("experiments.archive", { id }, { direction, archived });

  const listRuns = (projectId: string, signal?: AbortSignal) =>
    call("runs.byProject", { id: projectId }, {}, signal).then((r) => r.runs as Run[]);

  const listInstances = () =>
    call("instances.list", null, null).then((r) => r.instances as Instance[]);

  const cancelRun = (runId: string) =>
    call("runs.cancel", { id: runId }, null).then(() => undefined);

  const cleanupRun = (runId: string) =>
    call("runs.cleanup", { id: runId }, null).then(() => undefined);

  const abandonRun = (runId: string) => call("runs.abandon", { id: runId }, null) as Promise<Run>;

  async function fetchLogPage(runId: string, start: number, end: number, ident: LogIdent | null, signal?: AbortSignal): Promise<LogPage> {
    const response = await request("runs.log", { id: runId }, { start, end, ident }, { signal });
    if (response.status === 503) {
      const body: unknown = await response.clone().json().catch(() => null);
      if (typeof body === "object" && body !== null && "since" in body && typeof body.since === "number" && "contact" in body && (body.contact === "unreachable" || body.contact === "needs_auth")) {
        const host = "host" in body && typeof body.host === "string" ? body.host : null;
        throw new LogPageUnavailable(host, body.since, body.contact);
      }
    }
    return json<LogPage>(response);
  }

  const listEngineHosts = (signal?: AbortSignal) => call("compute.hosts", null, null, signal);

  const retryEngineHost = (alias: string) => call("compute.retryHost", { alias }, null);

  const getRunDiff = (runId: string, signal?: AbortSignal) => call("runs.diff", { id: runId }, null, signal);

  const getExperimentDiff = (experimentId: string, signal?: AbortSignal) =>
    call("experiments.diff", { id: experimentId }, null, signal);

  const getProjectFile = (projectId: string, path: string, opts: CheckoutRef = {}, signal?: AbortSignal) =>
    call("files.get", { id: projectId }, { path, ...checkout(opts) }, signal) as Promise<ProjectFile>;

  const getAbsoluteFile = (path: string, signal?: AbortSignal) =>
    call("files.absolute", null, { path }, signal) as Promise<AbsoluteFile>;

  const saveProjectFile = (
    projectId: string,
    path: string,
    content: string,
    opts: { sessionId?: string; expectedVersion: string },
  ) =>
    call("files.write", { id: projectId }, { path, content, sessionId: opts.sessionId, expectedVersion: opts.expectedVersion });

  const manageProjectFile = (
    projectId: string,
    path: string,
    action: FileAction,
    opts: { sessionId?: string } = {},
  ) =>
    call("files.manage", { id: projectId }, { path, ...action, sessionId: opts.sessionId });

  const openFileInEditor = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("files.open", { id: projectId }, { path, sessionId: opts.sessionId });

  const getFileManager = (locale: string, signal?: AbortSignal) =>
    call("fileManager", null, { locale }, signal);

  const revealFileInManager = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("files.reveal", { id: projectId }, { path, sessionId: opts.sessionId });

  const getLatexEngine = (signal?: AbortSignal) => call("latex.engine", null, null, signal);

  const compileLatex = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("latex.compile", { id: projectId }, { path, sessionId: opts.sessionId });

  const getOverleafSettings = (signal?: AbortSignal) =>
    call("overleaf.settings", null, null, signal);

  const saveOverleafToken = (token: string) =>
    call("overleaf.setToken", null, { token });

  const deleteOverleafToken = () =>
    call("overleaf.deleteToken", null, null);

  const saveOverleafSession = (session: string, opts: { host?: string } = {}) =>
    call("overleaf.setSession", null, { session, host: opts.host });

  const deleteOverleafSession = () =>
    call("overleaf.deleteSession", null, null);

  const importOverleafSession = (opts: { host?: string } = {}) =>
    call("overleaf.importSession", null, { host: opts.host });

  const startOverleafLive = (
    projectId: string,
    path: string,
    opts: { sessionId?: string; retry?: boolean } = {},
  ) =>
    call("overleaf.startLive", { id: projectId }, { path, sessionId: opts.sessionId, retry: opts.retry });

  const stopOverleafLive = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("overleaf.stopLive", { id: projectId }, { path, sessionId: opts.sessionId || null });

  const getOverleafState = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
    signal?: AbortSignal,
  ) => call("overleaf.link", { id: projectId }, { path, sessionId: opts.sessionId || null }, signal);

  const linkOverleaf = (
    projectId: string,
    path: string,
    opts: { project: string; sessionId?: string },
  ) =>
    call("overleaf.linkProject", { id: projectId }, { path, project: opts.project, sessionId: opts.sessionId });

  const unlinkOverleaf = (projectId: string, path: string, opts: { sessionId?: string } = {}) =>
    call("overleaf.unlink", { id: projectId }, { path, sessionId: opts.sessionId || null });

  const syncOverleaf = (
    projectId: string,
    path: string,
    opts: { sessionId?: string; resolve?: Record<string, OverleafResolution> } = {},
  ) =>
    call("overleaf.sync", { id: projectId }, { path, sessionId: opts.sessionId, resolve: opts.resolve });

  const getOverleafStatus = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
    signal?: AbortSignal,
  ) =>
    call("overleaf.status", { id: projectId }, { path, sessionId: opts.sessionId || null }, signal);

  const getCodeTree = (projectId: string, opts: CheckoutRef = {}, signal?: AbortSignal) =>
    call("projects.codeTree", { id: projectId }, checkout(opts), signal);

  const getSessionWorktree = (sessionId: string, signal?: AbortSignal) =>
    call("chats.worktree", { id: sessionId }, null, signal);

  const getHfSettings = (signal?: AbortSignal) => call("settings.hf", null, null, signal);

  const saveHfToken = (token: string) => call("settings.setHf", null, { token });
  const saveHfNamespace = (namespace: string | null) => call("settings.setHfNamespace", null, { namespace });

  const getTinkerSettings = (signal?: AbortSignal) => call("settings.tinker", null, null, signal);
  const saveTinkerKey = (key: string) => call("settings.setTinker", null, { key });

  const getUpdateStatus = (signal?: AbortSignal) => call("update.status", null, null, signal);

  const getUsage = (chat: string | null, signal?: AbortSignal) =>
    request("usage.get", null, { chat }, { signal }).then((r) => r.status === 404 ? null : json<UsageReport>(r));

  const refreshUsage = () => call("usage.refresh", null, {}).then(() => undefined);

  const resetUsage = (body: ResetRequest) =>
    call("usage.reset", null, body).then((r) => r.outcome);

  const clearUsageLimit = (body: ClearLimitRequest) =>
    call("usage.limit.clear", null, body).then(() => undefined);

  const getPendingWork = (signal?: AbortSignal) => call("pendingWork.get", null, null, signal);

  const getBuildNotes = (signal?: AbortSignal) => call("update.notes", null, null, signal);

  const applyUpdate = () => call("update.apply", null, null);

  const restartApp = (stop: RestartReq) => call("update.restart", null, stop);

  const setAutoUpdate = (enabled: boolean) => call("update.auto", null, { enabled });

  const setReleaseChannel = (channel: ReleaseChannel) => call("update.channel", null, { channel });

  const installCli = (force = false) => call("update.installCli", null, { force });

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

  const getEnvVars = (projectId?: string, signal?: AbortSignal) =>
    call("settings.env.get", null, { projectId }, signal);

  const setEnvVar = (change: SetEnvVarReq) => call("settings.env.set", null, change);

  const deleteEnvVar = (key: string, projectId?: string) => call("settings.env.delete", { key }, { projectId });

  const getDataDir = (signal?: AbortSignal) => call("settings.dataDir.get", null, null, signal);

  const validateDataDir = (path: string): Promise<DataDirValidation> => call("settings.dataDir.validate", null, { path });

  const setDataDir = (path: string) =>
    call("settings.dataDir.set", null, { path }).then((result) => { replaceWorkspace(); return result; });

  const moveDataDir = (path: string) =>
    call("settings.dataDir.move", null, { path });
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

  const listRemoteHosts = (signal?: AbortSignal) =>
    call("remote.hosts", null, null, signal).then((r) => r.hosts);

  const addRemoteHost = (command: string, keepMatched: boolean) =>
    call("remote.addHost", null, { command, keepMatched }).then((r) => r.host);

  const updateRemoteHost = (host: string, command: string) => call("remote.updateHost", { host }, { command });

  const removeRemoteHost = (host: string) => call("remote.removeHost", { host }, null);

  const getSshMasterStatus = (host: string, signal?: AbortSignal) =>
    call("settings.sshMaster", null, { host }, signal);

  const getRuntime = (signal?: AbortSignal) => get<RuntimeInfo>("/_orx/runtime", signal);

  const listRemoteSessions = (signal?: AbortSignal) =>
    call("remote.sessions", null, null, signal).then((r) => r.sessions);

  const createRemoteSession = (
    host: string,
    uiPreferences: { theme: string | null; locale: string | null },
  ) => call("remote.createSession", null, { host, uiPreferences });

  const reconnectRemoteSession = (id: string) => call("remote.reconnect", { id }, null);

  const updateRemoteSession = (id: string) => call("remote.update", { id }, null);

  const disconnectRemoteSession = (id: string) => call("remote.disconnect", { id }, null);

  const installRemoteSession = (paths: RemoteInstallPathsInfo) =>
    writeJson<RemoteSessionInfo>("POST", "/_orx/install", paths, invalidateRemote);

  const reconnectCurrentRemote = () => writeJson<RemoteSessionInfo>("POST", "/_orx/reconnect", undefined, invalidateRemote);

  const updateCurrentRemote = () => writeJson<RemoteSessionInfo>("POST", "/_orx/update", undefined, invalidateRemote);

  const disconnectCurrentRemote = () => writeJson<RemoteSessionInfo>("POST", "/_orx/disconnect", undefined, invalidateRemote);

  const startCurrentRemoteHost = () => writeJson<RemoteSessionInfo>("POST", "/_orx/start-host", undefined, invalidateRemote);

  const getRemoteStopPreview = () => get<RemoteStopPreview>("/_orx/stop-host");

  const stopCurrentRemoteHost = (preview: RemoteStopPreview) =>
    writeJson<{ accepted: boolean }>("POST", "/_orx/stop-host", {
      expectedInstanceId: preview.instanceId,
      expectedPreview: {
        activeTurnCount: preview.activeTurnCount,
        queuedMessageCount: preview.queuedMessageCount,
        pendingPermissionCount: preview.pendingPermissionCount,
        activeRunCount: preview.activeRunCount,
        attachmentCount: preview.attachmentCount,
      },
    }, invalidateRemote);

  const getSlurmSettings = (signal?: AbortSignal) => call("settings.slurm", null, null, signal);

  const saveSlurmSettings = (body: SetSlurmSettingsReq) => call("settings.setSlurm", null, body);

  const getRaySettings = (signal?: AbortSignal) => call("settings.ray", null, null, signal);

  const saveRaySettings = (body: SetRaySettingsReq) =>
    call("settings.setRay", null, body);

  const rayPreflight = (address?: string) =>
    call("settings.rayPreflight", null, { address: address ?? null });

  const getTrackioRuns = (projectId: string, signal?: AbortSignal) =>
    call("trackio.projectRuns", { id: projectId }, null, signal);

  const getTrackioRunMetrics = (projectId: string, runId: string, signal?: AbortSignal) =>
    call("trackio.runMetrics", { id: projectId, run: runId }, null, signal);

  const trackioPreflight = () => call("trackio.preflight", null, null);

  const getComputeSettings = (projectId?: string, signal?: AbortSignal) =>
    call("settings.compute", null, { projectId }, signal);

  const setComputeDefault = (body: {
    backend: ComputeTargetId | null;
    flavor?: string | null;
  }) => call("settings.setComputeDefault", null, body);

  const getProjectSettings = (projectId: string, signal?: AbortSignal) =>
    call("projects.settings", { id: projectId }, null, signal) as Promise<ProjectSettings>;

  const updateProjectSettings = (projectId: string, edit: ProjectSettingsEdit) =>
    call("projects.updateSettings", { id: projectId }, edit) as Promise<ProjectSettings>;

  const getPublicNetwork = (signal?: AbortSignal) => call("settings.network", null, null, signal);

  const getLocalMachine = (signal?: AbortSignal) => call("settings.local", null, null, signal);

  const getOpenResearchAccount = async (signal?: AbortSignal) => {
    const result = await call("account.openresearch", null, null, signal);
    if ("failure" in result) throw new OpenResearchAccountError(result.failure.kind, result.failure.apiUrl, result.failure.status ?? null);
    return result;
  };

  async function alphaXiv<T>(pending: Promise<Response>): Promise<T> {
    const response = await pending;
    if (response.status === 401) throw new AlphaXivNotConnectedError();
    return json<T>(response);
  }
  const getAlphaXivMe = (signal?: AbortSignal) => alphaXiv<Me>(request("alphaxiv.me", null, null, { signal }));
  const getAlphaXivFolders = (signal?: AbortSignal) => alphaXiv<AlphaXivFolder[]>(request("alphaxiv.folders", null, null, { signal }));
  const getAlphaXivPapers = (folder: string | null, cursor: string | null, search?: string, signal?: AbortSignal) =>
    alphaXiv<AlphaXivPage>(request("alphaxiv.papers", null, { folder: folder || null, cursor: cursor || null, search: search || null }, { signal }));

  const logoutOpenResearch = () => call("account.openresearch.logout", null, null);
  const addOpenResearchSshKey = () => call("settings.addOpenresearchSshKey", null, null);

  const getOpenResearchSettings = (signal?: AbortSignal) =>
    call("settings.openresearch", null, null, signal);

  const getArtifacts = (projectId: string, signal?: AbortSignal) =>
    call("artifacts.list", { id: projectId }, null, signal);

  const deleteArtifact = (projectId: string, path: string) =>
    call("artifacts.delete", { id: projectId }, { path });

  const manageArtifactFile = (projectId: string, path: string, action: FileAction) =>
    call("artifacts.manage", { id: projectId }, { path, ...action });

  const revealArtifactInManager = (projectId: string, path: string) =>
    call("artifacts.reveal", { id: projectId }, { path });

  const saveArtifactFile = (
    projectId: string,
    path: string,
    content: string,
    opts: { expectedVersion: string },
  ) =>
    call("artifacts.write", { id: projectId }, { path, content, expectedVersion: opts.expectedVersion });

  const getArtifactFileText = (
    projectId: string,
    path: string,
    signal?: AbortSignal,
  ): Promise<FileTextBody | null> => {
    return fetch(artifactUrl(projectId, path), { signal,
      headers: { Range: `bytes=0-${FILE_PREVIEW_BYTES - 1}` },
    }).then((r) => {
      if (r.status === 404) return null;
      const version = r.headers.get("x-openresearch-version") ?? undefined;
      if (r.status === 416 && r.headers.get("content-range") === "bytes */0") {
        return { content: "", binary: false, truncated: false, version };
      }
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const total = Number(r.headers.get("content-range")?.split("/").pop());
      return r.arrayBuffer().then((bytes) => {
        const body = decodeFileText(bytes, Number.isFinite(total) && total > bytes.byteLength);
        return !body.truncated && !body.binary && version ? { ...body, version } : body;
      });
    });
  };

  const getArtifactFileMetadata = (
    projectId: string,
    path: string,
    signal?: AbortSignal,
  ): Promise<ArtifactFileMetadata | null> =>
    fetch(artifactUrl(projectId, path), { signal, method: "HEAD" }).then((r) => {
      if (r.status === 404) return null;
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const presentation = r.headers.get("x-openresearch-presentation");
      return {
        size: Number(r.headers.get("content-length")) || 0,
        presentation: isFilePresentation(presentation) ? presentation : "download",
      };
    });

  const getGitSettings = () => call("settings.git.get", null, null);

  const saveGitSettings = (body: SetGitSettingsReq) => call("settings.git.set", null, body);

  const getLitSources = (signal?: AbortSignal) => call("settings.litSources.get", null, null, signal);

  const setLitSources = (body: LitSourcesSettings) => call("settings.litSources.set", null, body);

  const getChatLitSources = (sessionId: string, signal?: AbortSignal) =>
    call("chats.litSources.get", { id: sessionId }, null, signal) as Promise<ChatLitSources>;

  const setChatLitSources = (sessionId: string, disabledLitSources: LitSource[] | null) =>
    call("chats.litSources.set", { id: sessionId }, { disabledLitSources }) as Promise<ChatLitSources>;

  const getProjectDefaults = (signal?: AbortSignal) => call("settings.projects.get", null, null, signal);

  const setProjectDefaults = (
    githubForNewProjects: boolean,
    githubDefaultPromptSeen?: boolean,
  ) =>
    call("settings.projects.set", null, {
      githubForNewProjects,
      ...(githubDefaultPromptSeen === undefined ? {} : { githubDefaultPromptSeen }),
    });

  const allowClaudeRootFullAccess = () =>
    call("harnesses.claude.allowRootFullAccess", null, null);

  const getProjectGitStatus = (projectId: string, signal?: AbortSignal) =>
    call("projects.git", { id: projectId }, null, signal);

  const initializeProjectGit = (projectId: string) =>
    call("projects.initGit", { id: projectId }, null);

  const enableProjectGithub = (projectId: string, organization?: string) =>
    call("projects.github.enable", { id: projectId }, organization ? { organization } : {}) as Promise<ProjectWithGit>;

  const disableProjectGithub = (projectId: string) =>
    call("projects.github.disable", { id: projectId }, null) as Promise<ProjectWithGit>;

  const pushProjectGithub = (projectId: string) =>
    call("projects.github.push", { id: projectId }, null) as Promise<ProjectWithGit>;

  async function shareProject(projectId: string, options: ShareChoice) {
    const res = await write(`/api/projects/${encodeURIComponent(projectId)}/share`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(options),
    });
    if (!res.ok) return json<never>(res);
    const header = res.headers.get("x-orx-share");
    const summary: unknown = header ? JSON.parse(decodeURIComponent(header)) : null;
    const skipped = typeof summary === "object" && summary !== null && "skipped" in summary && Array.isArray(summary.skipped)
      ? summary.skipped.filter((path: unknown): path is string => typeof path === "string")
      : [];
    const fileName = decodeURIComponent(/filename="([^"]+)"/.exec(res.headers.get("content-disposition") ?? "")?.[1] ?? "project.orx");
    return { file: await res.blob(), fileName, skipped };
  }

  const getProjectLink = (projectId: string, signal?: AbortSignal) =>
    call("projects.link", { id: projectId }, null, signal);

  async function followOperation<T extends object>(started: T | { operationId: string }, invalidate: (scope: ReturnType<typeof workspaceScope>) => void, onProgress?: (progress: OperationProgress) => void): Promise<T> {
    if (!("operationId" in started)) return started;
    const scope = workspaceScope();
    let missed = 0;
    for (;;) {
      let status: OperationStatus<T>;
      try {
        status = await (call("operations.get", { id: started.operationId }, null) as Promise<OperationStatus<T>>);
        missed = 0;
      } catch (error) {
        if (!(error instanceof ConnectionLostError || error instanceof TypeError)) throw error;
        if (++missed > 3) throw error instanceof TypeError ? new ConnectionLostError(m.request_connection_lost(), { cause: error }) : error;
        await new Promise((resolve) => setTimeout(resolve, 1000 * missed));
        continue;
      }
      if (status.error !== null) throw new Error(status.error);
      if (status.result !== null) {
        if (isCurrentScope(scope)) invalidate(scope);
        return status.result;
      }
      onProgress?.(status);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }

  const publishProject = async (projectId: string, options: ShareChoice, onProgress?: (progress: OperationProgress) => void) => {
    type Published = { sharedProject: PublishedProject; skipped: string[] };
    const invalidate = (scope: ReturnType<typeof workspaceScope>) => invalidateProject(projectId, scope);
    const started = await writeJson<Published | { operationId: string }>("POST", `/api/projects/${encodeURIComponent(projectId)}/publish?background=true`, options, invalidate);
    return followOperation(started, invalidate, onProgress);
  };

  const getPublicProject = (slug: string, signal?: AbortSignal) =>
    call("sharedProjects.get", { slug }, null, signal);

  const importSharedProject = async (path: string, source: SharedSource, onProgress?: (progress: OperationProgress) => void) => {
    const url = `/api/projects/import?path=${encodeURIComponent(path)}&background=true`;
    type Started = OpenedSharedProject | { operationId: string };
    const start = () => {
      if (typeof source === "string") return writeJson<Started>("POST", `${url}&file=${encodeURIComponent(source)}`, undefined, invalidateProjects);
      if (!(source instanceof File)) return writeJson<Started>("POST", `${url}&shared=${encodeURIComponent(source.link)}`, undefined, invalidateProjects);
      return write(url, {
        method: "POST",
        headers: { "content-type": "application/octet-stream" },
        body: source,
      }, invalidateProjects).then((r) => json<Started>(r));
    };
    return followOperation(await start(), invalidateProjects, onProgress);
  };

  const getTelemetry = (signal?: AbortSignal) => call("settings.telemetry.get", null, null, signal);

  const getBugReports = (signal?: AbortSignal) => call("settings.bugReports.get", null, null, signal);

  const setBugReports = (linear: boolean) => call("settings.bugReports.set", null, { linear });

  const setTelemetry = (enabled: boolean) => call("settings.telemetry.set", null, { enabled });

  const captureUiEvent = (event: UiEvent): void => {
    void call("telemetry.event", null, event).catch(() => {});
  };

  const reportLocale = (locale: string, signal?: AbortSignal) => call("telemetry.locale", null, { locale }, signal);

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
    if (!response.ok) await json(response);
  });
  const testAcpHarness = (definition: Omit<AcpDefinition, "id">) =>
    call("harnesses.acp.test", null, definition);
  const setChatConfiguration = (sessionId: string, optionId: string, value: string) =>
    call("chats.configure", { id: sessionId }, { optionId, value });

  const getSkills = (signal?: AbortSignal, harness?: string, projectId?: string) =>
    call("skills.list", null, { harness: harness || null, project: projectId || null }, signal);

  const getSkillContent = (name: string, projectId?: string, signal?: AbortSignal, harness?: string | null) =>
    call("skills.get", { name }, { project: projectId || null, harness: harness || null }, signal).then((r) => r.content);

  const listLatexTemplates = (signal?: AbortSignal) =>
    call("latexTemplates.list", null, null, signal).then((r) => r.templates);

  const uploadLatexTemplate = (body: UploadSkillReq) =>
    call("latexTemplates.upload", null, body).then((r) => r.template);

  const deleteLatexTemplate = (name: string) =>
    call("latexTemplates.delete", null, { name });

  const listUserSkills = (signal?: AbortSignal) =>
    call("userSkills.list", null, null, signal);

  const uploadUserSkill = (req: UploadSkillReq) =>
    call("userSkills.upload", null, req).then((r) => r.skill);

  const deleteUserSkill = (name: string) =>
    call("userSkills.delete", null, { name });

  const getUserSkillContent = (name: string) =>
    call("userSkills.get", { name }, null).then((r) => r.content);

  const getInstructions = (signal?: AbortSignal) => call("settings.instructions.get", null, null, signal);

  const saveInstructions = (content: string, baseVersion: string) =>
    call("settings.instructions.save", null, { content, baseVersion });

  const updateUserSkill = (name: string, content: string) =>
    call("userSkills.update", { name }, { content }).then((r) => r.skill);

  const listChatSessions = (projectId: string, signal?: AbortSignal) =>
    call("chats.list", null, { projectId }, signal).then((r) => r.sessions as ChatSession[]);

  const listNativeChats = (signal?: AbortSignal) =>
    call("chats.native.list", null, null, signal).then((r) => r.chats as NativeChat[]);

  const importNativeChat = (projectId: string, chat: NativeChat) =>
    call("chats.native.import", null, {
      projectId,
      harness: chat.harness,
      nativeId: chat.nativeId,
      title: chat.title,
    }).then((r) => r.session);

  const listAllChatSessions = (signal?: AbortSignal) =>
    call("chats.list", null, { scope: "all" }, signal).then((r) => r.sessions as ChatSession[]);

  const searchChatMessages = (query: ChatSearchParams, cursor: string | null, signal?: AbortSignal) => {
    return call("search", null, { q: query.q, scope: query.scope, sessionId: query.sessionId || null, projectId: query.projectId || null, cursor: cursor || null }, signal);
  };

  const listSidebarChatSessions = (filter: "active" | "archived" | "all", before: SidebarChatCursor | null, signal?: AbortSignal) => {
    const query = {
      scope: "sidebar",
      archived: filter === "all" ? null : filter === "archived",
      beforeUpdatedAt: before?.updatedAt ?? null,
      beforeId: before?.id ?? null,
    };
    return call("chats.list", null, query, signal) as Promise<SidebarChatPage>;
  };

  const createChatSession = (
    projectId: string,
    harness: HarnessId,
    opts: TurnOptions & { profile?: string | null; disabledLitSources?: LitSource[] } = {},
  ) =>
    call("chats.create", null, { projectId, harness, ...opts }).then((r) => r.session);

  const getChatSession = (sessionId: string) =>
    call("chats.get", { id: sessionId }, null).then((r) => r.session);

  const closeProjectTerminal = (projectId: string, terminalId: string) =>
    call("projects.terminals.close", { id: projectId, terminal_id: terminalId }, null);
  const deleteChatSession = (sessionId: string) =>
    call("chats.delete", { id: sessionId }, null).then((result) => { removeSession(sessionId); return result; });

  const patchChatSession = (sessionId: string, changes: ChatSessionPatch) =>
    call("chats.update", { id: sessionId }, changes).then((r) => r.session);

  const citedMessage = (cited: string) => call("chats.citedMessage", { cited }, null) as Promise<CitedMessage>;

  const openSideChat = (sessionId: string, agent?: AgentSelection) =>
    call("chats.openSide", { id: sessionId }, { agent }).then((r) => r.session);

  const getChatMessages = (sessionId: string, signal?: AbortSignal) =>
    call("chats.messages", { id: sessionId }, null, signal).then((r) => ({
      messages: r.messages as ChatMessage[],
      queued: r.queued,
      activeLeafId: r.activeLeafId ?? null,
    }));

  const cancelQueuedMessage = (sessionId: string, itemId: string) =>
    call("chats.queue.cancel", { id: sessionId, itemId }, null);

  const retryQueuedMessage = (sessionId: string, itemId: string) =>
    call("chats.queue.retry", { id: sessionId, itemId }, null);

  const editQueuedMessage = (sessionId: string, itemId: string, text: string) =>
    call("chats.queue.edit", { id: sessionId, itemId }, { text });

  const steerQueuedMessage = (sessionId: string, itemId: string) =>
    call("chats.queue.steer", { id: sessionId, itemId }, null);

  const sendChatMessage = (
    sessionId: string,
    text: string,
    clientTurnId: string,
    opts: TurnOptions = {},
    attachments?: AttachmentRef[],
    annotations?: TextAnnotation[],
    mode?: "steer" | "queue",
  ) => {
    const message = {
      text,
      clientTurnId,
      model: opts.model,
      serviceTier: opts.serviceTier,
      permissionMode: opts.permissionMode,
      planMode: opts.planMode,
      reasoningLevel: opts.reasoningLevel,
      attachments,
      annotations,
      mode,
    };
    const sent = opts.agent
      ? call("chats.takeOver", { id: sessionId }, { agent: opts.agent, ...message })
      : call("chats.send", { id: sessionId }, message);
    return sent.catch((error: unknown) => {
      if (error instanceof RejectedResponseError) throw error;
      throw new UnconfirmedSendError(error instanceof Error ? error.message : String(error), { cause: error });
    });
  };

  /** A positive result confirms admission; absence does not prove rejection. */
  const getChatSubmission = (sessionId: string, clientTurnId: string) =>
    call("chats.submission", { id: sessionId, client_id: clientTurnId }, null, AbortSignal.timeout(15_000))
      .then((r) => r.accepted)
      .catch((error: unknown) => error instanceof RejectedResponseError ? false : undefined);

  const awaitChatSubmission = async (sessionId: string, clientTurnId: string, active: () => boolean) => {
    let delay = 500;
    while (active()) {
      const accepted = await getChatSubmission(sessionId, clientTurnId);
      if (!active()) return;
      if (accepted !== undefined) return accepted;

      await new Promise((resolve) => setTimeout(resolve, delay));
      delay = Math.min(delay * 2, 5_000);
    }
  };

  const compactChatSession = (sessionId: string) =>
    call("chats.compact", { id: sessionId }, null) as Promise<{ message: ChatMessage }>;

  const runShellCommand = (sessionId: string, command: string) =>
    call("chats.shell", { id: sessionId }, { command }) as Promise<{ message: ChatMessage }>;

  const recoverChatTurn = (
    sessionId: string,
    turnId: string,
    action: "retry" | "continue",
    opts: TurnOptions = {},
  ) =>
    call("chats.recoverTurn", { id: sessionId, turnId }, { action, ...opts }) as Promise<{ ok: boolean; turn: SendMessageResult }>;

  const resumeChat = (sessionId: string, opts: TurnOptions = {}) =>
    call("chats.resume", { id: sessionId }, opts);

  const forkChatTurn = (sessionId: string, messageId: string, text?: string) =>
    call("chats.fork", { id: sessionId }, { messageId, text });

  const selectChatBranch = (sessionId: string, leafId: string) =>
    call("chats.selectBranch", { id: sessionId }, { leafId });

  const interruptChat = (sessionId: string) =>
    call("chats.interrupt", { id: sessionId }, null);

  const stopResearch = (sessionId: string) =>
    call("chats.stopResearch", { id: sessionId }, null);

  const setChatLimitTimer = (sessionId: string, stopped: boolean) =>
    call("chats.setLimitTimer", { id: sessionId }, { stopped });

  const stopAndArchiveChat = (sessionId: string) =>
    call("chats.stopAndArchive", { id: sessionId }, null);

  const stopBackgroundTask = (sessionId: string, taskId: string) =>
    call("chats.stopBackground", { id: sessionId, task: taskId }, null);

  const respondChat = (sessionId: string, answer: RespondReq) =>
    call("chats.respond", { id: sessionId }, answer);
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

  const listChatActiveRuns = (signal?: AbortSignal) =>
    call("chats.activeRuns", null, null, signal) as Promise<ChatActiveRun[]>;

  const listChatShownRuns = async (signal?: AbortSignal) => {
    const response = await request("chats.shownRuns", null, { includeFailures: true }, { signal });
    if (response.status === 404) return null;
    const data = await json<ChatShownRun[] | { runs: ChatShownRun[]; failedSessions: string[] }>(response);
    return Array.isArray(data) ? { runs: data } : data;
  };

  const getChatReport = async (sessionId: string, signal?: AbortSignal): Promise<ChatReport | null | false> => {
    const response = await request("chats.report", { id: sessionId }, null, { signal });
    if (response.status === 404) return false;
    return json<ChatReport | null>(response);
  };

  const listChatReportModels = (sessionId: string, signal?: AbortSignal) =>
    call("chats.report.models", { id: sessionId }, null, signal).then((r) => r.models);

  const chooseChatReportModel = (sessionId: string, choice: ChatReportChoice) =>
    call("chats.report.setModel", { id: sessionId }, choice);

  const setChatReportEnabled = (sessionId: string, enabled: boolean) =>
    call("chats.report.setEnabled", { id: sessionId }, { enabled });

  const markChatReportRead = (sessionId: string, version: number) =>
    call("chats.report.markRead", { id: sessionId }, { version });

  const refreshChatReport = (sessionId: string) =>
    call("chats.report.refresh", { id: sessionId }, null);

  const getRunMonitor = (runId: string, signal?: AbortSignal) =>
    get<RunMonitor>(`/api/runs/${encodeURIComponent(runId)}/monitor`, signal);

  const editRunChart = ({ runId, viewFrom }: Pick<RunMonitor, "runId" | "viewFrom">, block: number, edit: ChartEdit) => {
    const scope = workspaceScope();
    return writeJson<unknown>("PATCH", `/api/runs/${encodeURIComponent(runId)}/view/chart`, {
      markup: viewFrom.markup, isDefault: viewFrom.isDefault, block, edit,
    }).finally(() => {
      if (!isCurrentScope(scope)) return;
      const { queryClient } = client;
      for (const [queryKey, data] of queryClient.getQueriesData<RunMonitor>({ queryKey: [...scope, "getRunMonitor"] })) {
        if (data?.viewFrom.experimentId === viewFrom.experimentId) {
          void queryClient.invalidateQueries({ queryKey, exact: true });
        }
      }
    });
  };

  const chooseRunFlag = (runId: string, choice: { flagId: string; choice: "stop" | "keep" | "ask"; requestId: string }) =>
    call("runs.flag", { id: runId }, choice) as Promise<{ flag: Flag; run: Run }>;

  const lookNow = (runId: string) =>
    call("runs.look", { id: runId }, null);

  const dismissShownRun = (sessionId: string, runId: string) =>
    call("chats.dismissShownRun", { id: sessionId, run_id: runId }, null);

  const getSubagentTranscript = (sessionId: string, partId: string, signal?: AbortSignal) =>
    call("chats.subagent", { id: sessionId }, { partId }, signal) as Promise<ChatPart | null>;

  const listProjectSwarms = (projectId: string, signal?: AbortSignal) =>
    call("swarms.list", { id: projectId }, null, signal).then((r) => r.swarms);

  const createSwarm = (
    projectId: string,
    body: { sessionId?: string; sourceSessionId?: string; title?: string; goal: string; config: SwarmConfig },
  ) => call("swarms.create", { id: projectId }, body) as Promise<SwarmDetail>;

  const getSwarm = (swarmId: string, signal?: AbortSignal) =>
    call("swarms.get", { id: swarmId }, null, signal) as Promise<SwarmDetail>;

  const getSessionSwarm = (sessionId: string, signal?: AbortSignal) =>
    (call("chats.swarm", { id: sessionId }, null, signal) as Promise<SwarmDetail | { swarm: null }>).then(
      (r) => (r.swarm ? r : null),
    );

  const postSwarmMessage = (swarmId: string, body: { body: string; replyTo?: number | null }) =>
    call("swarms.post", { id: swarmId }, body).then((r) => r.post);

  const markSwarmRead = (swarmId: string, postId: number) =>
    call("swarms.markRead", { id: swarmId }, { postId });

  const controlSwarm = (
    swarmId: string,
    action: "pause" | "resume" | "stop" | "limits",
    options?: Omit<ControlSwarmBody, "action">,
  ) =>
    call("swarms.control", { id: swarmId }, { action, ...options }) as Promise<SwarmDetail>;

  const switchSwarmMemberAgent = (swarmId: string, memberId: string, agent: AgentSelection) =>
    call("swarms.switchMemberAgent", { id: swarmId, member_id: memberId }, { agent }) as Promise<SwarmDetail>;

  const controlSwarmCheckin = (
    swarmId: string,
    action: "now" | "pause" | "resume" | "set_interval" | "ensure",
    intervalMs?: number,
  ) =>
    call("swarms.checkin", { id: swarmId }, {
      action,
      ...(intervalMs !== undefined ? { intervalMs } : {}),
    }) as Promise<SwarmDetail>;

  const answerSwarmQuestion = (
    swarmId: string,
    questionId: string,
    body: { answers?: string[]; note?: string },
  ) =>
    call("swarms.answerQuestion", { id: swarmId, question_id: questionId }, body).then((r) => r.question);

  const getSystemMetrics = () =>
    call("system.metrics", null, null);

  const getComputeGpus = (backend: string, signal?: AbortSignal) =>
    request("compute.gpus", null, { backend }, { signal })
      .then((r) => r.status === 404 ? null : json<Commands["compute.gpus"]["output"]>(r));

  return {
    projectFileUrl,
    projectFileViewUrl,
    absoluteFileUrl,
    absoluteFileViewUrl,
    overleafUploadUrl,
    trackioRunUrl,
    artifactUrl,
    artifactViewUrl,
    runImageUrl,
    chatAttachmentUrl,
    uploadChatAttachment,
    listProjects,
    listProjectActivity,
    getUiState,
    getProjectUiState,
    saveProjectUiState,
    saveGlobalWorkspace,
    updateUiState,
    completeOnboarding,
    getProjectPathStatus,
    installGit,
    pickProjectFolder,
    createProject,
    searchPapers,
    githubAccount,
    githubOrganizations,
    githubProjectRepoPreview,
    repoAccess,
    resolvePaper,
    updateProject,
    createScratchProject,
    moveChatToProject,
    cancelChatProjectMove,
    prewarmStarterPrompts,
    getProjectStarterPrompts,
    deleteProject,
    listExperiments,
    getSessionExperiments,
    deleteExperiment,
    setExperimentArchived,
    listRuns,
    listInstances,
    cancelRun,
    cleanupRun,
    abandonRun,
    fetchLogPage,
    listEngineHosts,
    retryEngineHost,
    getRunDiff,
    getExperimentDiff,
    getProjectFile,
    getAbsoluteFile,
    saveProjectFile,
    manageProjectFile,
    openFileInEditor,
    getFileManager,
    revealFileInManager,
    getLatexEngine,
    compileLatex,
    getOverleafSettings,
    saveOverleafToken,
    deleteOverleafToken,
    saveOverleafSession,
    deleteOverleafSession,
    importOverleafSession,
    startOverleafLive,
    stopOverleafLive,
    getOverleafState,
    linkOverleaf,
    unlinkOverleaf,
    syncOverleaf,
    getOverleafStatus,
    getCodeTree,
    getSessionWorktree,
    getHfSettings,
    saveHfToken,
    saveHfNamespace,
    getTinkerSettings,
    saveTinkerKey,
    getUpdateStatus,
    getUsage,
    refreshUsage,
    resetUsage,
    clearUsageLimit,
    getPendingWork,
    getBuildNotes,
    applyUpdate,
    restartApp,
    setAutoUpdate,
    setReleaseChannel,
    installCli,
    getK8sSettings,
    saveK8sSettings,
    getModalSettings,
    saveModalToken,
    getVercelSettings,
    getVercelScopes,
    saveVercelSetup,
    getEnvVars,
    setEnvVar,
    deleteEnvVar,
    getDataDir,
    validateDataDir,
    setDataDir,
    moveDataDir,
    getSshSettings,
    saveSshHost,
    saveSshDefault,
    testSshExecution,
    getSshConfig,
    saveSshConfig,
    getSshMasterStatus,
    addComputeHost,
    removeComputeHost,
    listRemoteHosts,
    addRemoteHost,
    updateRemoteHost,
    removeRemoteHost,
    getRuntime,
    listRemoteSessions,
    createRemoteSession,
    reconnectRemoteSession,
    updateRemoteSession,
    disconnectRemoteSession,
    installRemoteSession,
    reconnectCurrentRemote,
    updateCurrentRemote,
    disconnectCurrentRemote,
    startCurrentRemoteHost,
    getRemoteStopPreview,
    stopCurrentRemoteHost,
    getSlurmSettings,
    saveSlurmSettings,
    getRaySettings,
    saveRaySettings,
    rayPreflight,
    getTrackioRuns,
    getTrackioRunMetrics,
    trackioPreflight,
    getComputeSettings,
    setComputeDefault,
    getProjectSettings,
    updateProjectSettings,
    getLocalMachine,
    getPublicNetwork,
    getOpenResearchSettings,
    getOpenResearchAccount,
    getAlphaXivMe,
    getAlphaXivFolders,
    getAlphaXivPapers,
    logoutOpenResearch,
    addOpenResearchSshKey,
    getArtifacts,
    deleteArtifact,
    manageArtifactFile,
    revealArtifactInManager,
    saveArtifactFile,
    getArtifactFileText,
    getArtifactFileMetadata,
    getGitSettings,
    saveGitSettings,
    getLitSources,
    setLitSources,
    getChatLitSources,
    setChatLitSources,
    getProjectDefaults,
    setProjectDefaults,
    allowClaudeRootFullAccess,
    getProjectGitStatus,
    initializeProjectGit,
    enableProjectGithub,
    disableProjectGithub,
    pushProjectGithub,
    shareProject,
    getProjectLink,
    publishProject,
    getPublicProject,
    importSharedProject,
    getTelemetry,
    setTelemetry,
    getBugReports,
    setBugReports,
    captureUiEvent,
    reportLocale,
    getHarnessSetupCommands,
    getHarnesses,
    listAcpHarnesses,
    listAcpPresets,
    saveAcpHarness,
    removeAcpHarness,
    saveAcpKey,
    removeHarnessInstall,
    testAcpHarness,
    setChatConfiguration,
    getSkills,
    getSkillContent,
    listLatexTemplates,
    uploadLatexTemplate,
    deleteLatexTemplate,
    listUserSkills,
    uploadUserSkill,
    deleteUserSkill,
    getUserSkillContent,
    updateUserSkill,
    getInstructions,
    saveInstructions,
    listChatSessions,
    listNativeChats,
    importNativeChat,
    listAllChatSessions,
    searchChatMessages,
    listSidebarChatSessions,
    createChatSession,
    getChatSession,
    deleteChatSession,
    closeProjectTerminal,
    patchChatSession,
    citedMessage,
    openSideChat,
    getChatMessages,
    cancelQueuedMessage,
    retryQueuedMessage,
    steerQueuedMessage,
    editQueuedMessage,
    sendChatMessage,
    getChatSubmission,
    awaitChatSubmission,
    compactChatSession,
    runShellCommand,
    recoverChatTurn,
    resumeChat,
    forkChatTurn,
    selectChatBranch,
    interruptChat,
    setChatLimitTimer,
    stopAndArchiveChat,
    stopResearch,
    stopBackgroundTask,
    respondChat,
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
    getModelFeed,
    getAnnouncement,
    dismissAnnouncement,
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
    listChatActiveRuns,
    listChatShownRuns,
    getChatReport,
    setChatReportEnabled,
    listChatReportModels,
    chooseChatReportModel,
    refreshChatReport,
    markChatReportRead,
    getRunMonitor,
    editRunChart,
    dismissShownRun,
    lookNow,
    chooseRunFlag,
    getSubagentTranscript,
    listProjectSwarms,
    createSwarm,
    getSwarm,
    getSessionSwarm,
    postSwarmMessage,
    markSwarmRead,
    controlSwarm,
    switchSwarmMemberAgent,
    controlSwarmCheckin,
    answerSwarmQuestion,
    getSystemMetrics,
    getComputeGpus,
  };
}

export type Api = ReturnType<typeof createApi>;
