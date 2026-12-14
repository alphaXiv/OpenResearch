import { LogPageUnavailable } from "./logWindow";
import { commands, type Commands, type ProjectView } from "./api.gen";

import { ConnectionLostError, type WorkspaceClient } from "./queries/client";
import type { WorkspaceInvalidation } from "./queries/invalidation";

import type { GlobalWorkspace, ProjectWorkspace } from "./workspaceState";
import { m } from "./paraglide/messages.js";
import { getLocale } from "./paraglide/runtime.js";
import { fmtNumber } from "./i18n";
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

export interface Experiment {
  id: string;
  projectId: string;
  parentExperimentId?: string | null;
  slug: string;
  branchName: string;
  title?: string | null;
  description?: string | null;
  runCommand: string;
  agentStatus: string;
  createdAt: number;
  updatedAt: number;
  chatSessionId?: string | null;
  archived: boolean;
}

export interface SessionExperiment {
  experiment: Experiment;
  projectName: string;
  currentRun: (Pick<Run, "status" | "createdAt" | "endedAt" | "contact" | "cancelling" | "cancelUnconfirmed" | "host" | "lostReason"> & { cancelRequested: boolean }) | null;
}

export type RunStatus = "submitting" | "starting" | "running" | "done" | "failed" | "cancelled" | "lost";

export type RunContact =
  | { type: "unreachable" | "needs_auth"; since: number; cause: string }
  | { type: "unreconciled"; since: number; detail: string }
  | { type: "stopping"; since: number; count: number };

export interface Run {
  id: string;
  experimentId: string;
  projectId: string;
  status: RunStatus;
  backend?: Record<string, unknown> | null;
  command?: string | null;
  commitSha?: string | null;
  resultMarkdown?: string | null;
  createdAt: number;
  updatedAt: number;
  startedAt?: number | null;
  endedAt?: number | null;
  exitCode?: number | null;
  contact: RunContact | null;
  cancelling: boolean;
  cancelUnconfirmed?: number[] | null;
  waitingReason?: string | null;
  cancelError?: string | null;
  lostReason: string | null;
  host: string | null;
  noticeError?: string | null;
  chatSessionId?: string | null;
  logCollection?: "pending" | "failed";
  logCollectionError?: string;
  monitor?: RunMonitorSummary | null;
  outcome?: RunOutcome | null;
}

export class RejectedResponseError extends Error {}

export class LookTooSoonError extends RejectedResponseError {
  constructor(message: string, readonly notBefore: number) {
    super(message);
  }
}

export class UnlistedError extends RejectedResponseError {
  constructor(message: string, readonly code: "unreachable" | "needsKey" | "noModels") {
    super(message);
  }
}

export class FieldErrors extends RejectedResponseError {
  constructor(message: string, readonly fields: Record<string, string[]>) {
    super(message);
  }
}

export interface ProjectActivity {
  projectId: string;
  activeAgents: number;
  totalAgents: number;
  runningExperiments: number;
  totalExperiments: number;
  lastMessageAt: number | null;
  lastActivityAt: number;
}

export interface OnboardingSelection {
  harness: HarnessId;
  profile?: string | null;
  model: string | null;
  serviceTier?: string | null;
  permissionMode: string | null;
  reasoningLevel: string | null;
}

export type AgentSelection = OnboardingSelection;

export interface UiState {
  workspace: GlobalWorkspace | null;
  onboardingCompleted: boolean;
  tourCompleted: boolean;
  preferredAgent: AgentSelection | null;
  nestedDelegation: boolean;
  opencodeFreeModels: boolean;
  runWatching?: boolean;
  statusForNewChats?: boolean;
  opencodeReviewModel: string | null;
  favoriteModels: string[];
  hiddenModels: string[];
  hiddenAgents: string[];
  modelSectionOrder: string[];
  collapsedModelSections: string[];
  runBanner?: RunBannerLevel;
  seenNudges?: string[];
  createdAt?: number | null;
  machineIcon?: AgentIcon | null;
  machineNames?: Record<string, string>;
}

export interface ModelFeed {
  featured: { model: string }[];
  nudge: ModelNudge | null;
  releases?: Record<string, string>;
}

export interface Announcement {
  id: string;
  message: string;
  link?: { label: string; url: string };
  until?: string;
}

export interface ModelNudge {
  id: string;
  model: string;
  kind: "new" | "trial";
  until?: string;
  message?: string;
  colors: { from: string; to: string; icon?: string };
}

export type RunBannerLevel = "line" | "strip";

export interface ChatReport {
  body: string | null;
  version?: number | null;
  read?: boolean;
  updatedAt: number | null;
  enabled: boolean;
  needsModel: { same: boolean } | null;
  writing: boolean;
  error: { message: string; at: number } | null;
}

export interface ChatReportRoute {
  harness: HarnessId;
  profile: string | null;
  model: string;
}

export type ChatReportChoice = { same: true } | ChatReportRoute;


export interface ProjectPathStatus {
  gitVersion: string | null;
  gitInstallable?: boolean;
  resolvedPath: string | null;
  exists: boolean | null;
  directory: boolean | null;
  empty: boolean | null;
  initialized: boolean | null;
  gitState?: "notRepository" | "unborn" | "ready" | "detached" | "invalid" | null;
  githubOwner?: string | null;
  githubRepo?: string | null;
}

export interface NewProject {
  name: string;
  path: string;
  runCommand?: string;
  paperId?: string;
  cloneUrl?: string;
  creationMode?: "blank" | "folder" | "paper";
  createFolder?: boolean;
  requireNewFolder?: boolean;
  initializeGit?: boolean;
  githubSyncEnabled?: boolean;
  locale?: string;
  starterAgent?: Pick<AgentSelection, "harness" | "model" | "profile">;
}

export interface CreateProjectResult {
  project: Project;
  githubPublicationError: string | null;
}

export interface PaperHit {
  paperId: string;
  title: string;
  snippet?: string | null;
}

export interface ResolvedPaper {
  paperId: string;
  title?: string | null;
  authors?: string[];
  publishedAt?: number;
  repoUrl?: string | null;
  repoStars?: number | null;
}

export interface StarterPrompt {
  title: string;
  prompt: string;
}

export interface ProjectStarterPrompts {
  prompts: StarterPrompt[] | null;
  blank: boolean;
}

export interface Instance extends Run {
  projectName?: string;
}

export type LogIdent = string;

export type LogPage =
  | {
    kind: "data";
    ident: LogIdent;
    start: number;
    data: string;
    eof: boolean;
    len: number | null;
    kept: [number, number][];
  }
  | { kind: "reset"; info: { ident: LogIdent; len: number } | null };

export type HostStatus = "idle" | "connecting" | "live" | "backoff" | "needs_auth";

export interface EngineHost {
  alias: string;
  root: string;
  status: HostStatus;
  class: "key" | "interactive" | null;
  sinceMs: number;
  nextRetryMs: number | null;
  cause: string | null;
}

export interface DiffPayload {
  diff: string;
  truncated: boolean;
  bytesRead: number;
  byteLimit: number;
}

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

export interface ProjectFile {
  path: string;
  content: string;
  truncated: boolean;
  binary: boolean;
  notFound: boolean;
  root: CheckoutRoot;
  presentation: FilePresentation;
  version?: string | null;
}

export type AbsoluteFile = Omit<ProjectFile, "root">;

export type FileAction =
  { action: "rename"; newName: string } | { action: "duplicate" | "delete" };

export interface FileActionResult {
  ok: boolean;
  path: string;
}

export interface LatexEngine {
  engine: string | null;
  hint: string | null;
  installCommand: string | null;
}

export interface LatexCompileResult {
  ok: boolean;
  pdfPath: string | null;
  engine: string;
  note: string | null;
  hadErrors: boolean;
  log: string;
}

export interface OverleafLink {
  projectId: string;
  host: string;
  url: string;
}

export interface OverleafState {
  hasToken: boolean;
  hasSession: boolean;
  link: OverleafLink | null;
}

export interface OverleafSettings {
  hasToken: boolean;
  hasSession: boolean;
}

export interface OverleafLiveStatus {
  state: "connecting" | "live" | "stopped";
  error: string | null;
  needsSession: boolean;
  note: string | null;
}

export interface OverleafLive {
  key: string;
  status: OverleafLiveStatus | null;
}

export type OverleafResolution = "keep-local" | "take-overleaf";

export interface OverleafSyncResult {
  ok: boolean;
  pulled: string[];
  pushed: string[];
  conflicts: string[];
  note: string | null;
}

export interface CodeTree {
  root: CheckoutRoot;
  path?: string;
  branch: string | null;
  entries: string[];
  truncated: boolean;
}

export type ChangedStatus = "added" | "modified" | "deleted" | "renamed" | "untracked";

export interface ChangedFile {
  path: string;
  status: ChangedStatus;
  oldPath?: string;
}

export interface SessionWorktree {
  exists: boolean;
  branch?: string | null;
  baselineBranch?: string;
  baseSha?: string;
  files?: ChangedFile[];
  diff?: DiffPayload;
}

export const githubBranchUrl = (owner: string, repo: string, branch: string) =>
  `https://github.com/${owner}/${repo}/tree/${branch
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;

export type HfTokenSource = "env" | "openresearchEnv" | "hfCache";
export type HfValidationStatus = "missing" | "valid" | "invalid" | "unreachable";

export interface HfSettings {
  configured: boolean;
  source: HfTokenSource | null;
  maskedToken: string | null;
  validationStatus: HfValidationStatus;
  validationError: string | null;
  username: string | null;
  jobsWrite: boolean | null;
  sourceStaging: boolean | null;
  sourceStagingError: string | null;
  namespace?: string | null;
  namespaceSource?: "env" | "syncedEnv" | null;
  namespaceError?: string | null;
  orgs?: { name: string; plan: string | null; canPay: boolean | null; role: string | null }[];
}

export interface TinkerSettings {
  maskedKey: string | null;
  validationStatus: "missing" | "valid" | "invalid" | "billingRequired";
  processEnv: boolean;
}

export type InstallChannel =
  | "installer"
  | "app-bundle"
  | "appimage"
  | "portable"
  | "cargo"
  | "homebrew"
  | "nix"
  | "unknown";
export type ReleaseChannel = "stable" | "canary";

export interface Changes {
  features: number;
  fixes: number;
  other: number;
}

export interface BuildNotes {
  base: string;
  commits: string[];
}

export type AfterQuit = "reports" | "continues" | "needsApp";

export interface PendingAgent {
  projectId: string;
  project: string | null;
  sessionId: string;
  sideParentId: string | null;
  harness: HarnessId;
  title: string | null;
  resumesAfterRestart: boolean;
}

export interface PendingRun {
  projectId: string;
  project: string | null;
  experimentId: string;
  runId: string;
  sessionId: string | null;
  name: string;
  backend: string | null;
  afterQuit: AfterQuit;
}

export interface PendingWork {
  agents: PendingAgent[];
  runs: PendingRun[];
}

export interface UpdateStatus {
  current: string;
  latest: string | null;
  latestTag: string | null;
  channel: InstallChannel;
  releaseChannel: ReleaseChannel;
  releaseChannelsAvailable: boolean;
  waitingForStable: boolean;
  waitingForCanary: boolean;
  selfUpdates: boolean;
  autoUpdate: boolean;
  envDisabled: boolean;
  updateAvailable: boolean;
  changes: Changes | null;
  installedVersion: string | null;
  installedTag: string | null;
  restartRequired: boolean;
  canRestart: boolean;
  instance: string;
  build: string;
}

export interface InstalledCli {
  link: string;
  dir: string;
  target: string;
  onPath: boolean;
  alreadyCurrent: boolean;
}

export interface K8sPreflight {
  kubectlFound: boolean;
  reachable: boolean;
  canCreateJobs: boolean;
  canPatchJobs: boolean;
  error?: string;
}

export interface K8sSettings {
  configured: boolean;
  contexts: string[];
  currentContext: string | null;
  context: string | null;
  namespace: string;
  preflight: K8sPreflight;
}

export type ModalTokenSource = "env" | "syncedEnv" | "modalToml";

export interface ModalSettings {
  tokenConfigured: boolean;
  tokenSource: ModalTokenSource | null;
  maskedTokenId: string | null;
  maskedTokenSecret: string | null;
  processEnv: boolean;
}

export type VercelPlan = "hobby" | "pro" | "enterprise";

export interface VercelScopes {
  teams: { id: string; name: string; plan: VercelPlan | null }[];
  teamId: string;
  projects: { id: string; name: string }[];
}

export interface VercelSettings {
  configured: boolean;
  processEnv: boolean;
  oidc: boolean;
  maskedToken: string | null;
  projectId: string | null;
  scopes: VercelScopes | null;
  error: string | null;
}

export interface EnvVar {
  key: string;
  maskedValue: string;
  value?: string | null;
  description?: string | null;
  inProcessEnv: boolean;
}

export interface EnvSettings {
  vars: EnvVar[];
  projectVars?: EnvVar[];
}

export interface EnvVarChange {
  key: string;
  value?: string;
  description?: string;
  projectId?: string;
}

export type DataDirSource = "env" | "config" | "xdg" | "default";

export interface DataDirSettings {
  current: string;
  defaultPath: string;
  isDefault: boolean;
  source: DataDirSource;
}

export interface DataDirValidation {
  ok: boolean;
  error?: string;
  treeBytes?: number;
  freeBytes?: number;
  sameFilesystem?: boolean;
}

export interface SshHost {
  container?: string | null;
  host: string;
  saved?: boolean;
  hostname?: string;
  user?: string;
  port?: string;
  identityFile?: string;
  command?: string;
  lastTest?: SshPreflight;
}

export interface SshSettings { hosts: SshHost[]; defaultHost: string | null }
export interface SshExecutionPreflight extends SshPreflight {
  container: { reference: string; ready: boolean; error: string | null } | null;
}

export interface SshConfigFile {
  path: string;
  content: string;
}

export type RemoteSessionStatus =
  | "connecting"
  | "needsInstall"
  | "needsUpdate"
  | "needsLocalUpdate"
  | "applying"
  | "connected"
  | "restarting"
  | "reconnecting"
  | "disconnected";

export interface RemoteInstallPaths {
  binary: string;
  database: string;
  cache: string;
}

export interface RemoteSessionInfo {
  id: string;
  host: string;
  user: string | null;
  status: RemoteSessionStatus;
  version: string | null;
  buildId: string | null;
  gatewayUrl: string;
  error: string | null;
  repairCommand: string | null;
  installPaths: RemoteInstallPaths | null;
  uiPreferences: { theme: string | null; locale: string | null };
  canStartNewHost: boolean;
}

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

export interface SshPreflight {
  reachable: boolean;
  toolsFound: boolean;
  missingTools?: string[];
  error: string | null;
  testedAt: number;
}

export interface SlurmSettings {
  host: string | null;
  partition: string | null;
  account: string | null;
  qos?: string | null;
  timeLimit: string | null;
  cpusPerTask: number | null;
  mem: string | null;
  sbatchArgs?: string[];
  requestOneTask?: boolean;
  hosts: SshHost[];
}

export interface SlurmPreflight {
  reachable: boolean;
  slurmFound: boolean;
  toolsFound: boolean;
  partitions: string[];
  error: string | null;
}

export interface RaySettings {
  address: string | null;
  resolvedAddress: string;
  source: string;
}

export interface RayPreflight {
  reachable: boolean;
  address: string;
  rayVersion: string | null;
  error: string | null;
}

export interface TrackioRuns {
  dashboardUrl: string | null;
  project: string;
  runs: string[];
  dashboardSign: string | null;
}

export interface TrackioPoint {
  step: number;
  value: number;
}

export interface TrackioMetric {
  name: string;
  first: TrackioPoint;
  last: TrackioPoint;
  series: TrackioPoint[];
}

export interface TrackioRunMetrics {
  metrics: TrackioMetric[];
  errors: string[];
}

export interface TrackioPreflight {
  reachable: boolean;
  version: string | null;
  writeAccess: boolean | null;
  error: string | null;
  spaceStage: string | null;
}

export type ComputeTargetId =
  | "local"
  | "tinker"
  | "hf"
  | "modal"
  | "k8s"
  | "ssh"
  | "slurm"
  | "ray"
  | "vercel"
  | "openresearch";

export interface ComputeTargetSummary {
  id: ComputeTargetId;
  configured: boolean;
  fromEnvironmentTab?: boolean;
  unverified?: boolean;
  signedIn?: boolean;
  summary: string;
  enabled: boolean;
  disabledReason?: string | null;
}

export interface ComputeSettings {
  defaultBackend: ComputeTargetId | null;
  defaultFlavor: string | null;
  targets: ComputeTargetSummary[];
  configuredDefaultBackend?: ComputeTargetId | null;
  configuredDefaultFlavor?: string | null;
  projectDefault?: ComputeDefault | null;
}

export interface ComputeDefault {
  backend: ComputeTargetId;
  flavor?: string | null;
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

export interface LocalGpu {
  name: string;
  memMib: number | null;
}

export interface PublicNetwork {
  ip: string;
  isDatacenter: boolean | null;
}

export interface LocalMachine {
  hostname: string;
  os: string;
  arch: string;
  chip: string | null;
  osName: string | null;
  model: string | null;
  laptop?: boolean;
  cpuCount: number;
  memBytes: number | null;
  gpus: LocalGpu[];
}

export interface OpenResearchAccount {
  loggedIn: boolean;
  apiUrl: string | null;
  user: { id: string; email: string; firstName: string | null; lastName: string | null; alphaxivUrl: string | null } | null;
}

export class OpenResearchAccountError extends Error {
  constructor(public kind: "offline" | "server", public apiUrl: string, public status: number | null) { super(kind); }
}

export class AlphaXivNotConnectedError extends Error {}
export interface AlphaXivFolder { id: string; name: string; parentId: string | null; paperCount: number }
export interface AlphaXivPaper { paperGroupId: string; title: string; authors: string[]; authorCount: number; url: string }
export interface AlphaXivPage { papers: AlphaXivPaper[]; nextCursor: string | null }
export interface OpenResearchSettings {
  loggedIn: boolean;
  apiUrl: string | null;
  organizations?: { id: string; name: string; createdBy: string }[] | null;
  sshKeyStatus?: "matched" | "no_local_match" | "none_registered" | "unknown";
  sshKeyPath?: string | null;
  sshKeyToAdd?: { path: string; fingerprint: string | null } | null;
  error: string | null;
}

export interface ArtifactEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedAt: number;
  presentation?: FilePresentation;
  children?: ArtifactEntry[];
}

export type FilePresentation = "image" | "audio" | "video" | "pdf" | "text" | "unknown" | "download";

export interface ProjectArtifacts {
  dir: string;
  entries: ArtifactEntry[];
  truncated: boolean;
}

export interface FileTextBody {
  content: string;
  binary: boolean;
  truncated: boolean;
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

export interface GitSettings {
  gitVersion: string | null;
  userName: string | null;
  userEmail: string | null;
  ghInstalled: boolean;
  githubAuthenticated: boolean;
}

export interface ChatLitSources {
  disabledLitSources: LitSource[] | null;
}

export interface LitSourcesSettings {
  alphaxiv: boolean;
  openalex: boolean;
  biorxiv: boolean;
  pubmed: boolean;
}

export interface ProjectDefaultsSettings {
  githubForNewProjects: boolean;
  githubDefaultPromptSeen: boolean;
  ghInstalled: boolean;
  githubAuthenticated: boolean;
}

export interface ProjectGitStatus {
  path: string;
  gitVersion: string | null;
  initialized: boolean;
  baselineBranch: string;
  currentBranch: string | null;
  clean: boolean | null;
  remotes: { name: string; url: string }[];
  identity: {
    name: string | null;
    email: string | null;
    nameSource: "local" | "global" | null;
    emailSource: "local" | "global" | null;
  };
  github: {
    ghInstalled: boolean;
    authenticated: boolean;
    enabled: boolean;
    owner: string;
    repo: string;
    url: string | null;
    syncStatus: string | null;
  };
}

export interface BugReportSettings {
  linear: boolean;
}

export interface TelemetrySettings {
  enabled: boolean;
  preferenceEnabled: boolean;
  locked: boolean;
  reason: string | null;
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

export type HarnessId =
  | "claude-code"
  | "codex"
  | "opencode"
  | "cursor"
  | "antigravity"
  | `acp:${string}`;

export interface HarnessModel {
  id: string;
  reasoningLevels?: OptionChoice[];
  displayName?: string;
  description?: string;
  defaultReasoningLevel?: string;
  serviceTiers?: OptionChoice[];
  imageInput?: boolean;
  free?: boolean;
  icon?: { type: "image/png" | "image/webp"; data: string };
  parsed: ModelName;
}

export interface ModelVariant {
  effort: string | null;
  speed: string | null;
  fast: boolean;
  thinking: boolean;
  context: string | null;
}

export interface ModelName {
  key: string;
  family: string;
  series: string;
  version: number[] | null;
  label: string;
  variant: ModelVariant;
  variantRank: number;
  superseded?: boolean;
}

export function harnessModelLabel(model: HarnessModel): string {
  if (!model.id.startsWith("orx-local-")) return model.displayName ? tidyModelName(model.displayName) : modelLabel(model.id);
  const provider = model.displayName?.split(" · ").slice(1).join(" · ").replace(/ \(local\)$/, "");
  const endpoint = provider === "OpenAI-compatible server" || provider === "Custom endpoint" || provider === "Custom Endpoint"
    ? m.local_models_custom_endpoint()
    : provider;
  const label = modelLabel(model.id.replace(/-(?:FP|BF)\d+$/i, ""));
  return endpoint ? `${label} · ${endpoint}` : label;
}

export interface OptionChoice {
  id: string;
  label: string;
  description?: string;
}

export interface HarnessOptions {
  permissionModes: OptionChoice[];
  defaultPermissionMode?: string | null;
  planActivation?: "permission" | "command" | null;
  reasoningLevels: OptionChoice[];
  defaultReasoningLevel?: string | null;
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

export type AgentIconColor = "gray" | "red" | "orange" | "amber" | "green" | "teal" | "blue" | "indigo" | "purple" | "pink";

export type AgentIcon = { color?: AgentIconColor } & (
  | { brand: true }
  | { glyph: string }
  | { emoji: string }
  | { image: { type: "image/webp" | "image/png"; data: string } }
);

export type ProjectIcon = AgentIcon | { color?: AgentIconColor; file: string };

export interface AgentProfile {
  id: string;
  name: string;
  icon?: AgentIcon;
  logo?: string;
}

export interface AgentLabel {
  name?: string;
  icon?: AgentIcon;
  logo?: string;
}

export interface FoundProvider {
  id: string;
  name?: string;
  baseUrl?: string;
  npm?: string;
  env?: string[];
  sources: ("auth" | "config" | "env" | "catalog")[];
  configPath?: string;
  removable: boolean;
  label?: AgentLabel;
}

export interface Harness {
  id: HarnessId;
  profile?: AgentProfile;
  label?: AgentLabel;
  off?: boolean;
  hasChats?: boolean;
  foundProviders?: FoundProvider[];
  offProviders?: string[];
  name: string;
  installed: boolean;
  installBroken: boolean;
  binPath?: string;
  managed?: boolean;
  version?: string;
  authenticated: boolean;
  authState: "ready" | "needsLogin" | "unknown" | "unsupported";
  authMethod?: "oauth" | "apiKey" | "thirdParty" | "local";
  authProvider?: string;
  loginEligible?: boolean;
  authCheckFailed?: boolean;
  accountLoading?: boolean;
  account?: string;
  accountName?: string;
  org?: string;
  plan?: string;
  agentReady: boolean;
  agentNote?: string;
  setupUrl?: string;
  authEnvKey?: string;
  needsConnectionAdapter?: boolean;
  adapterMissing?: boolean;
  logo?: string;
  needsConfigRepair?: boolean;
  supportsSteering: boolean;
  supportsCompaction: boolean;
  catalogPending?: boolean;
  fullAccessNeedsRootConsent?: boolean;
  models: HarnessModel[];
  defaultModel?: string;
  options?: HarnessOptions;
}

export interface HarnessSetupCommands {
  install: string;
  installUrl?: string;
  managedFrom?: string | null;
  login: string;
  update: string;
  requiresNpm: boolean;
}

export interface AcpDefinition {
  id: `acp:${string}`;
  name: string;
  executable: string;
  arguments: string[];
}
export interface AcpPreset extends AcpDefinition { setupUrl: string; needsConnectionAdapter: boolean }

export interface SkillInfo {
  name: string;
  disabled?: boolean;
  plugin?: string | null;
  harness?: string | null;
  description: string;
  source?: "builtin" | "user" | "project" | "command";
}

export interface LatexTemplate {
  name: string;
  entry: string;
  supportFiles: string[];
  bytes: number;
  updatedAt: number;
}

export interface UserSkill {
  name: string;
  origin?: string | null;
  bytes: number;
  updatedAt: number;
}

export interface SkillDiscovery {
  agent: string;
  origin: string;
  path: string;
  status: "scanned" | "missing" | "unreadable";
  accepted: number;
  skipped: { path: string; reason: string }[];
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

export type FailureCause = "sign_in" | "usage_limit" | "credits" | "model_unavailable" | "context_full" | "overloaded" | "network";

export interface ChatToolState {
  status: "running" | "completed" | "error";
  input?: {
    command?: string;
    commandArgv?: string[];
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
  annotations?: ChatTextAnnotation[];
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

export interface SwarmAgentConfig {
  harness: HarnessId;
  profileId?: string | null;
  model: string;
  reasoningLevel?: string | null;
  count: number;
}

export interface SwarmConfig {
  agents: SwarmAgentConfig[];
  computeBackend?: string | null;
  maxConcurrentRuns?: number | null;
  spendLimitUsd?: number | null;
  computeSpendLimitUsd?: number | null;
  timeLimitMs?: number | null;
  autoPostRuns?: boolean;
  assignReviewers?: boolean;
  allowModelSwap?: boolean;
  kickoffNotes?: string | null;
  checkinIntervalMs?: number | null;
}

export interface Swarm {
  id: string;
  projectId: string;
  sessionId: string;
  title: string;
  goal: string;
  status: "running" | "paused" | "stopped" | "completed" | string;
  config: SwarmConfig;
  userLastReadPostId: number;
  startedAt: number;
  endsAt: number | null;
  endedAt: number | null;
  stopReason: string | null;
  createdAt: number;
  updatedAt: number;
  companionSessionId?: string | null;
  companionLastReadPostId?: number;
  checkinIntervalMs?: number | null;
  checkinPaused?: boolean;
  nextCheckinAt?: number | null;
  lastCheckinAt?: number | null;
  openOperatorQuestions: number;
}

export interface SwarmMember {
  id: string;
  swarmId: string;
  sessionId: string;
  name: string;
  shape: "diamond" | "triangle" | "hexagon" | "circle" | "square" | "pentagon" | string;
  tone: string;
  harness: HarnessId;
  profileId: string | null;
  model: string;
  reasoningLevel: string | null;
  statusLine: string;
  lastReadPostId: number;
  lastWokenPostId: number;
  reviewCount: number;
  lastReviewedAt: number | null;
  createdAt: number;
  busy: boolean;
  activeRuns: number;
  failing?: { cause: FailureCause | null; resetsAt: number | null } | null;
  pendingAgent?: AgentSelection | null;
}

export interface SwarmPostMeta {
  kind: "run_launched" | "run_finished" | "lifecycle" | string;
  runId?: string;
  experimentId?: string;
  slug?: string;
  ownerMemberId?: string;
  ownerName?: string;
  reviewerMemberId?: string;
  reviewerName?: string;
  crossLab?: boolean;
  summary?: string;
  frontier?: boolean;
  signal?: "breakthrough" | "frontier" | "blocker" | "director" | string;
  status?: string;
  questionId?: string;
}

export interface SwarmQuestionOption {
  label: string;
  description?: string | null;
}

export interface SwarmQuestion {
  id: string;
  swarmId: string;
  askerKind: "member" | "director" | string;
  askerMemberId?: string | null;
  audience: "operator" | "director" | string;
  status: "open" | "answered" | "dismissed" | string;
  title: string;
  body: string;
  options?: SwarmQuestionOption[];
  multiSelect?: boolean;
  fallbackAction?: string | null;
  directorNote?: string | null;
  boardPostId?: number | null;
  mergedIntoId?: string | null;
  subscriberMemberIds?: string[];
  answerOptions?: string[];
  answerText?: string | null;
  answeredBy?: "operator" | "director" | string | null;
  answeredAt?: number | null;
  answerDeliveredAt?: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface SwarmPost {
  id: number;
  swarmId: string;
  authorKind: "member" | "user" | "system" | string;
  authorMemberId: string | null;
  replyToPostId: number | null;
  body: string;
  meta: SwarmPostMeta | null;
  mentions: string[];
  createdAt: number;
}

export type { ChatShownRun as SwarmShownRun };

export interface SystemProcessSample {
  pid: number;
  name: string;
  cpuPercent: number;
  memBytes: number;
}

export interface SystemMetrics {
  cpuPercent: number;
  cpuCores: number;
  cpuBrand?: string | null;
  perCoreCpu?: number[] | null;
  loadAvg?: [number, number, number] | null;
  memUsedBytes: number;
  memTotalBytes: number;
  memPercent: number;
  memCachedBytes?: number | null;
  memAvailableBytes?: number | null;
  swapUsedBytes?: number | null;
  swapTotalBytes?: number | null;
  diskUsedBytes?: number | null;
  diskTotalBytes?: number | null;
  diskReadBytesPerSec?: number | null;
  diskWriteBytesPerSec?: number | null;
  processes: SystemProcessSample[];
  sampledAt: number;
}

export interface SwarmControlOptions {
  reason?: string;
  extendMs?: number;
  clearTimeLimit?: boolean;
  spendLimitUsd?: number;
  clearSpendLimit?: boolean;
  computeSpendLimitUsd?: number;
  clearComputeSpendLimit?: boolean;
}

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

export interface ComputeMachine {
  name: string;
  model: string | null;
  memoryBytes: number | null;
  total: number | null;
  runs: Record<string, number>;
  others: number | null;
  gpus: ComputeGpu[];
}

export interface ComputeGpus {
  sampledAt: number;
  machines: ComputeMachine[];
  gaps: string[];
  flavors: Record<string, string>;
}

export interface SwarmDetail {
  swarm: Swarm;
  members: SwarmMember[];
  posts: SwarmPost[];
  questions?: SwarmQuestion[];
  spentUsd: number | null;
  spend?: SwarmSpend;
  shownRuns: ChatShownRun[];
}

export interface SwarmSpend {
  agentsUsd: number | null;
  computeUsd: number;
  agentsBilled: boolean;
  computeBilled: boolean;
}

export interface Instructions {
  content: string;
  version: string;
  path: string;
}

export type EnvScope = "global" | "project";

export interface EnvRequestVar {
  name: string;
  description?: string;
  secret: boolean;
  pattern?: string;
  example?: string;
  savedTo?: EnvScope;
}

export interface EnvAnswer {
  name: string;
  value: string;
  scope: EnvScope;
  mismatched: boolean;
}

export interface ChatPart {
  id: string;
  type: string; // text | reasoning | tool | prompt | image | steer
  phase?: "commentary" | "final_answer";
  text?: string;
  name?: string;
  tool?: string;
  state?: ChatToolState;
  prompt?: ChatPrompt;
  children?: ChatPart[];
  orx?: OrxSource;
}

export interface OrxSource {
  kind: "task" | "message" | "answer" | "question" | "run" | "other";
  from?: string;
  status?: string;
  postIds?: number[];
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  parts: ChatPart[];
  createdAt: number;
  completedAt?: number | null;
  parentId?: string | null;
}

export interface ContextUsage {
  usedTokens: number;
  contextWindow?: number;
  compactAt?: number;
  cacheTtlSecs?: number;
  cacheWarmedAt?: number;
}

export interface UsageReport {
  plans: PlanUsage[] | null;
  days: string[];
  agents: AgentSpend[];
  compute: BackendSpend[];
  limits?: UsageLimit[];
  chat?: ChatSpend;
}

export interface UsageLimit {
  harness: HarnessId;
  profile: string | null;
  resetAt: number;
}

export interface ChatSpend {
  agent: Money[];
  compute: ChatCompute | null;
}

export interface Money {
  micros: number;
  currency: string;
}

export interface PlanUsage {
  harness: "claude-code" | "codex";
  profile?: string;
  plan: string | null;
  account: string | null;
  windows: PlanWindow[];
  credits?: { balance: string | null; unlimited: boolean };
  extraUsage?: { usedMicros: number; limitMicros: number | null; currency: string };
  resets?: PlanResets;
  readAt: string | null;
  error?: { kind: "unsupported"; version: string } | { kind: "failed"; message: string };
}

export interface PlanResets {
  available: number;
  credits: ResetCredit[] | null;
}

export interface ResetCredit {
  id: string;
  title: string | null;
  description: string | null;
  expiresAt: string | null;
}

export type ResetOutcome = "reset" | "nothingToReset" | "noCredit" | "alreadyRedeemed";

export interface PlanWindow {
  minutes: number | null;
  model: string | null;
  remainingPercent: number;
  resetsAt: string | null;
}

export interface AgentSpend {
  harness: string;
  currency: string;
  dayMicros: number[];
  unpriced: number;
}

export interface BackendSpend {
  backend: string;
  currency: string;
  dayMicros: number[];
  unpriced: number;
}

export interface ChatCompute {
  runs: number;
  costMicros: number;
  currency: string;
  running: boolean;
  unpriced: number;
}

export interface ChatSession {
  awaitingInput?: boolean;
  id: string;
  projectId: string;
  pendingProject?: { name: string; path: string; requestedAt?: number } | null;
  suggestedProjectName?: string | null;
  harness: HarnessId;
  profile?: string | null;
  harnessName?: string | null;
  harnessOptions?: HarnessOptions | null;
  nativeConfiguration?: unknown;
  nativeModels?: HarnessModel[] | null;
  title: string | null;
  titleSource?: string | null;
  model: string | null;
  serviceTier: string | null;
  permissionMode: string | null;
  planMode: boolean;
  goal?: string | null;
  limitTimerStopped?: boolean | null;
  reasoningLevel: string | null;
  archived: boolean;
  sideParentSessionId?: string | null;
  delegate?: {
    parentId: string;
    depth: number;
    notifies: boolean;
    state: string | null;
    answer: string | null;
    error: string | null;
    asking: "question" | "permission" | "plan" | "env" | null;
  } | null;
  swarmId?: string | null;
  createdAt: number;
  updatedAt: number;
  busy: boolean;
  activeLeafId: string | null;
  contextUsage?: ContextUsage;
  background?: {
    count: number;
    since: number;
    tasks?: { id: string; name: string; chat?: boolean }[];
  } | null;
  lastTurn?: {
    state: string;
    startedAt: number;
    errorKind: string | null;
    error: string | null;
  } | null;
  lastRun?: Run | null;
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

export type ChatSearchScope = "chat" | "project" | "all";
export interface ChatSearchParams {
  q: string;
  scope: ChatSearchScope;
  sessionId?: string;
  projectId?: string;
}
export interface ChatSearchHit {
  sessionId: string;
  projectId: string;
  messageId: string;
  partId: string | null;
  spawnPartId: string | null;
  role: string;
  createdAt: number;
  chatTitle: string | null;
  archived: boolean;
  onActiveBranch: boolean;
  snippet: string;
}
export interface ChatSearchPage {
  hits: ChatSearchHit[];
  cursor: string | null;
  requiresLongerQuery: boolean;
}
export interface SidebarChatCursor { updatedAt: number; id: string }
export interface SidebarChatTotals { active: number; archived: number }
export interface SidebarCard { sessionId: string; session: ChatSession | null; atWork: boolean }
export interface SidebarChatPage { sessions: ChatSession[]; next: SidebarChatCursor | null; total?: number; totals?: SidebarChatTotals }

export interface TurnOptions {
  agent?: AgentSelection;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean;
  reasoningLevel?: string | null;
}

export interface QueuedMessage {
  id: string;
  text: string;
  orx?: OrxSource | null;
  planMode?: boolean;
  canSteer?: boolean;
  dispatchState?: "queued" | "retrying" | "blocked" | "steering";
  nextRetryAt?: number | null;
  error?: string | null;
}

export interface ChatImageAttachment {
  mediaType: string;
  dataBase64: string;
  name?: string;
}

export interface ChatTextAnnotation {
  text: string;
}

export interface ChatTurnResult {
  turnId: string;
  queued: boolean;
  existing: boolean;
}

export interface PromptAnswer {
  promptId: string;
  approve?: boolean;
  resumeMode?: string;
  answers?: string[];
  note?: string;
  annotations?: ChatTextAnnotation[];
  env?: EnvAnswer[];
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

export interface LocalModelConnection {
  id: string;
  name: string;
  icon?: AgentIcon;
  logo?: string;
  baseUrl: string;
  hasApiKey: boolean;
  models: Record<string, number>;
}

export interface OpenCodeProvider {
  id: string;
  kind: "key" | "oauth";
  canonical?: string;
  keyEnding?: string;
  name: string;
  icon?: AgentIcon;
  logo?: string;
}

export interface OpenCodeIntegration {
  id: string;
  name: string;
  methods: ({ type: "oauth"; id: string; label: string; form?: OpenCodeFormField[] } | { type: "key"; label?: string })[];
  connected: boolean;
}

export type OpenCodeAnswer = string | number | boolean;

export interface OpenCodeFormField {
  key: string;
  type: string;
  title?: string;
  description?: string;
  placeholder?: string;
  required?: boolean;
  default?: OpenCodeAnswer;
  options?: { value: string; label: string; description?: string }[];
  when?: { key: string; op: "eq" | "neq"; value: OpenCodeAnswer }[];
}

export interface OpenCodeSignIn {
  attempt: string;
  url: string;
  mode: "auto" | "code";
  instructions: string;
}

export type CitedMessage = { projectId: string | null; sessionId: string; messageId: string; harness: HarnessId | null; preview: string };

export interface ChatActiveRun {
  sessionId: string;
  run: Run;
  experimentName: string | null;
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

export interface PublishedProject {
  id: string;
  slug: string;
  url: string;
  name: string;
  byteSize: number;
  publishedAt: string;
}

export interface PublicProject {
  slug: string;
  url: string;
  name: string;
  byteSize: number;
  publisher: string | null;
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
  const { invalidateWrite, removeSession, removeProject } = invalidation;

  async function json<T>(res: Response): Promise<T> {
    if (!res.ok) {
      const text = await res.text().catch(() => "");
      let message = text;
      try {
        const parsed: unknown = JSON.parse(text);
        if (typeof parsed === "object" && parsed !== null) {
          if ("error" in parsed && typeof parsed.error === "string") message = parsed.error;
          if (
            res.status === 409 &&
            "code" in parsed &&
            parsed.code === "fileChanged" &&
            "exists" in parsed &&
            typeof parsed.exists === "boolean"
          ) {
            const currentVersion =
              "currentVersion" in parsed && typeof parsed.currentVersion === "string"
                ? parsed.currentVersion
                : null;
            throw new FileChangedError(message, currentVersion, parsed.exists);
          }
          if (res.status === 409 && "notBefore" in parsed && typeof parsed.notBefore === "number")
            throw new LookTooSoonError(message, parsed.notBefore);
          if (res.status === 400 && "code" in parsed && (parsed.code === "unreachable" || parsed.code === "needsKey" || parsed.code === "noModels"))
            throw new UnlistedError(message, parsed.code);
          if (res.status === 400 && "fields" in parsed && typeof parsed.fields === "object" && parsed.fields !== null)
            throw new FieldErrors(message, parsed.fields as Record<string, string[]>);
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
  async function writeResponse(
    url: string,
    init: RequestInit,
  ): Promise<Response> {
    const scope = workspaceScope();
    const response = await fetch(url, init);
    if (!isCurrentScope(scope)) throw new DOMException("Workspace changed", "AbortError");
    if (response.ok) invalidateWrite(url, scope);
    return response;
  }
  const post = <T>(url: string, body?: unknown, keepalive = false) =>
    writeResponse(url, {
      method: "POST",
      keepalive,
      headers: body === undefined ? {} : { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    }).then((r) => json<T>(r));
  const patch = <T>(url: string, body: unknown) =>
    writeResponse(url, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<T>(r));
  const put = <T>(url: string, body: unknown) =>
    writeResponse(url, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<T>(r));

  function send(method: string, template: string, params: unknown, input: unknown, signal?: AbortSignal): Promise<unknown> {
    const entries = (value: unknown): [string, unknown][] => (typeof value === "object" && value !== null ? Object.entries(value) : []);
    const values = new Map(entries(params));
    const path = template.replace(/\{\*?(\w+)\}/g, (_, key: string) => {
      const value = values.get(key);
      if (typeof value !== "string" && typeof value !== "number") throw new Error(`${template} needs ${key}`);
      return encodeURIComponent(value);
    });
    if (method === "GET") {
      const query = new URLSearchParams();
      for (const [key, value] of entries(input)) {
        if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") query.set(key, String(value));
      }
      return get(query.size ? `${path}?${query}` : path, signal);
    }
    return writeResponse(path, {
      method,
      signal,
      headers: input === null ? {} : { "content-type": "application/json" },
      body: input === null ? undefined : JSON.stringify(input),
    }).then((r) => json(r));
  }

  const call = <K extends keyof typeof commands>(
    name: K,
    params: Commands[K]["params"],
    input: Commands[K]["input"],
    signal?: AbortSignal,
  ) => send(commands[name].method, commands[name].path, params, input, signal) as Promise<Commands[K]["output"]>;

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

  const overleafUploadUrl = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    url(
      `/api/projects/${projectId}/file/overleaf/upload?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
    );

  function trackioRunUrl(trackio: TrackioRuns | undefined, runId: string, embed?: { theme: string }) {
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

  const listProjects = (signal?: AbortSignal) =>
    call("projects.list", null, null, signal).then((r) => r.projects as Project[]);

  const listProjectActivity = (signal?: AbortSignal) =>
    get<{ activity: ProjectActivity[] }>("/api/projects/activity", signal).then((r) => r.activity);

  const getUiState = (signal?: AbortSignal) => get<UiState>("/api/settings/ui-state", signal);

  const getModelFeed = (signal?: AbortSignal) => get<ModelFeed>("/api/model-feed", signal);

  const getAnnouncement = (signal?: AbortSignal) =>
    get<{ announcement: Announcement | null }>("/api/announcement", signal).then(({ announcement }) => announcement);

  const dismissAnnouncement = (id: string) => post<{ ok: boolean }>("/api/announcement/dismiss", { id });

  const getProjectUiState = (projectId: string, signal?: AbortSignal) =>
    get<ProjectWorkspace | null>(`/api/projects/${encodeURIComponent(projectId)}/ui-state`, signal);

  const saveProjectUiState = (projectId: string, state: ProjectWorkspace, keepalive = false) =>
    post<ProjectWorkspace>(`/api/projects/${encodeURIComponent(projectId)}/ui-state`, state, keepalive);
  const saveGlobalWorkspace = (workspace: GlobalWorkspace, keepalive = false) =>
    post<UiState>("/api/settings/ui-state", { workspace }, keepalive);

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
    seenNudges?: string[];
    machineIcon?: AgentIcon | null;
    machineNames?: Record<string, string>;
  }) => post<UiState>("/api/settings/ui-state", body);

  const completeOnboarding = (selection: OnboardingSelection) =>
    post<{ project: Project; selection: OnboardingSelection }>("/api/onboarding/complete", selection);

  const getProjectPathStatus = (path = "", signal?: AbortSignal) => {
    const query = path ? `?path=${encodeURIComponent(path)}` : "";
    return get<ProjectPathStatus>(`/api/project-path/status${query}`, signal);
  };

  const installGit = () => post<Record<string, never>>("/api/git/install");

  const pickProjectFolder = () =>
    post<{ path: string | null }>("/api/project-path/pick").then((result) => result.path);

  const createProject = (body: NewProject) =>
    post<CreateProjectResult>("/api/projects", body);

  const searchPapers = (q: string, signal?: AbortSignal) =>
    get<{ papers: PaperHit[] }>(`/api/papers/search?q=${encodeURIComponent(q)}`, signal).then(
      (r) => r.papers,
    );

  const githubAccount = (signal?: AbortSignal) => get<{ login: string | null }>("/api/github/account", signal);
  const githubOrganizations = (signal?: AbortSignal) => get<{ organizations: string[] }>("/api/github/organizations", signal);

  const githubProjectRepoPreview = (name: string, signal?: AbortSignal) =>
    get<{ repo: string }>(`/api/github/project-repo-preview?name=${encodeURIComponent(name)}`, signal);

  const repoAccess = (owner: string, repo: string, signal?: AbortSignal) =>
    get<{ canPush: boolean }>(
      `/api/github/repo-access?owner=${encodeURIComponent(owner)}&repo=${encodeURIComponent(repo)}`,
      signal,
    );

  const resolvePaper = (id: string, signal?: AbortSignal) =>
    get<{ paper: ResolvedPaper }>(`/api/papers/resolve?id=${encodeURIComponent(id)}`, signal).then(
      (r) => r.paper,
    );

  const createScratchProject = () =>
    post<{ project: Project }>("/api/projects/scratch", {}).then((r) => r.project);

  const moveChatToProject = (sessionId: string, body: { name: string; path: string; project?: string; scratch?: boolean }) =>
    post<{ pending: true } | { pending: false; project: Project }>(`/api/chat/sessions/${sessionId}/project`, body);

  const cancelChatProjectMove = (sessionId: string, requestedAt?: number) =>
    writeResponse(`/api/chat/sessions/${sessionId}/project${requestedAt == null ? "" : `?requestedAt=${requestedAt}`}`, { method: "DELETE" }).then(async (r) => {
      if (!r.ok) {
        const body: unknown = await r.json().catch(() => null);
        throw new Error(typeof body === "object" && body !== null && "error" in body && typeof body.error === "string" ? body.error : `cancel failed (${r.status})`);
      }
    });

  const updateProject = (projectId: string, body: { runCommand?: string; name?: string; icon?: ProjectIcon | null }) =>
    patch<{ project: Project }>(`/api/projects/${projectId}`, body).then((r) => r.project);

  const prewarmStarterPrompts = (body: {
    name: string;
    paperId?: string;
    path?: string;
    locale: string;
    starterAgent?: Pick<AgentSelection, "harness" | "model" | "profile">;
  }) => post<{ ok: boolean }>("/api/projects/starter-prompts/prewarm", body);

  const getProjectStarterPrompts = (
    projectId: string,
    harness: HarnessId,
    model: string | null,
    locale: string,
    profile: string | null,
    signal?: AbortSignal,
  ) =>
    get<ProjectStarterPrompts>(
      `/api/projects/${projectId}/starter-prompts?${new URLSearchParams({ harness, ...(model ? { model } : {}), ...(profile ? { profile } : {}), locale })}`,
      signal,
    );

  const deleteProject = (projectId: string, deleteArtifacts = false) =>
    writeResponse(`/api/projects/${projectId}?deleteArtifacts=${deleteArtifacts}`, { method: "DELETE" }).then(async (r) => {
      const body: unknown = await r.json().catch(() => null);
      const fields = typeof body === "object" && body !== null ? body : {};
      if (!r.ok) throw new Error("error" in fields && typeof fields.error === "string" ? fields.error : `delete failed (${r.status})`);
      removeProject(projectId);
      return "artifactsError" in fields && typeof fields.artifactsError === "string" ? fields.artifactsError : undefined;
    });

  const listExperiments = (projectId: string, signal?: AbortSignal) =>
    get<{ experiments: Experiment[] }>(`/api/projects/${projectId}/experiments`, signal).then(
      (r) => r.experiments,
    );

  const getSessionExperiments = (sessionId: string, signal?: AbortSignal) =>
    get<{ experiments: SessionExperiment[] }>(`/api/chat/sessions/${encodeURIComponent(sessionId)}/experiments`, signal)
      .then((r) => r.experiments);

  const deleteExperiment = (id: string) =>
    writeResponse(`/api/experiments/${id}`, { method: "DELETE" }).then((r) => json<{ ok: boolean; branchCommit: string | null }>(r));
  const setExperimentArchived = (id: string, direction: "ancestors" | "descendants" | "only" | "region" | "taskRegion", archived: boolean) =>
    patch<{ ids: string[] }>(`/api/experiments/${id}/archive`, { direction, archived });

  const listRuns = (projectId: string, signal?: AbortSignal) =>
    get<{ runs: Run[] }>(`/api/projects/${projectId}/runs`, signal).then((r) => r.runs);

  const listInstances = () =>
    get<{ instances: Instance[] }>("/api/instances").then((r) => r.instances);

  const cancelRun = (runId: string) =>
    post<{ ok: boolean }>(`/api/runs/${runId}/cancel`).then(() => undefined);

  const cleanupRun = (runId: string) =>
    post<"accepted" | "nothing_lingering">(`/api/runs/${runId}/cleanup`).then(() => undefined);

  const abandonRun = (runId: string) => post<Run>(`/api/runs/${runId}/abandon`);

  async function fetchLogPage(runId: string, start: number, end: number, ident: LogIdent | null, signal?: AbortSignal): Promise<LogPage> {
    const query = new URLSearchParams({ start: String(start), end: String(end) });
    if (ident !== null) query.set("ident", ident);
    const response = await fetch(`/api/runs/${runId}/log?${query}`, { signal });
    if (response.status === 503) {
      const body: unknown = await response.clone().json().catch(() => null);
      if (typeof body === "object" && body !== null && "since" in body && typeof body.since === "number" && "contact" in body && (body.contact === "unreachable" || body.contact === "needs_auth")) {
        const host = "host" in body && typeof body.host === "string" ? body.host : null;
        throw new LogPageUnavailable(host, body.since, body.contact);
      }
    }
    return json<LogPage>(response);
  }

  const listEngineHosts = (signal?: AbortSignal) => get<EngineHost[]>("/api/compute/hosts", signal);

  const retryEngineHost = (alias: string) => post<EngineHost>(`/api/compute/hosts/${encodeURIComponent(alias)}/retry`);

  const getRunDiff = (runId: string, signal?: AbortSignal) => get<DiffPayload>(`/api/runs/${runId}/diff`, signal);

  const getExperimentDiff = (experimentId: string, signal?: AbortSignal) =>
    get<DiffPayload>(`/api/experiments/${experimentId}/diff`, signal);

  const getProjectFile = (projectId: string, path: string, opts: CheckoutRef = {}, signal?: AbortSignal) =>
    get<ProjectFile>(
      `/api/projects/${projectId}/file?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
      signal,
    );

  const getAbsoluteFile = (path: string, signal?: AbortSignal) =>
    get<AbsoluteFile>(`/api/files/abs?path=${encodeURIComponent(path)}`, signal);

  const saveProjectFile = (
    projectId: string,
    path: string,
    content: string,
    opts: { sessionId?: string; expectedVersion: string },
  ) =>
    put<{ ok: boolean; root: CheckoutRoot; bytesWritten: number; version: string }>(
      `/api/projects/${projectId}/file`,
      { path, content, sessionId: opts.sessionId, expectedVersion: opts.expectedVersion },
    );

  const manageProjectFile = (
    projectId: string,
    path: string,
    action: FileAction,
    opts: { sessionId?: string } = {},
  ) =>
    patch<FileActionResult>(`/api/projects/${projectId}/file`, {
      path,
      ...action,
      sessionId: opts.sessionId,
    });

  const openFileInEditor = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    post<{ ok: boolean }>(`/api/projects/${projectId}/file/open`, {
      path,
      sessionId: opts.sessionId,
    });

  const getFileManager = (locale: string, signal?: AbortSignal) =>
    get<{ os: string; name: string | null }>(`/api/file-manager?locale=${encodeURIComponent(locale)}`, signal);

  const revealFileInManager = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    post<{ ok: boolean }>(`/api/projects/${projectId}/file/reveal`, {
      path,
      sessionId: opts.sessionId,
    });

  const getLatexEngine = (signal?: AbortSignal) => get<LatexEngine>("/api/latex/engine", signal);

  const compileLatex = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    post<LatexCompileResult>(`/api/projects/${projectId}/file/latex`, {
      path,
      sessionId: opts.sessionId,
    });

  const getOverleafSettings = (signal?: AbortSignal) =>
    get<OverleafSettings>("/api/overleaf/settings", signal);

  const saveOverleafToken = (token: string) =>
    post<{ hasToken: boolean }>("/api/overleaf/token", { token });

  const deleteOverleafToken = () =>
    writeResponse("/api/overleaf/token", { method: "DELETE" }).then((r) => json<{ hasToken: boolean }>(r));

  const saveOverleafSession = (session: string, opts: { host?: string } = {}) =>
    post<{ hasSession: boolean }>("/api/overleaf/session", { session, host: opts.host });

  const deleteOverleafSession = () =>
    writeResponse("/api/overleaf/session", { method: "DELETE" }).then((r) =>
      json<{ hasSession: boolean }>(r),
    );

  const importOverleafSession = (opts: { host?: string } = {}) =>
    post<{ hasSession: boolean; source: string }>("/api/overleaf/session/import", { host: opts.host });

  const startOverleafLive = (
    projectId: string,
    path: string,
    opts: { sessionId?: string; retry?: boolean } = {},
  ) =>
    post<OverleafLive>(`/api/projects/${projectId}/file/overleaf/live`, {
      path,
      sessionId: opts.sessionId,
      retry: opts.retry,
    });

  const stopOverleafLive = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    writeResponse(
      `/api/projects/${projectId}/file/overleaf/live?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
      {
        method: "DELETE",
      },
    ).then((r) => json<OverleafLive>(r));

  const getOverleafState = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
    signal?: AbortSignal,
  ) => get<OverleafState>(`/api/projects/${projectId}/file/overleaf?${checkoutQuery(opts, new URLSearchParams({ path }))}`, signal);

  const linkOverleaf = (
    projectId: string,
    path: string,
    opts: { project: string; sessionId?: string },
  ) =>
    post<OverleafState>(`/api/projects/${projectId}/file/overleaf`, {
      path,
      project: opts.project,
      sessionId: opts.sessionId,
    });

  const unlinkOverleaf = (projectId: string, path: string, opts: { sessionId?: string } = {}) =>
    writeResponse(`/api/projects/${projectId}/file/overleaf?${checkoutQuery(opts, new URLSearchParams({ path }))}`, {
      method: "DELETE",
    }).then((r) => json<OverleafState>(r));

  const syncOverleaf = (
    projectId: string,
    path: string,
    opts: { sessionId?: string; resolve?: Record<string, OverleafResolution> } = {},
  ) =>
    post<OverleafSyncResult>(`/api/projects/${projectId}/file/overleaf/sync`, {
      path,
      sessionId: opts.sessionId,
      resolve: opts.resolve,
    });

  const getOverleafStatus = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
    signal?: AbortSignal,
  ) =>
    get<{ remoteChanged: boolean }>(
      `/api/projects/${projectId}/file/overleaf/status?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
      signal,
    );

  const getCodeTree = (projectId: string, opts: CheckoutRef = {}, signal?: AbortSignal) => {
    const qs = checkoutQuery(opts).toString();
    return get<CodeTree>(`/api/projects/${projectId}/code-tree${qs ? `?${qs}` : ""}`, signal);
  };

  const getSessionWorktree = (sessionId: string, signal?: AbortSignal) =>
    get<SessionWorktree>(`/api/chat/sessions/${sessionId}/worktree`, signal);

  const getHfSettings = (signal?: AbortSignal) => get<HfSettings>("/api/settings/hf", signal);

  const saveHfToken = (token: string) => post<HfSettings>("/api/settings/hf", { token });
  const saveHfNamespace = (namespace: string | null) => post<HfSettings>("/api/settings/hf/namespace", { namespace });

  const getTinkerSettings = (signal?: AbortSignal) => get<TinkerSettings>("/api/settings/tinker", signal);
  const saveTinkerKey = (key: string) => post<TinkerSettings>("/api/settings/tinker", { key });

  const getUpdateStatus = (signal?: AbortSignal) => get<UpdateStatus>("/api/update", signal);

  const getUsage = (chat: string | null, signal?: AbortSignal) =>
    fetch(chat ? `/api/usage?${new URLSearchParams({ chat })}` : "/api/usage", { signal }).then((r) => r.status === 404 ? null : json<UsageReport>(r));

  const refreshUsage = () => post<{ ok: boolean }>("/api/usage/refresh").then(() => undefined);

  const resetUsage = (body: { profile?: string; creditId?: string; attempt: string }) =>
    post<{ outcome: ResetOutcome }>("/api/usage/reset", body).then((r) => r.outcome);

  const clearUsageLimit = (body: { harness: string; profile?: string | null }) =>
    post<{ ok: boolean }>("/api/usage/limit/clear", body).then(() => undefined);

  const getPendingWork = (signal?: AbortSignal) => get<PendingWork>("/api/pending-work", signal);

  const getBuildNotes = (signal?: AbortSignal) => get<BuildNotes | null>("/api/update/notes", signal);

  const applyUpdate = () => post<UpdateStatus>("/api/update/apply");

  const restartApp = (stopAgents = false) =>
    post<{ restarting: boolean; version: string }>("/api/update/restart", { stopAgents });

  const setAutoUpdate = (enabled: boolean) =>
    post<UpdateStatus>("/api/update/auto", { enabled });

  const setReleaseChannel = (channel: ReleaseChannel) =>
    post<UpdateStatus>("/api/update/channel", { channel });

  const installCli = (force = false) =>
    post<InstalledCli>("/api/update/install-cli", { force });

  const getK8sSettings = (signal?: AbortSignal) => get<K8sSettings>("/api/settings/k8s", signal);

  const saveK8sSettings = (body: { context?: string; namespace?: string }) =>
    post<K8sSettings>("/api/settings/k8s", body);

  const getModalSettings = (signal?: AbortSignal) => get<ModalSettings>("/api/settings/modal", signal);
  const saveModalToken = (tokenId: string, tokenSecret: string) =>
    post<ModalSettings>("/api/settings/modal", { tokenId, tokenSecret });

  const getVercelSettings = (signal?: AbortSignal) => get<VercelSettings>("/api/settings/vercel", signal);
  const getVercelScopes = (token: string | null, teamId: string | null) =>
    post<VercelScopes>("/api/settings/vercel/scopes", { token, teamId });
  const saveVercelSetup = (setup: { token: string | null; teamId: string; projectId: string | null; newProject: string | null }) =>
    post<VercelSettings>("/api/settings/vercel", setup);

  const envScope = (projectId?: string) => projectId ? `?projectId=${encodeURIComponent(projectId)}` : "";

  const getEnvVars = (projectId?: string, signal?: AbortSignal) =>
    get<EnvSettings>(`/api/settings/env${envScope(projectId)}`, signal);

  const setEnvVar = (change: EnvVarChange) => post<EnvSettings>("/api/settings/env", change);

  const deleteEnvVar = (key: string, projectId?: string) =>
    writeResponse(`/api/settings/env/${encodeURIComponent(key)}${envScope(projectId)}`, { method: "DELETE" })
      .then((r) => json<EnvSettings>(r));

  const getDataDir = (signal?: AbortSignal) => get<DataDirSettings>("/api/settings/data-dir", signal);

  const validateDataDir = (path: string) =>
    post<DataDirValidation>("/api/settings/data-dir/validate", { path });

  const setDataDir = (path: string) =>
    post<DataDirSettings>("/api/settings/data-dir", { path }).then((result) => { replaceWorkspace(); return result; });

  const moveDataDir = (path: string) =>
    post<{ started: boolean }>("/api/settings/data-dir/move", { path });
  const getSshSettings = (signal?: AbortSignal) => get<SshSettings>("/api/settings/ssh", signal);
  const saveSshHost = (body: { host: string; container: string | null }) =>
    post<{ ok: boolean }>("/api/settings/ssh", body);
  const saveSshDefault = (host: string | null) => post<{ ok: boolean }>("/api/settings/ssh/default", { host });
  const testSshExecution = (host: string, container: string | null) =>
    post<SshExecutionPreflight>("/api/settings/ssh/preflight", { host, container });

  const getSshConfig = (signal?: AbortSignal) => get<SshConfigFile>("/api/settings/ssh/config", signal);

  const saveSshConfig = (content: string, previousContent: string) =>
    put<{ ok: boolean }>("/api/settings/ssh/config", { content, previousContent });

  const addComputeHost = (command: string) =>
    post<{ host: string }>("/api/settings/ssh/hosts", { command }).then((r) => r.host);

  const removeComputeHost = (host: string) =>
    writeResponse(`/api/settings/ssh/hosts/${encodeURIComponent(host)}`, { method: "DELETE" }).then((r) =>
      json<{ ok: boolean }>(r),
    );

  const listRemoteHosts = (signal?: AbortSignal) =>
    get<{ hosts: SshHost[] }>("/api/remote/hosts", signal).then((r) => r.hosts);

  const addRemoteHost = (command: string, keepMatched: boolean) =>
    post<{ host: string }>("/api/remote/hosts", { command, keepMatched }).then((r) => r.host);

  const updateRemoteHost = (host: string, command: string) =>
    writeResponse(`/api/remote/hosts/${encodeURIComponent(host)}`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ command }),
    }).then((r) => json<{ host: string; changed: boolean }>(r));

  const removeRemoteHost = (host: string) =>
    writeResponse(`/api/remote/hosts/${encodeURIComponent(host)}`, { method: "DELETE" }).then((r) =>
      json<{ ok: boolean }>(r),
    );

  const getSshMasterStatus = (host: string, signal?: AbortSignal) =>
    get<{ running: boolean | null }>(`/api/settings/ssh/master?host=${encodeURIComponent(host)}`, signal);

  const getRuntime = (signal?: AbortSignal) => get<RuntimeInfo>("/_orx/runtime", signal);

  const listRemoteSessions = (signal?: AbortSignal) =>
    get<{ sessions: RemoteSessionInfo[] }>("/api/remote/sessions", signal).then((r) => r.sessions);

  const createRemoteSession = (
    host: string,
    uiPreferences: { theme: string | null; locale: string | null },
  ) => post<RemoteSessionInfo>("/api/remote/sessions", { host, uiPreferences });

  const reconnectRemoteSession = (id: string) =>
    post<RemoteSessionInfo>(`/api/remote/sessions/${encodeURIComponent(id)}/reconnect`);

  const updateRemoteSession = (id: string) =>
    post<RemoteSessionInfo>(`/api/remote/sessions/${encodeURIComponent(id)}/update`);

  const disconnectRemoteSession = (id: string) =>
    post<RemoteSessionInfo>(`/api/remote/sessions/${encodeURIComponent(id)}/disconnect`);

  const installRemoteSession = (paths: RemoteInstallPaths) =>
    post<RemoteSessionInfo>("/_orx/install", paths);

  const reconnectCurrentRemote = () => post<RemoteSessionInfo>("/_orx/reconnect");

  const updateCurrentRemote = () => post<RemoteSessionInfo>("/_orx/update");

  const disconnectCurrentRemote = () => post<RemoteSessionInfo>("/_orx/disconnect");

  const startCurrentRemoteHost = () => post<RemoteSessionInfo>("/_orx/start-host");

  const getRemoteStopPreview = () => get<RemoteStopPreview>("/_orx/stop-host");

  const stopCurrentRemoteHost = (preview: RemoteStopPreview) =>
    post<{ accepted: boolean }>("/_orx/stop-host", {
      expectedInstanceId: preview.instanceId,
      expectedPreview: {
        activeTurnCount: preview.activeTurnCount,
        queuedMessageCount: preview.queuedMessageCount,
        pendingPermissionCount: preview.pendingPermissionCount,
        activeRunCount: preview.activeRunCount,
        attachmentCount: preview.attachmentCount,
      },
    });

  const getSlurmSettings = (signal?: AbortSignal) => get<SlurmSettings>("/api/settings/slurm", signal);

  const saveSlurmSettings = (body: {
    host?: string;
    partition?: string;
    account?: string;
    qos?: string;
    timeLimit?: string;
    cpusPerTask?: number;
    mem?: string;
    sbatchArgs?: string[];
    requestOneTask?: boolean;
  }) => post<SlurmSettings>("/api/settings/slurm", body);

  const getRaySettings = (signal?: AbortSignal) => get<RaySettings>("/api/settings/ray", signal);

  const saveRaySettings = (body: { address?: string }) =>
    post<RaySettings>("/api/settings/ray", body);

  const rayPreflight = (address?: string) =>
    post<RayPreflight>("/api/settings/ray/preflight", { address: address ?? null });

  const getTrackioRuns = (projectId: string, signal?: AbortSignal) =>
    get<TrackioRuns>(`/api/trackio/projects/${encodeURIComponent(projectId)}/runs`, signal);

  const getTrackioRunMetrics = (projectId: string, runId: string, signal?: AbortSignal) =>
    get<TrackioRunMetrics>(`/api/trackio/projects/${encodeURIComponent(projectId)}/runs/${encodeURIComponent(runId)}/metrics`, signal);

  const trackioPreflight = () => post<TrackioPreflight>("/api/settings/trackio/preflight", {});

  const getComputeSettings = (projectId?: string, signal?: AbortSignal) =>
    get<ComputeSettings>(
      `/api/settings/compute${projectId ? `?projectId=${encodeURIComponent(projectId)}` : ""}`,
      signal,
    );

  const setComputeDefault = (body: {
    backend: ComputeTargetId | null;
    flavor?: string | null;
  }) => post<ComputeSettings>("/api/settings/compute/default", body);

  const getProjectSettings = (projectId: string, signal?: AbortSignal) =>
    get<ProjectSettings>(`/api/projects/${encodeURIComponent(projectId)}/settings`, signal);

  const updateProjectSettings = (projectId: string, edit: ProjectSettingsEdit) =>
    patch<ProjectSettings>(`/api/projects/${encodeURIComponent(projectId)}/settings`, edit);

  const getPublicNetwork = (signal?: AbortSignal) => get<PublicNetwork>("/api/settings/network", signal);

  const getLocalMachine = (signal?: AbortSignal) => get<LocalMachine>("/api/settings/local", signal);

  const getOpenResearchAccount = async (signal?: AbortSignal) => {
    const result = await get<OpenResearchAccount | { failure: { kind: "offline" | "server"; apiUrl: string; status: number | null } }>("/api/account/openresearch", signal);
    if ("failure" in result) throw new OpenResearchAccountError(result.failure.kind, result.failure.apiUrl, result.failure.status);
    return result;
  };

  async function alphaXivGet<T>(url: string, signal?: AbortSignal): Promise<T> {
    const response = await fetch(url, { signal });
    if (response.status === 401) throw new AlphaXivNotConnectedError();
    return json<T>(response);
  }
  const getAlphaXivMe = (signal?: AbortSignal) => alphaXivGet<{ avatarUrl: string | null }>("/api/alphaxiv/me", signal);
  const getAlphaXivFolders = (signal?: AbortSignal) => alphaXivGet<AlphaXivFolder[]>("/api/alphaxiv/folders", signal);
  const getAlphaXivPapers = (folder: string | null, cursor: string | null, search?: string, signal?: AbortSignal) => {
    const params = new URLSearchParams();
    if (folder) params.set("folder", folder);
    if (cursor) params.set("cursor", cursor);
    if (search) params.set("search", search);
    return alphaXivGet<AlphaXivPage>(`/api/alphaxiv/papers?${params}`, signal);
  };

  const logoutOpenResearch = () => post<{ ok: boolean }>("/api/settings/openresearch/logout");
  const addOpenResearchSshKey = () => post<{ ok: boolean }>("/api/settings/openresearch/ssh-key");

  const getOpenResearchSettings = (signal?: AbortSignal) =>
    get<OpenResearchSettings>("/api/settings/openresearch", signal);

  const getArtifacts = (projectId: string, signal?: AbortSignal) =>
    get<ProjectArtifacts>(`/api/projects/${projectId}/files`, signal);

  const deleteArtifact = (projectId: string, path: string) =>
    writeResponse(`/api/projects/${projectId}/files?path=${encodeURIComponent(path)}`, {
      method: "DELETE",
    }).then((r) => json<{ ok: boolean }>(r));

  const manageArtifactFile = (projectId: string, path: string, action: FileAction) =>
    patch<FileActionResult>(`/api/projects/${projectId}/files`, { path, ...action });

  const revealArtifactInManager = (projectId: string, path: string) =>
    post<{ ok: boolean }>(`/api/projects/${projectId}/files/reveal`, { path });

  const getArtifactFileText = (
    projectId: string,
    path: string,
    signal?: AbortSignal,
  ): Promise<FileTextBody | null> => {
    return fetch(artifactUrl(projectId, path), { signal,
      headers: { Range: `bytes=0-${FILE_PREVIEW_BYTES - 1}` },
    }).then((r) => {
      if (r.status === 404) return null;
      if (r.status === 416 && r.headers.get("content-range") === "bytes */0") {
        return { content: "", binary: false, truncated: false };
      }
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const total = Number(r.headers.get("content-range")?.split("/").pop());
      return r.arrayBuffer().then((bytes) => decodeFileText(bytes, Number.isFinite(total) && total > bytes.byteLength));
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

  const getGitSettings = () => get<GitSettings>("/api/settings/git");

  const saveGitSettings = (body: { userName?: string; userEmail?: string }) =>
    post<GitSettings>("/api/settings/git", body);

  const getLitSources = (signal?: AbortSignal) =>
    get<LitSourcesSettings>("/api/settings/lit-sources", signal);

  const setLitSources = (body: LitSourcesSettings) =>
    post<LitSourcesSettings>("/api/settings/lit-sources", body);

  const getChatLitSources = (sessionId: string, signal?: AbortSignal) =>
    get<ChatLitSources>(`/api/chat/sessions/${encodeURIComponent(sessionId)}/lit-sources`, signal);

  const setChatLitSources = (sessionId: string, disabledLitSources: LitSource[] | null) =>
    put<ChatLitSources>(`/api/chat/sessions/${encodeURIComponent(sessionId)}/lit-sources`, { disabledLitSources });

  const getProjectDefaults = (signal?: AbortSignal) =>
    get<ProjectDefaultsSettings>("/api/settings/projects", signal);

  const setProjectDefaults = (
    githubForNewProjects: boolean,
    githubDefaultPromptSeen?: boolean,
  ) =>
    post<ProjectDefaultsSettings>("/api/settings/projects", {
      githubForNewProjects,
      ...(githubDefaultPromptSeen === undefined ? {} : { githubDefaultPromptSeen }),
    });

  const allowClaudeRootFullAccess = () =>
    post<Record<string, never>>("/api/harnesses/claude-code/root-full-access");

  const getProjectGitStatus = (projectId: string, signal?: AbortSignal) =>
    get<ProjectGitStatus>(`/api/projects/${projectId}/git`, signal);

  const initializeProjectGit = (projectId: string) =>
    post<ProjectGitStatus>(`/api/projects/${projectId}/git/init`);

  const enableProjectGithub = (projectId: string, organization?: string) =>
    post<{ project: Project; git: ProjectGitStatus }>(`/api/projects/${projectId}/github`, {
      ...(organization ? { organization } : {}),
    });

  const disableProjectGithub = (projectId: string) =>
    post<{ project: Project; git: ProjectGitStatus }>(`/api/projects/${projectId}/github/disable`);

  const pushProjectGithub = (projectId: string) =>
    post<{ project: Project; git: ProjectGitStatus }>(`/api/projects/${projectId}/github/push`);

  async function shareProject(projectId: string, options: ShareChoice) {
    const res = await writeResponse(`/api/projects/${projectId}/share`, {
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
    get<{ signedIn: boolean; sharedProject: PublishedProject | null }>(`/api/projects/${projectId}/publish`, signal);

  async function followOperation<T extends object>(started: T | { operationId: string }, invalidates: string, onProgress?: (progress: OperationProgress) => void): Promise<T> {
    if (!("operationId" in started)) return started;
    const scope = workspaceScope();
    const path = `/api/operations/${encodeURIComponent(started.operationId)}`;
    let missed = 0;
    for (;;) {
      let status: OperationStatus<T>;
      try {
        status = await get<OperationStatus<T>>(path);
        missed = 0;
      } catch (error) {
        if (!(error instanceof ConnectionLostError || error instanceof TypeError)) throw error;
        if (++missed > 3) throw error instanceof TypeError ? new ConnectionLostError(m.request_connection_lost(), { cause: error }) : error;
        await new Promise((resolve) => setTimeout(resolve, 1000 * missed));
        continue;
      }
      if (status.error !== null) throw new Error(status.error);
      if (status.result !== null) {
        invalidateWrite(invalidates, scope);
        return status.result;
      }
      onProgress?.(status);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }

  const publishProject = async (projectId: string, options: ShareChoice, onProgress?: (progress: OperationProgress) => void) => {
    const url = `/api/projects/${projectId}/publish`;
    type Published = { sharedProject: PublishedProject; skipped: string[] };
    return followOperation(await post<Published | { operationId: string }>(`${url}?background=true`, options), url, onProgress);
  };

  const getPublicProject = (slug: string, signal?: AbortSignal) =>
    get<{ sharedProject: PublicProject }>(`/api/shared-projects/${encodeURIComponent(slug)}`, signal);

  const importSharedProject = async (path: string, source: SharedSource, onProgress?: (progress: OperationProgress) => void) => {
    const url = `/api/projects/import?path=${encodeURIComponent(path)}&background=true`;
    type Started = OpenedSharedProject | { operationId: string };
    const start = () => {
      if (typeof source === "string") return post<Started>(`${url}&file=${encodeURIComponent(source)}`);
      if (!(source instanceof File)) return post<Started>(`${url}&shared=${encodeURIComponent(source.link)}`);
      return writeResponse(url, {
        method: "POST",
        headers: { "content-type": "application/octet-stream" },
        body: source,
      }).then((r) => json<Started>(r));
    };
    return followOperation(await start(), "/api/projects/import", onProgress);
  };

  const getTelemetry = (signal?: AbortSignal) => get<TelemetrySettings>("/api/settings/telemetry", signal);

  const getBugReports = (signal?: AbortSignal) => get<BugReportSettings>("/api/settings/bug-reports", signal);

  const setBugReports = (linear: boolean) => post<BugReportSettings>("/api/settings/bug-reports", { linear });

  const setTelemetry = (enabled: boolean) =>
    post<TelemetrySettings>("/api/settings/telemetry", { enabled });

  const captureUiEvent = (event: UiEvent): void => {
    void post<{ ok: boolean }>("/api/telemetry/event", event).catch(() => {});
  };

  const reportLocale = (locale: string, signal?: AbortSignal) =>
    writeResponse("/api/telemetry/locale", {
      method: "POST",
      signal,
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ locale }),
    }).then((r) => json<{ locale: string }>(r));

  const getHarnessSetupCommands = (signal?: AbortSignal) =>
    get<Record<HarnessId, HarnessSetupCommands>>("/api/harnesses/setup/commands", signal);

  const getHarnesses = (refresh = false, retryRejected = false, signal?: AbortSignal, harness?: HarnessId) => {
    const params = new URLSearchParams();
    if (refresh) params.set("refresh", "1");
    if (retryRejected) params.set("retry", "1");
    if (harness) params.set("harness", harness);
    const query = params.size > 0 ? `?${params.toString()}` : "";
    return get<{ harnesses: Harness[] }>(`/api/harnesses${query}`, signal).then((r) => {
      for (const model of r.harnesses.flatMap((h) => h.models)) model.parsed.variant.speed ??= model.parsed.variant.fast ? "fast" : null;
      return r.harnesses;
    });
  };

  const listAcpHarnesses = () => get<AcpDefinition[]>("/api/harnesses/acp");
  const listAcpPresets = () => get<AcpPreset[]>("/api/harnesses/acp/presets");
  const saveAcpHarness = (definition: Omit<AcpDefinition, "id">, id?: string) => id
    ? put<AcpDefinition>(`/api/harnesses/acp/${encodeURIComponent(id)}`, definition)
    : post<AcpDefinition>("/api/harnesses/acp", definition);
  const removeAcpHarness = (id: string) => writeResponse(`/api/harnesses/acp/${encodeURIComponent(id)}`, { method: "DELETE" }).then((response) => json<{ ok: boolean }>(response));
  const removeHarnessInstall = (id: HarnessId) => writeResponse(`/api/harnesses/${encodeURIComponent(id)}/install`, { method: "DELETE" }).then(async (response) => {
    if (!response.ok) await json(response);
  });
  const testAcpHarness = (definition: Omit<AcpDefinition, "id">) => post<{ status: string; agentInfo?: { version?: string }; harnessId: AcpDefinition["id"] | null }>("/api/harnesses/acp/test", definition);
  const setChatConfiguration = (sessionId: string, optionId: string, value: string) => post<ChatSession>(`/api/chat/sessions/${sessionId}/configuration`, { optionId, value });

  const getSkills = (signal?: AbortSignal, harness?: string, projectId?: string) => {
    const query = new URLSearchParams({ ...(harness ? { harness } : {}), ...(projectId ? { project: projectId } : {}) });
    return get<{ skills: SkillInfo[] }>(`/api/skills${query.size ? `?${query}` : ""}`, signal);
  };

  const getSkillContent = (name: string, projectId?: string, signal?: AbortSignal, harness?: string | null) =>
    get<{ content: string }>(
      `/api/skills/${encodeURIComponent(name)}?${new URLSearchParams({ ...(projectId ? { project: projectId } : {}), ...(harness ? { harness } : {}) })}`,
      signal,
    ).then((r) => r.content);

  const listLatexTemplates = (signal?: AbortSignal) =>
    get<{ templates: LatexTemplate[] }>("/api/latex-templates", signal).then((r) => r.templates);

  const uploadLatexTemplate = (body: { filename: string; contentBase64: string }) =>
    post<{ template: LatexTemplate }>("/api/latex-templates", body).then((r) => r.template);

  const deleteLatexTemplate = (name: string) =>
    writeResponse(`/api/latex-templates?name=${encodeURIComponent(name)}`, { method: "DELETE" }).then((r) =>
      json<{ ok: boolean }>(r),
    );

  const listUserSkills = (signal?: AbortSignal) =>
    get<{ skills: UserSkill[]; discovery?: SkillDiscovery[] }>("/api/user-skills", signal);

  const uploadUserSkill = (req: { filename: string; contentBase64: string }) =>
    post<{ skill: UserSkill }>("/api/user-skills", req).then((r) => r.skill);

  const deleteUserSkill = (name: string) =>
    writeResponse(`/api/user-skills?name=${encodeURIComponent(name)}`, { method: "DELETE" }).then((r) =>
      json<{ ok: boolean }>(r),
    );

  const getUserSkillContent = (name: string) =>
    get<{ name: string; content: string }>(
      `/api/user-skills/${encodeURIComponent(name)}`,
    ).then((r) => r.content);

  const getInstructions = (signal?: AbortSignal) => get<Instructions>("/api/settings/instructions", signal);

  const saveInstructions = (content: string, baseVersion: string) =>
    put<Instructions>("/api/settings/instructions", { content, baseVersion });

  const updateUserSkill = (name: string, content: string) =>
    put<{ skill: UserSkill }>(
      `/api/user-skills/${encodeURIComponent(name)}`,
      { content },
    ).then((r) => r.skill);

  const listChatSessions = (projectId: string, signal?: AbortSignal) =>
    get<{ sessions: ChatSession[] }>(
      `/api/chat/sessions?projectId=${encodeURIComponent(projectId)}`,
      signal,
    ).then((r) => r.sessions);

  const listNativeChats = (signal?: AbortSignal) =>
    get<{ chats: NativeChat[] }>("/api/chat/native-sessions", signal).then((r) => r.chats);

  const importNativeChat = (projectId: string, chat: NativeChat) =>
    post<{ session: ChatSession }>("/api/chat/native-sessions/import", {
      projectId,
      harness: chat.harness,
      nativeId: chat.nativeId,
      title: chat.title,
    }).then((r) => r.session);

  const listAllChatSessions = (signal?: AbortSignal) =>
    get<{ sessions: ChatSession[] }>("/api/chat/sessions?scope=all", signal).then((r) => r.sessions);

  const searchChatMessages = (query: ChatSearchParams, cursor: string | null, signal?: AbortSignal) => {
    const params = new URLSearchParams({ q: query.q, scope: query.scope });
    if (query.sessionId) params.set("sessionId", query.sessionId);
    if (query.projectId) params.set("projectId", query.projectId);
    if (cursor) params.set("cursor", cursor);
    return get<ChatSearchPage>(`/api/search?${params}`, signal);
  };

  const listSidebarChatSessions = (filter: "active" | "archived" | "all", before: SidebarChatCursor | null, signal?: AbortSignal) => {
    const params = new URLSearchParams({ scope: "sidebar" });
    if (filter !== "all") params.set("archived", String(filter === "archived"));
    if (before) { params.set("beforeUpdatedAt", String(before.updatedAt)); params.set("beforeId", before.id); }
    return get<SidebarChatPage>(`/api/chat/sessions?${params}`, signal);
  };

  const createChatSession = (
    projectId: string,
    harness: HarnessId,
    opts: TurnOptions & { profile?: string | null; disabledLitSources?: LitSource[] } = {},
  ) =>
    post<{ session: ChatSession }>("/api/chat/sessions", { projectId, harness, ...opts }).then(
      (r) => r.session,
    );

  const getChatSession = (sessionId: string) =>
    get<{ session: ChatSession }>(`/api/chat/sessions/${sessionId}`).then((r) => r.session);

  const closeProjectTerminal = (projectId: string, terminalId: string) =>
    writeResponse(`/api/projects/${encodeURIComponent(projectId)}/terminals/${encodeURIComponent(terminalId)}`, { method: "DELETE" })
      .then((r) => json<{ ok: boolean }>(r));
  const deleteChatSession = (sessionId: string) =>
    writeResponse(`/api/chat/sessions/${sessionId}`, { method: "DELETE" }).then((r) =>
      json<{ ok: boolean }>(r).then((result) => { removeSession(sessionId); return result; }),
    );

  const patchChatSession = (sessionId: string, changes: ChatSessionPatch) =>
    patch<{ session: ChatSession }>(`/api/chat/sessions/${sessionId}`, changes).then(
      (r) => r.session,
    );

  const citedMessage = (cited: string) => get<CitedMessage>(`/api/chat/messages/${encodeURIComponent(cited)}`);

  const openSideChat = (sessionId: string, agent?: AgentSelection) =>
    post<{ session: ChatSession }>(`/api/chat/sessions/${sessionId}/side`, { agent }).then(
      (r) => r.session,
    );

  const getChatMessages = (sessionId: string, signal?: AbortSignal) =>
    get<{ messages: ChatMessage[]; queued?: QueuedMessage[]; activeLeafId?: string | null }>(
      `/api/chat/sessions/${sessionId}/messages`,
      signal,
    ).then((r) => ({
      messages: r.messages,
      queued: r.queued ?? [],
      activeLeafId: r.activeLeafId ?? null,
    }));

  const cancelQueuedMessage = (sessionId: string, itemId: string) =>
    writeResponse(`/api/chat/sessions/${sessionId}/queue/${encodeURIComponent(itemId)}`, {
      method: "DELETE",
    }).then((r) => json<{ ok: boolean; removed: boolean }>(r));

  const retryQueuedMessage = (sessionId: string, itemId: string) =>
    post<{ ok: boolean; retried: boolean }>(
      `/api/chat/sessions/${sessionId}/queue/${encodeURIComponent(itemId)}`,
    );

  const steerQueuedMessage = (sessionId: string, itemId: string) =>
    post<{ ok: boolean; steered: boolean }>(
      `/api/chat/sessions/${sessionId}/queue/${encodeURIComponent(itemId)}/steer`,
    );

  const sendChatMessage = (
    sessionId: string,
    text: string,
    opts: TurnOptions = {},
    images?: ChatImageAttachment[],
    annotations?: ChatTextAnnotation[],
    clientTurnId?: string,
    mode?: "steer",
  ) =>
    post<{ ok: boolean; turn?: ChatTurnResult; steered?: boolean }>(
      `/api/chat/sessions/${sessionId}/${opts.agent ? "takeover" : "message"}`, {
      text,
      clientTurnId,
      agent: opts.agent,
      model: opts.model,
      serviceTier: opts.serviceTier,
      permissionMode: opts.permissionMode,
      planMode: opts.planMode,
      reasoningLevel: opts.reasoningLevel,
      images,
      annotations,
      mode,
    },
    );

  /** A positive result confirms admission; absence does not prove rejection. */
  const getChatSubmission = (sessionId: string, clientTurnId: string) =>
    get<{ accepted: boolean }>(
      `/api/chat/sessions/${encodeURIComponent(sessionId)}/submissions/${encodeURIComponent(clientTurnId)}`,
    );

  const compactChatSession = (sessionId: string) =>
    post<{ message: ChatMessage }>(`/api/chat/sessions/${sessionId}/compact`, {});

  const runShellCommand = (sessionId: string, command: string) =>
    post<{ message: ChatMessage }>(`/api/chat/sessions/${sessionId}/shell`, { command });

  const recoverChatTurn = (
    sessionId: string,
    turnId: string,
    action: "retry" | "continue",
    opts: TurnOptions = {},
  ) =>
    post<{ ok: boolean; turn: ChatTurnResult }>(
      `/api/chat/sessions/${sessionId}/turns/${turnId}/recover`,
      { action, ...opts },
    );

  const forkChatTurn = (sessionId: string, messageId: string, text?: string) =>
    post<{ ok: boolean }>(`/api/chat/sessions/${sessionId}/fork`, { messageId, text });

  const selectChatBranch = (sessionId: string, leafId: string) =>
    post<{ ok: boolean }>(`/api/chat/sessions/${sessionId}/branch`, { leafId });

  const interruptChat = (sessionId: string) =>
    post<{ ok: boolean }>(`/api/chat/sessions/${sessionId}/interrupt`);

  const setChatLimitTimer = (sessionId: string, stopped: boolean) =>
    post<{ ok: boolean }>(`/api/chat/sessions/${sessionId}/limit-timer`, { stopped });

  const stopAndArchiveChat = (sessionId: string) =>
    post<ChatSession>(`/api/chat/sessions/${sessionId}/stop-and-archive`);

  const stopBackgroundTask = (sessionId: string, taskId: string) =>
    post<{ ok: boolean }>(`/api/chat/sessions/${sessionId}/background/${encodeURIComponent(taskId)}/stop`);

  const respondChat = (sessionId: string, answer: PromptAnswer) =>
    post<{ ok: boolean }>(`/api/chat/sessions/${sessionId}/respond`, answer);
  const getLocalModels = (signal?: AbortSignal) => get<LocalModelConnection[]>("/api/local-models", signal);
  const discoverLocalModels = (request: { baseUrl: string; apiKey: string }) => post<{ models: string[]; ownedBy?: string | null }>("/api/local-models/discover", request);
  const connectLocalModel = (request: { name: string; baseUrl: string; apiKey: string; model: string; contextWindow: number }) => post<{ model: string; created: boolean }>("/api/local-models", request);
  const checkLocalModel = (id: string) => post<{ models: string[] }>(`/api/local-models/${encodeURIComponent(id)}/check`, {});
  const removeLocalModel = (id: string, model?: string) => writeResponse(`/api/local-models/${encodeURIComponent(id)}${model ? `?${new URLSearchParams({ model })}` : ""}`, { method: "DELETE" }).then((r) => json<{ ok: boolean }>(r));

  const createAgentProfile = (body: { harness: "claude-code" | "codex"; name: string; icon?: AgentIcon }) => post<{ id: string }>("/api/agent-profiles", body);
  const updateAgent = (key: string, body: { name?: string | null; icon?: AgentIcon | null; logo?: string | null }) => patch<unknown>(`/api/agents/${encodeURIComponent(key)}`, body);
  const removeAgentProfile = (id: string) => writeResponse(`/api/agent-profiles/${encodeURIComponent(id)}`, { method: "DELETE" }).then((r) => json<unknown>(r));

  const getOpenCodeProviders = (signal?: AbortSignal) => get<OpenCodeProvider[]>("/api/opencode/providers", signal);
  const addOpenCodeProvider = (body: { provider: string; apiKey: string; name: string; icon?: AgentIcon }) => post<{ id: string }>("/api/opencode/providers", body);
  const replaceOpenCodeProviderKey = (id: string, apiKey: string) => put<unknown>(`/api/opencode/providers/${encodeURIComponent(id)}/key`, { apiKey });
  const removeOpenCodeProvider = (id: string) => writeResponse(`/api/opencode/providers/${encodeURIComponent(id)}`, { method: "DELETE" }).then((r) => json<unknown>(r));
  const removeFoundProvider = (id: string) => writeResponse(`/api/opencode/found-providers/${encodeURIComponent(id)}`, { method: "DELETE" }).then((r) => json<unknown>(r));
  const getOpenCodeIntegrations = (signal?: AbortSignal) => get<OpenCodeIntegration[]>("/api/opencode/integrations", signal);
  const startOpenCodeSignIn = (body: { integration: string; method: string; name: string; icon?: AgentIcon; answer?: Record<string, OpenCodeAnswer> }) => post<OpenCodeSignIn>("/api/opencode/sign-in", body);
  const getOpenCodeSignIn = (attempt: string, signal?: AbortSignal) =>
    get<{ status: "pending" | "complete" | "failed" | "expired"; message?: string }>(`/api/opencode/sign-in/${encodeURIComponent(attempt)}`, signal);
  const sendOpenCodeSignInCode = (attempt: string, code: string) => post<unknown>(`/api/opencode/sign-in/${encodeURIComponent(attempt)}/code`, { code });
  const cancelOpenCodeSignIn = (attempt: string) => writeResponse(`/api/opencode/sign-in/${encodeURIComponent(attempt)}`, { method: "DELETE" }).then((r) => json<unknown>(r));

  const listChatActiveRuns = (signal?: AbortSignal) =>
    get<ChatActiveRun[]>("/api/chat/active-runs", signal);

  const listChatShownRuns = async (signal?: AbortSignal) => {
    const response = await fetch("/api/chat/shown-runs?includeFailures=true", { signal });
    if (response.status === 404) return null;
    const data = await json<ChatShownRun[] | { runs: ChatShownRun[]; failedSessions: string[] }>(response);
    return Array.isArray(data) ? { runs: data } : data;
  };

  const getChatReport = async (sessionId: string, signal?: AbortSignal): Promise<ChatReport | null | false> => {
    const response = await fetch(`/api/chat/sessions/${sessionId}/report`, { signal });
    if (response.status === 404) return false;
    return json<ChatReport | null>(response);
  };

  const listChatReportModels = (sessionId: string, signal?: AbortSignal) =>
    get<{ models: ChatReportRoute[] }>(`/api/chat/sessions/${sessionId}/report/models`, signal).then((r) => r.models);

  const chooseChatReportModel = (sessionId: string, choice: ChatReportChoice) =>
    post<ChatReport>(`/api/chat/sessions/${sessionId}/report/model`, choice);

  const setChatReportEnabled = (sessionId: string, enabled: boolean) =>
    post<ChatReport>(`/api/chat/sessions/${sessionId}/report/enabled`, { enabled });

  const markChatReportRead = (sessionId: string, version: number) =>
    post<ChatReport>(`/api/chat/sessions/${sessionId}/report/read`, { version });

  const refreshChatReport = (sessionId: string) =>
    post<ChatReport>(`/api/chat/sessions/${sessionId}/report/refresh`);

  const getRunMonitor = (runId: string, signal?: AbortSignal) =>
    get<RunMonitor>(`/api/runs/${encodeURIComponent(runId)}/monitor`, signal);

  const editRunChart = ({ runId, viewFrom }: Pick<RunMonitor, "runId" | "viewFrom">, block: number, edit: ChartEdit) => {
    const scope = workspaceScope();
    return patch<unknown>(`/api/runs/${encodeURIComponent(runId)}/view/chart`, {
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
    post<{ flag: Flag; run: Run }>(`/api/runs/${encodeURIComponent(runId)}/flag`, choice);

  const lookNow = (runId: string) =>
    post<{ lookId: string; state: string }>(`/api/runs/${encodeURIComponent(runId)}/look`);

  const dismissShownRun = (sessionId: string, runId: string) =>
    post<{ dismissed: true }>(`/api/chat/sessions/${encodeURIComponent(sessionId)}/shown-runs/${encodeURIComponent(runId)}/dismiss`);

  const getSubagentTranscript = (sessionId: string, partId: string, signal?: AbortSignal) =>
    get<ChatPart | null>(`/api/chat/sessions/${sessionId}/subagent?partId=${encodeURIComponent(partId)}`, signal);

  const listProjectSwarms = (projectId: string, signal?: AbortSignal) =>
    get<{ swarms: Swarm[] }>(`/api/projects/${encodeURIComponent(projectId)}/swarms`, signal).then((r) => r.swarms);

  const createSwarm = (
    projectId: string,
    body: { sessionId?: string; sourceSessionId?: string; title?: string; goal: string; config: SwarmConfig },
  ) => post<SwarmDetail>(`/api/projects/${encodeURIComponent(projectId)}/swarms`, body);

  const getSwarm = (swarmId: string, signal?: AbortSignal) =>
    get<SwarmDetail>(`/api/swarms/${encodeURIComponent(swarmId)}`, signal);

  const getSessionSwarm = (sessionId: string, signal?: AbortSignal) =>
    get<SwarmDetail | { swarm: null }>(`/api/chat/sessions/${encodeURIComponent(sessionId)}/swarm`, signal).then(
      (r) => (r.swarm ? r : null),
    );

  const postSwarmMessage = (swarmId: string, body: { body: string; replyTo?: number | null }) =>
    post<{ post: SwarmPost }>(`/api/swarms/${encodeURIComponent(swarmId)}/posts`, body).then((r) => r.post);

  const markSwarmRead = (swarmId: string, postId: number) =>
    post<{ ok: boolean }>(`/api/swarms/${encodeURIComponent(swarmId)}/read`, { postId });

  const controlSwarm = (
    swarmId: string,
    action: "pause" | "resume" | "stop" | "limits",
    options?: SwarmControlOptions,
  ) =>
    post<SwarmDetail>(`/api/swarms/${encodeURIComponent(swarmId)}/control`, { action, ...options });

  const switchSwarmMemberAgent = (swarmId: string, memberId: string, agent: AgentSelection) =>
    post<SwarmDetail>(
      `/api/swarms/${encodeURIComponent(swarmId)}/members/${encodeURIComponent(memberId)}/agent`,
      { agent },
    );

  const controlSwarmCheckin = (
    swarmId: string,
    action: "now" | "pause" | "resume" | "set_interval" | "ensure",
    intervalMs?: number,
  ) =>
    post<SwarmDetail>(`/api/swarms/${encodeURIComponent(swarmId)}/checkin`, {
      action,
      ...(intervalMs !== undefined ? { intervalMs } : {}),
    });

  const answerSwarmQuestion = (
    swarmId: string,
    questionId: string,
    body: { answers?: string[]; note?: string },
  ) =>
    post<{ question: SwarmQuestion }>(
      `/api/swarms/${encodeURIComponent(swarmId)}/questions/${encodeURIComponent(questionId)}/answer`,
      body,
    ).then((r) => r.question);

  const getSystemMetrics = () =>
    get<SystemMetrics>("/api/system/metrics");

  const getComputeGpus = (backend: string, signal?: AbortSignal) =>
    fetch(`/api/compute/gpus?${new URLSearchParams({ backend })}`, { signal })
      .then((r) => r.status === 404 ? null : json<ComputeGpus>(r));

  return {
    projectFileUrl,
    absoluteFileUrl,
    overleafUploadUrl,
    trackioRunUrl,
    artifactUrl,
    runImageUrl,
    chatAttachmentUrl,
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
    sendChatMessage,
    getChatSubmission,
    compactChatSession,
    runShellCommand,
    recoverChatTurn,
    forkChatTurn,
    selectChatBranch,
    interruptChat,
    setChatLimitTimer,
    stopAndArchiveChat,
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
    getOpenCodeProviders,
    getModelFeed,
    getAnnouncement,
    dismissAnnouncement,
    addOpenCodeProvider,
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
