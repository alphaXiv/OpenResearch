export interface AccountFailure {
  kind: string;
  apiUrl: string;
  status: number | null;
}

export interface Acknowledged {
  ok: boolean;
}

export type AcpDefinition = { id: `acp:${string}`; name: string; executable: string; arguments: string[]; };

export type AcpPreset = { id: `acp:${string}`; name: string; executable: string; arguments: string[]; setupUrl: string; needsConnectionAdapter: boolean; };

export interface AcpTest {
  status: TestStatus;
  agentInfo: unknown;
  capabilities: unknown;
  harnessId: `acp:${string}` | null;
}

export interface ActiveRun {
  sessionId: string;
  run: ApiRun;
  experimentName: string | null;
}

export interface ActiveRuns {
  count: number;
  runs: unknown[];
}

export interface AddedHost {
  host: string;
}

export type AgentIcon = { color?: AgentIconColor; } & ({ brand: true; } | { glyph: string; } | { emoji: string; } | { image: { type: "image/webp" | "image/png"; data: string; }; });

export type AgentIconColor = "gray" | "red" | "orange" | "amber" | "green" | "teal" | "blue" | "indigo" | "purple" | "pink";

export interface AgentSpend {
  harness: string;
  currency: string;
  dayMicros: number[];
  unpriced: number;
}

export interface Announcement {
  id: string;
  message: string;
  link?: AnnouncementLink;
  until?: Day;
}

export interface AnnouncementLink {
  label: string;
  url: string;
}

export interface AnnouncementReply {
  announcement: Announcement | null;
}

export interface ApiRun {
  id: string;
  experimentId: string;
  status: RunStatus;
  commitSha?: string;
  resultMarkdown?: string;
  updatedAt: number;
  startedAt?: number;
  exitCode?: number;
  contact: Contact | null;
  cancelling: boolean;
  cancelError?: string;
  cancelUnconfirmed: number[] | null;
  waitingReason: string | null;
  host: string | null;
  cancelReason?: string;
  createdAt: number;
  endedAt?: number;
  logError?: string;
  projectId: string;
  backend: Record<string, unknown> | null;
  command?: string;
  lostReason: string | null;
  noticeError: string | null;
  chatSessionId?: string;
  logCollection?: LogCollection;
  logCollectionError?: string;
  monitor: RunMonitorSummary | null;
  outcome: RunOutcome | null;
}

export interface ArchivedExperiments {
  ids: string[];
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

export interface BackendCapabilities {
  id: string;
  label: string;
  remote: boolean;
  flavors: boolean;
  requiresFlavor: boolean;
  sourceTransport: string;
}

export interface BackendList {
  backends: BackendCapabilities[];
}

export interface BackendSpend {
  backend: string;
  currency: string;
  dayMicros: number[];
  unpriced: number;
}

export interface Background {
  count: number;
  since: number;
  tasks: BackgroundTask[];
}

export interface BackgroundTask {
  id: string;
  name: string;
  chat?: boolean;
}

export type Better = "lower" | "higher";

export type Binding =
  | Versus
  | SignalValue | null;

export interface BugReportSettings {
  linear: boolean;
}

export interface BuildNotes {
  base: string;
  commits: string[];
}

export interface ChangedFile {
  path: string;
  status: ChangedStatus;
  oldPath?: string;
}

export type ChangedStatus = "added" | "modified" | "deleted" | "renamed" | "untracked";

export interface ChatCompute {
  runs: number;
  costMicros: number;
  currency: string;
  running: boolean;
  unpriced: number;
}

export interface ChatExperiment {
  experiment: LocalExperiment;
  projectName: string;
  currentRun: ExperimentRun | null;
}

export interface ChatExperiments {
  experiments: ChatExperiment[];
}

export type ChatList =
  | SidebarPage
  | SessionList;

export interface ChatLitSourceSettings {
  disabledLitSources: LitSource[] | null;
}

export interface ChatMessages {
  messages: WireMessage[];
  queued: QueuedMessage[];
  activeLeafId: string | null;
}

export type ChatMoved =
  | MovedChat
  | PendingMove;

export interface ChatReply {
  session: ChatSession;
  reportedModel: string | null;
}

export interface ChatReport {
  body: string | null;
  version: number | null;
  read: boolean;
  updatedAt: number | null;
  enabled: boolean;
  writing: boolean;
  error: ReportError | null;
  needsModel: NeedsModel | null;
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

export interface ChatSession {
  id: string;
  projectId: string;
  pendingProject: PendingProject | null;
  harness: HarnessId;
  profile: string | null;
  harnessName: string | null;
  harnessOptions: HarnessOptions | null;
  nativeConfiguration: unknown;
  nativeModels: HarnessModel[] | null;
  title: string | null;
  titleSource: string | null;
  suggestedProjectName: string | null;
  model: string | null;
  serviceTier: string | null;
  permissionMode: string | null;
  planMode: boolean;
  reasoningLevel: string | null;
  archived: boolean;
  createdAt: number;
  updatedAt: number;
  busy: boolean;
  contextUsage: ContextUsage | null;
  activeLeafId: string | null;
  sideParentSessionId: string | null;
  delegate: Delegate | null;
  swarmId: string | null;
  goal: string | null;
  limitTimerStopped: boolean | null;
}

export interface ChatSpend {
  agent: Money[];
  compute: ChatCompute | null;
}

export interface ChatTurnResult {
  turnId: string;
  queued: boolean;
  existing: boolean;
}

export interface ChatWatch {
  lookId: string;
  at: number;
  runIds: string[];
  keys: Record<string, string>;
  summary: WatchSummary | null;
}

export type ChatWorktree =
  | NoWorktree
  | SessionWorktree;

export interface CheckedModels {
  models: string[];
}

export type CheckoutRoot = "worktree" | "clone" | "branch" | "abs";

export interface CitedMessage {
  projectId: string | null;
  sessionId: string;
  messageId: string;
  harness: HarnessId | null;
  preview: string;
}

export interface CodeTree {
  root: CheckoutRoot;
  path: string | null;
  branch: string | null;
  entries: string[];
  truncated: boolean;
}

export interface ComputeDefault {
  backend: ComputeTargetId;
  flavor?: string | null;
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

export interface ComputeGpus {
  sampledAt: number;
  machines: ComputeMachine[];
  gaps: string[];
  flavors: Record<string, string>;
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

export type ComputeTargetId = "local" | "tinker" | "hf" | "modal" | "k8s" | "ssh" | "slurm" | "ray" | "vercel" | "openresearch";

export interface ConnectedModel {
  model: string;
  created: boolean;
}

export type Contact =
  | { since: number; cause: string; type: "unreachable"; }
  | { since: number; cause: string; type: "needs_auth"; }
  | { since: number; detail: string; type: "unreconciled"; }
  | { since: number; count: number; type: "stopping"; };

export interface ContainerCheck {
  reference: string;
  ready: boolean;
  error: string | null;
}

export interface ContextUsage {
  usedTokens: number;
  contextWindow?: number;
  compactAt?: number;
  cacheTtlSecs?: number;
  cacheWarmedAt?: number;
}

export interface CreatedId {
  id: string;
}

export interface CreatedProject {
  project: Project;
  githubPublicationError: string | null;
}

export interface CurrentUser {
  id: string;
  email: string;
  firstName: string | null;
  lastName: string | null;
  alphaxivUrl: string | null;
}

export interface DataDirSettings {
  current: string;
  defaultPath: string;
  isDefault: boolean;
  source: DataDirSource;
}

export type DataDirSource = "env" | "config" | "xdg" | "default";

export interface DataDirValidation {
  ok: boolean;
  error?: string;
  treeBytes?: number;
  freeBytes?: number | null;
  sameFilesystem?: boolean;
}

export type Day = string;

export type DegradedState = "stale" | "rebuilding";

export interface Delegate {
  parentId: string;
  depth: number;
  notifies: boolean;
  state: string | null;
  answer: string | null;
  error: string | null;
  asking: string | null;
}

export interface DeletedExperiment {
  ok: boolean;
  branchCommit: string | null;
  experiment: LocalExperiment;
  runs: number;
}

export interface DeletedProject {
  ok: boolean;
  artifactsError?: string | null;
}

export interface DemoSelection {
  profile: string | null;
  harness: HarnessId;
  model: string | null;
  permissionMode: string | null;
  reasoningLevel: string | null;
}

export interface DiffPayload {
  diff: string;
  truncated: boolean;
  bytesRead: number;
  byteLimit: number;
}

export interface DiscoveredModels {
  models: string[];
  ownedBy: string | null;
}

export interface Dismissed {
  dismissed: boolean;
}

export type DispatchState = "queued" | "retrying" | "blocked" | "steering";

export type Does = "stop" | "ask";

export interface Done {
  ok: boolean;
}

export type Done2 = Record<string, never>;

export interface EngineHost {
  alias: string;
  root: string;
  status: HostStatus;
  class: HostAuthClass | null;
  sinceMs: number;
  nextRetryMs: number | null;
  cause: string | null;
}

export interface EnvRequestVar {
  name: string;
  description?: string;
  secret: boolean;
  pattern?: string;
  example?: string;
  savedTo?: EnvScope;
}

export type EnvScope = "global" | "project";

export interface EnvSettings {
  vars: EnvVar[];
  projectVars?: EnvVar[];
}

export interface EnvVar {
  key: string;
  maskedValue: string;
  value: string | null;
  description: string | null;
  inProcessEnv: boolean;
}

export type ErrorBody =
  | FileChanged
  | Unlisted
  | FieldErrors
  | TooSoon
  | PageUnavailable
  | Message;

export interface Estimate {
  loMs: number | null;
  midMs: number | null;
  hiMs: number | null;
  at: number;
  pending: boolean;
  pastLimitMs?: number | null;
  floor: boolean;
  untimed?: string[];
}

export interface EstimateReply {
  text: string;
}

export interface ExperimentCommit {
  sha: string;
  subject: string;
  committedAt: number;
}

export interface ExperimentCommits {
  commits: ExperimentCommit[];
}

export interface ExperimentList {
  experiments: LocalExperiment[];
  project: Project;
}

export interface ExperimentReply {
  experiment: LocalExperiment;
}

export interface ExperimentRun {
  id: string;
  experimentId: string;
  status: RunStatus;
  commitSha?: string;
  resultMarkdown?: string;
  updatedAt: number;
  startedAt?: number;
  exitCode?: number;
  contact: Contact | null;
  cancelling: boolean;
  cancelError?: string;
  cancelUnconfirmed: number[] | null;
  waitingReason: string | null;
  host: string | null;
  cancelReason?: string;
  createdAt: number;
  endedAt?: number | null;
  logError?: string;
  projectId: string;
  backend: Record<string, unknown> | null;
  command?: string;
  lostReason: string | null;
  noticeError: string | null;
  chatSessionId?: string;
  logCollection?: LogCollection;
  logCollectionError?: string;
  monitor: RunMonitorSummary | null;
  outcome: RunOutcome | null;
  cancelRequested: boolean;
}

export interface ExperimentStatus {
  experiment: LocalExperiment;
  parentBranch: string | null;
  projectRunCommand: string | null;
  runs: ApiRun[];
  selected: string | null;
  monitor: unknown;
  monitorError: string | null;
  scheduler?: unknown;
}

export type FailureCause = "sign_in" | "usage_limit" | "credits" | "model_unavailable" | "context_full" | "overloaded" | "network";

export interface FeaturedModel {
  model: string;
}

export interface FieldErrors {
  error: string;
  fields: Record<string, string[]>;
}

export interface FileActionResult {
  ok: boolean;
  path: string;
}

export interface FileChanged {
  error: string;
  code: string;
  currentVersion: string | null;
  exists: boolean;
}

export interface FileManagerInfo {
  os: string;
  name: string | null;
}

export type FilePresentation = "image" | "audio" | "video" | "pdf" | "text" | "unknown" | "download";

export type FlagState = "raised" | "waking" | "agent_looking" | "waiting" | "asking";

export interface FlagSummary {
  id: string;
  state: FlagState;
  template: string | null;
  text: string | null;
  bindings: Record<string, Binding> | null;
  handback?: number | null;
}

export type GitConfigScope = "local" | "global";

export interface GitIdentity {
  name: string | null;
  email: string | null;
  nameSource: GitConfigScope | null;
  emailSource: GitConfigScope | null;
}

export type GitInstalled = Record<string, never>;

export interface GitRemote {
  name: string;
  url: string;
}

export interface GitSettings {
  gitVersion: string | null;
  userName: string | null;
  userEmail: string | null;
  ghInstalled: boolean;
  githubAuthenticated: boolean;
}

export type GitState = "notRepository" | "unborn" | "ready" | "detached" | "invalid";

export interface GithubLogin {
  login: string | null;
}

export interface GithubOrganizationList {
  organizations: string[];
}

export interface GithubReply {
  project: Project;
  git: ProjectGitStatus;
}

export interface GithubSync {
  ghInstalled: boolean;
  authenticated: boolean;
  enabled: boolean;
  owner: string;
  repo: string;
  url: string | null;
  syncStatus: string | null;
}

export interface GlobalWorkspaceState {
  lastLocation: string | null;
  railOpen: boolean;
  panelWidth: number;
  railWidth?: number;
  experimentsView: WorkspaceExperimentsView;
}

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

export type HarnessId =
  | "claude-code" | "codex" | "opencode" | "cursor" | "antigravity"
  | `acp:${string}`;

export interface HarnessModel {
  id: string;
  contextWindow?: number;
  reasoningLevels?: OptionChoice[];
  displayName?: string;
  description?: string;
  defaultReasoningLevel?: string;
  serviceTiers?: OptionChoice[];
  imageInput?: boolean;
  resolvedModel?: string;
  free?: boolean;
  icon?: ModelIcon;
  parsed: ModelName;
}

export interface HarnessOptions {
  permissionModes: OptionChoice[];
  defaultPermissionMode: string | null;
  planActivation: PlanActivation | null;
  reasoningLevels: OptionChoice[];
  defaultReasoningLevel: string | null;
}

export interface HarnessSetupCommands {
  install: string;
  installUrl: string | null;
  managedFrom: string;
  login: string;
  update: string;
  requiresNpm: boolean;
}

export interface Headline {
  name: string;
  label: string;
  value: SignalValue | null;
}

export interface HfOrg {
  name: string;
  plan: string | null;
  canPay: boolean | null;
  role: string | null;
}

export interface HfSettings {
  configured: boolean;
  source: string | null;
  maskedToken: string | null;
  validationStatus: string;
  validationError: string | null;
  username: string | null;
  jobsWrite: boolean | null;
  sourceStaging: boolean | null;
  sourceStagingError: string | null;
  namespace: string | null;
  namespaceSource: string | null;
  namespaceError: string | null;
  orgs: HfOrg[];
}

export type HostAuthClass = "key" | "interactive";

export type HostStatus = "idle" | "connecting" | "live" | "backoff" | "needs_auth";

export type InstallChannel = "installer" | "app-bundle" | "appimage" | "portable" | "cargo" | "homebrew" | "nix" | "unknown";

export interface InstalledCli {
  link: string;
  dir: string;
  target: string;
  onPath: boolean;
  alreadyCurrent: boolean;
}

export interface InstanceList {
  instances: RunInstance[];
}

export interface Instructions {
  content: string;
  version: string;
  path: string;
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

export interface LastTurn {
  state: string;
  startedAt: number;
  errorKind: string | null;
  error: string | null;
}

export interface LatexCompileResult {
  ok: boolean;
  pdfPath: string | null;
  engine: string;
  note: string | null;
  hadErrors: boolean;
  log: string;
}

export interface LatexEngine {
  engine: string | null;
  hint: string | null;
  installCommand: string | null;
}

export interface LatexTemplate {
  name: string;
  entry: string;
  supportFiles: string[];
  bytes: number;
  updatedAt: number;
}

export interface LatexTemplateList {
  templates: LatexTemplate[];
}

export type LitSource =
  | "alphaxiv"
  | "openalex"
  | "biorxiv"
  | "pubmed";

export interface LitSourcesSettings {
  alphaxiv: boolean;
  openalex: boolean;
  biorxiv: boolean;
  pubmed: boolean;
}

export interface LocalExperiment {
  id: string;
  projectId: string;
  parentExperimentId: string | null;
  slug: string;
  branchName: string;
  title: string | null;
  description: string | null;
  runCommand: string;
  agentStatus: string;
  createdAt: number;
  updatedAt: number;
  chatSessionId: string | null;
  archived: boolean;
}

export interface LocalGpu {
  name: string;
  memMib: number | null;
}

export interface LocalHardware {
  hostname: string;
  os: string;
  arch: string;
  chip: string | null;
  osName: string | null;
  model: string | null;
  laptop: boolean;
  cpuCount: number;
  memBytes: number | null;
  gpus: LocalGpu[];
}

export interface LocalModelConnection {
  id: string;
  name: string;
  baseUrl: string;
  models: Record<string, number>;
  hasApiKey: boolean;
  icon: AgentIcon | null;
  logo?: string;
}

export interface LocaleReply {
  locale: string;
}

export interface LogChunk {
  generation: string;
  offset: number;
  dataBase64: string;
  nextCursor: number;
  eof: boolean;
}

export type LogCollection = "pending" | "failed";

export type MaybeSwarm =
  | SwarmDetail
  | NoSwarm;

export interface MemberFailing {
  cause: FailureCause | null;
  resetsAt: number | null;
}

export interface Message {
  error: string;
}

export interface MessageEvent {
  sessionId: string;
  message: WireMessage;
}

export type MessagePhase = "commentary" | "final_answer";

export interface MessageReply {
  message: WireMessage;
}

export interface MilestoneAnswer {
  noted: boolean;
  why?: string;
}

export interface ModalSettings {
  tokenConfigured: boolean;
  tokenSource: string | null;
  maskedTokenId: string | null;
  maskedTokenSecret: string | null;
  processEnv: boolean;
}

export interface ModelFeed {
  featured: FeaturedModel[];
  nudge: ModelNudge | null;
  releases: Record<string, Day>;
}

export interface ModelIcon {
  type: ModelIconType;
  data: string;
}

export type ModelIconType = "image/png" | "image/webp";

export interface ModelName {
  key: string;
  family: string;
  series: string;
  version: number[] | null;
  label: string;
  variant: ModelVariant;
  variantRank: number;
  superseded: boolean;
}

export interface ModelNudge {
  id: string;
  model: string;
  kind: NudgeKind;
  until?: string;
  message?: string;
  colors: NudgeColors;
}

export interface ModelVariant {
  effort: string | null;
  speed: string | null;
  fast: boolean;
  thinking: boolean;
  context: string | null;
}

export interface Money {
  micros: number;
  currency: string;
}

export type MonitorTone = "starting" | "running" | "flag" | "done" | "failed" | "stopped" | "revising";

export interface MoveOutcome {
  path: string;
  oldPathLeft?: string;
}

export type MovePhase = "preparing" | "copying" | "verifying" | "finalizing";

export interface MoveProgress {
  phase: MovePhase;
  copiedBytes: number;
  totalBytes: number;
}

export interface MovedChat {
  project: Project;
  pending: boolean;
}

export interface NativeChat {
  harness: string;
  nativeId: string;
  title: string | null;
  cwd: string | null;
  updatedAt: number;
}

export interface NativeChats {
  chats: NativeChat[];
}

export interface NativePermissionChoice {
  id: string;
  label: string;
  kind: string;
}

export interface NeedsModel {
  same: boolean;
}

export interface NoSwarm {
  swarm: null;
}

export interface NoWorktree {
  exists: boolean;
}

export interface NudgeColors {
  from: string;
  to: string;
  icon?: string;
}

export type NudgeKind = "new" | "trial";

export interface OkReply {
  ok: boolean;
}

export interface OnboardingCompleted {
  project: Project;
  selection: DemoSelection;
}

export interface OpenCodeProvider {
  id: string;
  name: string;
  icon?: AgentIcon;
  logo?: string;
  kind: ProviderKind;
  keyEnding?: string;
  canonical?: string;
}

export interface OpenCodeSignIn {
  attempt: string;
  url: string;
  mode: OpenCodeSignInMode;
  instructions: string;
}

export type OpenCodeSignInMode = "auto" | "code";

export type OpenCodeSignInStatus =
  | { status: "pending"; }
  | { status: "complete"; }
  | { message: string; status: "failed"; }
  | { status: "expired"; };

export type OpenResearchAccount =
  | { loggedIn: boolean; apiUrl: string | null; user: CurrentUser | null; }
  | { failure: AccountFailure; };

export interface OpenResearchSettings {
  loggedIn: boolean;
  apiUrl: string | null;
  orgs: string[];
  organizations: Org[] | null;
  sshKeyStatus: SshKeyStatus;
  sshKeyPath?: string | null;
  sshKeyToAdd?: SshKeyToAdd | null;
  error: string | null;
}

export interface Operation {
  phase: string;
  bytes: number;
  totalBytes: number | null;
  result: unknown;
  error: string | null;
}

export interface OptionChoice {
  id: string;
  label: string;
  description?: string;
}

export interface Org {
  id: string;
  name: string;
  createdBy: string;
}

export type OrxKind = "task" | "message" | "answer" | "question" | "run" | "other";

export interface OrxSource {
  kind: OrxKind;
  from?: string;
  status?: string;
  postIds?: number[];
}

export interface OverleafLink {
  projectId: string;
  host: string;
  url: string;
}

export interface OverleafLive {
  key: string;
  status: OverleafLiveStatus | null;
}

export type OverleafLiveState = "connecting" | "live" | "stopped";

export interface OverleafLiveStatus {
  state: OverleafLiveState;
  error: string | null;
  needsSession: boolean;
  note: string | null;
}

export interface OverleafRemote {
  remoteChanged: boolean;
}

export interface OverleafSession {
  hasSession: boolean;
  source?: string;
}

export interface OverleafSettings {
  hasToken: boolean;
  hasSession: boolean;
}

export interface OverleafState {
  hasToken: boolean;
  hasSession: boolean;
  link: OverleafLink | null;
}

export interface OverleafSyncResult {
  ok: boolean;
  pulled: string[];
  pushed: string[];
  conflicts: string[];
  note: string | null;
}

export interface OverleafToken {
  hasToken: boolean;
}

export interface PageUnavailable {
  error: string;
  host: string | null;
  since: number;
  contact: string;
}

export interface PaperHit {
  paperId: string;
  title: string;
  snippet: string | null;
}

export interface PaperHits {
  papers: PaperHit[];
}

export interface PendingMove {
  pending: boolean;
}

export interface PendingProject {
  name: string;
  path: string;
  proposal: string | null;
  requestedAt: number;
}

export interface PickedFolder {
  path: string | null;
}

export type PlanActivation = "permission" | "command";

export interface PlanCredits {
  balance: string | null;
  unlimited: boolean;
}

export type PlanError =
  | { version: string; kind: "unsupported"; }
  | { message: string; kind: "failed"; };

export interface PlanExtraUsage {
  usedMicros: number;
  limitMicros: number | null;
  currency: string;
}

export interface PlanResets {
  available: number;
  credits: ResetCredit[] | null;
}

export interface PlanUsage {
  harness: "claude-code" | "codex";
  profile?: string;
  plan: string | null;
  account: string | null;
  windows: PlanWindow[];
  credits?: PlanCredits;
  extraUsage?: PlanExtraUsage;
  resets?: PlanResets;
  readAt: string | null;
  error?: PlanError;
}

export interface PlanWindow {
  minutes: number | null;
  model: string | null;
  remainingPercent: number;
  resetsAt: string | null;
}

export interface Prewarmed {
  ok: boolean;
}

export interface ProcessSample {
  pid: number;
  name: string;
  cpuPercent: number;
  memBytes: number;
}

export type ProfilePaper = { paperId: string; title: string | null; };

export interface Project {
  id: string;
  name: string;
  slug: string;
  githubOwner: string;
  githubRepo: string;
  githubSyncEnabled: boolean;
  baselineBranch: string;
  repoPath: string;
  runCommand: string | null;
  paperId: string | null;
  icon?: ProjectIcon;
  proposal?: string;
  createdAt: number;
  updatedAt: number;
  artifactsDir: string;
  filesDir: string;
  path: string;
  githubEnabled: boolean;
  scratch: boolean;
  unnamed: boolean;
  githubUrl: string | null;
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

export interface ProjectActivityList {
  activity: ProjectActivity[];
}

export interface ProjectArtifacts {
  dir: string;
  entries: ArtifactEntry[];
  truncated: boolean;
}

export interface ProjectDefaultsSettings {
  githubForNewProjects: boolean;
  githubDefaultPromptSeen: boolean;
  ghInstalled: boolean;
  githubAuthenticated: boolean;
}

export interface ProjectFile {
  path: string;
  content: string;
  truncated: boolean;
  binary: boolean;
  notFound: boolean;
  root: CheckoutRoot;
  presentation: FilePresentation;
  version: string | null;
}

export interface ProjectGitStatus {
  path: string;
  gitVersion: string | null;
  initialized: boolean;
  baselineBranch: string;
  currentBranch: string | null;
  clean: boolean | null;
  remotes: GitRemote[];
  identity: GitIdentity;
  github: GithubSync;
}

export type ProjectIcon =
  | AgentIcon
  | { color?: AgentIconColor; file: string; };

export interface ProjectLink {
  signedIn: boolean;
  sharedProject: PublishedProject | null;
}

export interface ProjectList {
  projects: Project[];
}

export interface ProjectPathStatus {
  gitVersion: string | null;
  gitInstallable?: boolean;
  resolvedPath: string | null;
  exists: boolean | null;
  directory: boolean | null;
  empty: boolean | null;
  initialized: boolean | null;
  gitState: GitState | null;
  githubOwner?: string | null;
  githubRepo?: string | null;
}

export interface ProjectReply {
  project: Project;
}

export interface ProjectRunList {
  runs: ApiRun[];
  experimentTitles: Record<string, string>;
  stages?: Record<string, unknown[]>;
}

export type ProjectSettings = { compute?: ComputeDefault; agent?: StoredAgentSelection; disabledLitSources?: LitSource[]; slurm?: SlurmDefaults; k8sNamespace?: string; };

export interface ProjectStarterPrompts {
  prompts: StarterPrompt[] | null;
  blank: boolean;
}

export type ProviderKind = "key" | "oauth";

export interface PublicNetwork {
  ip: string;
  isDatacenter: boolean | null;
}

export interface PublicProject {
  slug: string;
  url: string;
  name: string;
  byteSize: number;
  publisher: string | null;
}

export interface PublishedProject {
  id: string;
  slug: string;
  url: string;
  sourceProjectId: string;
  name: string;
  byteSize: number;
  publishedAt: string;
}

export interface QueueRemoved {
  ok: boolean;
  removed: boolean;
}

export interface QueueRetried {
  ok: boolean;
  retried: boolean;
}

export interface QueuedList {
  sessionId: string;
  items: QueuedMessage[];
}

export interface QueuedMessage {
  id: string;
  text: string;
  orx?: OrxSource | null;
  planMode?: boolean | null;
  canSteer?: boolean;
  dispatchState: DispatchState;
  nextRetryAt?: number | null;
  error?: string | null;
}

export interface RayPreflight {
  reachable: boolean;
  address: string;
  rayVersion: string | null;
  error: string | null;
}

export interface RaySettings {
  address: string | null;
  resolvedAddress: string;
  source: string;
}

export type RecoveryAction = "retry" | "continue";

export type ReleaseChannel = "stable" | "canary";

export interface RemoteHosts {
  hosts: SshHost[];
}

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
  uiPreferences: RemoteUiPreferences;
  canStartNewHost: boolean;
}

export type RemoteSessionStatus = "connecting" | "needsInstall" | "needsUpdate" | "needsLocalUpdate" | "applying" | "connected" | "reconnecting" | "restarting" | "disconnected";

export interface RemoteSessions {
  sessions: RemoteSessionInfo[];
}

export interface RemoteUiPreferences {
  theme: string | null;
  locale: string | null;
}

export interface RepoAccess {
  canPush: boolean;
}

export interface RepoPreview {
  repo: string;
}

export interface ReportError {
  message: string;
  at: number | null;
}

export interface ReportModel {
  harness: HarnessId;
  profile: string | null;
  model: string;
}

export interface ReportModelList {
  models: ReportModel[];
}

export interface ResearchProfile {
  researchAreas: string[];
  otherArea: string | null;
  background: string | null;
  papers: ProfilePaper[];
}

export interface ResetCredit {
  id: string;
  title: string | null;
  description: string | null;
  expiresAt: string | null;
}

export type ResetOutcome = "reset" | "nothingToReset" | "noCredit" | "alreadyRedeemed";

export interface ResolvedPaper {
  paperId: string;
  title: string | null;
  authors?: string[];
  publishedAt?: number;
  repoUrl: string | null;
  repoStars: number | null;
}

export interface ResolvedPaperReply {
  paper: ResolvedPaper;
}

export type RetryOwner = "native" | "orx";

export type RunBannerLevel = "line" | "strip";

export interface RunEngineSettings {
  enabled: boolean;
  forcedBy: string | null;
}

export interface RunInstance {
  id: string;
  experimentId: string;
  status: RunStatus;
  commitSha?: string;
  resultMarkdown?: string;
  updatedAt: number;
  startedAt?: number;
  exitCode?: number;
  contact: Contact | null;
  cancelling: boolean;
  cancelError?: string;
  cancelUnconfirmed: number[] | null;
  waitingReason: string | null;
  host: string | null;
  cancelReason?: string;
  createdAt: number;
  endedAt?: number;
  logError?: string;
  projectId: string;
  backend: Record<string, unknown> | null;
  command?: string;
  lostReason: string | null;
  noticeError: string | null;
  chatSessionId?: string;
  logCollection?: LogCollection;
  logCollectionError?: string;
  monitor: RunMonitorSummary | null;
  outcome: RunOutcome | null;
  projectName?: string;
}

export interface RunMonitorSummary {
  tone: MonitorTone;
  whole: number | null;
  stageOrder: StageOrder;
  stage: SummaryStage | null;
  headline: Headline | null;
  logError: string | null;
  sentence: Sentence | null;
  bindings: Record<string, Binding>;
  signals: Record<string, SignalSpec>;
  estimate: Estimate | null;
  limitEndsAt: number | null;
  flag: FlagSummary | null;
  setup: Setup | null;
  generation: string;
  asOf: number;
  availability?: SummaryAvailability;
  unavailable?: string;
  segments?: Segment[];
  rev: number;
}

export interface RunOutcome {
  by: StopBy;
  at: number;
  reason: string | null;
  rule?: RunRule;
}

export interface RunReply {
  run: ApiRun;
}

export interface RunRule {
  name: string;
  does: Does;
  text: string;
}

export type RunStatus = "submitting" | "starting" | "running" | "done" | "failed" | "cancelled" | "lost";

export interface RunningAgents {
  running: boolean;
  agents: unknown[];
}

export interface SavedFile {
  ok: boolean;
  root: CheckoutRoot;
  bytesWritten: number;
  version: string;
}

export interface SavedLatexTemplate {
  template: LatexTemplate;
}

export interface SavedModalToken {
  tokenConfigured: boolean;
  tokenSource: string;
  processEnv: boolean;
  maskedTokenId: string;
  maskedTokenSecret: string;
}

export interface SavedUserSkill {
  skill: UserSkill;
}

export interface ScrollPosition {
  top: number;
  left: number;
}

export interface Segment {
  weight: number;
  fill: number | null;
}

export type Sent =
  | TurnReply
  | Steered;

export interface Sentence {
  template: string;
  t: number;
}

export interface SessionList {
  sessions: SidebarChat[];
}

export interface SessionReply {
  session: ChatSession;
}

export interface SessionWorktree {
  exists: boolean;
  branch: string | null;
  baselineBranch: string;
  baseSha: string;
  files: ChangedFile[];
  diff: DiffPayload;
}

export interface Setup {
  line: string | null;
  stage: string | null;
  startsAt: number | null;
}

export type SetupCommandsByAgent = Record<string, HarnessSetupCommands>;

export interface SharedProjectReply {
  sharedProject: PublicProject;
}

export interface ShownRun {
  sessionId: string;
  run: ApiRun;
  experimentName: string | null;
  experimentSlug: string;
  runNo: number;
  runCount: number;
  watch: ChatWatch | null;
}

export type ShownRunList =
  | ShownRunsWithFailures
  | ShownRun[];

export interface ShownRunsWithFailures {
  runs: ShownRun[];
  failedSessions: string[];
}

export interface SidebarBatch {
  cards: SidebarCard[];
  totals: SidebarChatTotals;
}

export interface SidebarCard {
  sessionId: string;
  session: SidebarChat | null;
  atWork: boolean;
}

export interface SidebarChat {
  id: string;
  projectId: string;
  pendingProject: PendingProject | null;
  harness: HarnessId;
  profile: string | null;
  harnessName: string | null;
  harnessOptions: HarnessOptions | null;
  nativeConfiguration: unknown;
  nativeModels: HarnessModel[] | null;
  title: string | null;
  titleSource: string | null;
  suggestedProjectName: string | null;
  model: string | null;
  serviceTier: string | null;
  permissionMode: string | null;
  planMode: boolean;
  reasoningLevel: string | null;
  archived: boolean;
  createdAt: number;
  updatedAt: number;
  busy: boolean;
  contextUsage: ContextUsage | null;
  activeLeafId: string | null;
  sideParentSessionId: string | null;
  delegate: Delegate | null;
  swarmId: string | null;
  goal: string | null;
  limitTimerStopped: boolean | null;
  background: Background | null;
  awaitingInput: boolean;
  lastTurn: LastTurn | null;
  lastRun?: ApiRun | null;
}

export interface SidebarChatTotals {
  active: number;
  archived: number;
}

export interface SidebarCursor {
  updatedAt: number;
  id: string;
}

export interface SidebarPage {
  sessions: SidebarChat[];
  next: SidebarCursor | null;
  total: number;
  totals: SidebarChatTotals;
}

export type SignalFormat = "duration" | "compact";

export type SignalPick = "latest" | "best";

export interface SignalSpec {
  label?: string;
  unit?: string;
  digits?: number;
  better?: Better;
  smooth?: number;
  as?: SignalFormat;
  scale?: number;
  sign?: boolean;
  pick?: SignalPick;
  labels?: Record<string, string>;
  vs?: VersusBy;
}

export type SignalValue =
  | number
  | string;

export interface SkillContent {
  name: string;
  content: string;
}

export interface SkillDiscovery {
  agent: string;
  origin: string;
  path: string;
  status: SkillRootStatus;
  accepted: number;
  skipped: SkippedSkill[];
}

export interface SkillList {
  skills: SkillListing[];
}

export interface SkillListing {
  name: string;
  description: string;
  source: SkillSource;
  plugin?: string | null;
  harness?: string | null;
}

export type SkillRootStatus = "scanned" | "missing" | "unreadable";

export type SkillSource = "builtin" | "user" | "project";

export interface SkippedSkill {
  path: string;
  reason: string;
}

export interface SlurmDefaults {
  account?: string | null;
  partition?: string | null;
  qos?: string | null;
}

export interface SlurmPreflight {
  reachable: boolean;
  slurmFound: boolean;
  toolsFound: boolean;
  partitions: string[];
  error: string | null;
}

export interface SlurmSettings {
  host: string | null;
  partition: string | null;
  account: string | null;
  qos: string | null;
  timeLimit: string | null;
  cpusPerTask: number | null;
  mem: string | null;
  remoteRoot: string | null;
  keepRemoteRuns: boolean;
  sbatchArgs: string[];
  requestOneTask: boolean;
  hosts: SshHost[];
}

export interface SshConfigFile {
  path: string;
  content: string;
}

export interface SshExecutionPreflight {
  reachable: boolean;
  toolsFound: boolean;
  missingTools: string[];
  error: string | null;
  testedAt: number;
  container: ContainerCheck | null;
}

export interface SshHost {
  host: string;
  hostname?: string;
  user?: string;
  port?: string;
  identityFile?: string;
  saved?: boolean;
  command?: string;
  container?: string | null;
  remoteRoot?: string | null;
  keepRemoteRuns?: boolean;
  masterRunning?: boolean;
  lastTest?: SshPreflight;
}

export type SshKeyStatus = "matched" | "no_local_match" | "none_registered" | "unknown";

export interface SshKeyToAdd {
  path: string;
  fingerprint: string | null;
}

export interface SshMasterStatus {
  running: boolean;
}

export interface SshPreflight {
  reachable: boolean;
  toolsFound: boolean;
  missingTools: string[];
  error: string | null;
  testedAt: number;
}

export interface SshSettings {
  hosts: SshHost[];
  defaultHost: string | null;
}

export interface StageOrder {
  index: number | null;
  count: number | null;
  first: number | null;
}

export interface Started {
  started: boolean;
}

export interface StarterPrompt {
  title: string;
  prompt: string;
}

export interface Steered {
  ok: boolean;
  steered: boolean;
}

export type StopBy = "user" | "agent" | "rule";

export interface StoredAgentSelection {
  profile: string | null;
  harness: HarnessId;
  model: string | null;
  serviceTier: string | null;
  permissionMode: string | null;
  reasoningLevel: string | null;
}

export interface StoredRun {
  id: string;
  experimentId: string;
  projectId: string;
  status: string;
  backendJson: string;
  command: string;
  createdAt: number;
  updatedAt: number;
  endedAt: number | null;
  exitCode: number | null;
  commitSha: string | null;
  resultMarkdown: string | null;
  cancelRequested: boolean;
  cancelReason: string | null;
  chatSessionId: string | null;
}

export interface StoredRunList {
  runs: StoredRun[];
}

export interface SubmissionState {
  accepted: boolean;
}

export interface SummaryAvailability {
  state: DegradedState;
  reason: string | null;
}

export interface SummaryStage {
  name: string;
  done: number | null;
  of: number | null;
  unit: string | null;
}

export interface Swarm {
  id: string;
  projectId: string;
  sessionId: string;
  title: string;
  goal: string;
  status: string;
  config: SwarmConfig;
  userLastReadPostId: number;
  startedAt: number;
  endsAt: number | null;
  endedAt: number | null;
  stopReason: string | null;
  createdAt: number;
  updatedAt: number;
  companionSessionId?: string;
  companionLastReadPostId: number;
  checkinIntervalMs?: number;
  checkinPaused: boolean;
  nextCheckinAt?: number;
  lastCheckinAt?: number;
  openOperatorQuestions: number;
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
  computeBackend?: string;
  maxConcurrentRuns?: number;
  spendLimitUsd?: number;
  computeSpendLimitUsd?: number;
  timeLimitMs?: number;
  autoPostRuns: boolean;
  assignReviewers: boolean;
  allowModelSwap: boolean;
  kickoffNotes?: string;
  checkinIntervalMs?: number;
}

export interface SwarmDetail {
  swarm: Swarm;
  members: SwarmMemberRow[];
  posts: SwarmPost[];
  questions: SwarmQuestion[];
  spentUsd: number | null;
  spend: SwarmSpend;
  shownRuns: SwarmShownRun[];
}

export interface SwarmList {
  swarms: Swarm[];
}

export interface SwarmMemberRow {
  id: string;
  swarmId: string;
  sessionId: string;
  name: string;
  shape: string;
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
  spentUsd: number;
  activeRuns: number;
  failing: MemberFailing | null;
  pendingAgent: StoredAgentSelection | null;
}

export interface SwarmPost {
  id: number;
  swarmId: string;
  authorKind: string;
  authorMemberId: string | null;
  replyToPostId: number | null;
  body: string;
  meta: SwarmPostMeta | null;
  mentions: string[];
  createdAt: number;
}

export interface SwarmPostMeta {
  kind: string;
  runId?: string;
  experimentId?: string;
  slug?: string;
  ownerMemberId?: string;
  ownerName?: string;
  reviewerMemberId?: string;
  reviewerName?: string;
  crossLab: boolean;
  summary?: string;
  frontier: boolean;
  signal?: string;
  status?: string;
  provider?: SwarmProvider;
  resetsAt?: number;
  questionId?: string;
}

export interface SwarmPostReply {
  post: SwarmPost;
}

export interface SwarmProposedAgent {
  harness: HarnessId;
  profileId?: string;
  model: string;
  reasoningLevel?: string;
  count: number;
  role?: string;
}

export interface SwarmProvider {
  harness: HarnessId;
  profile?: string;
}

export interface SwarmQuestion {
  id: string;
  swarmId: string;
  askerKind: string;
  askerMemberId?: string;
  audience: string;
  status: string;
  title: string;
  body: string;
  options?: SwarmQuestionOption[];
  multiSelect: boolean;
  fallbackAction?: string;
  directorNote?: string;
  boardPostId?: number;
  mergedIntoId?: string;
  subscriberMemberIds?: string[];
  answerOptions?: string[];
  answerText?: string;
  answeredBy?: string;
  answeredAt?: number;
  answerDeliveredAt?: number;
  createdAt: number;
  updatedAt: number;
}

export interface SwarmQuestionOption {
  label: string;
  description?: string;
}

export interface SwarmQuestionReply {
  question: SwarmQuestion;
}

export interface SwarmSetupProposal {
  title: string;
  goal: string;
  kickoffNotes?: string;
  agents?: SwarmProposedAgent[];
  computeBackend?: string;
  maxConcurrentRuns?: number;
  spendLimitUsd?: number;
  computeSpendLimitUsd?: number;
  timeLimitMs?: number;
  autoPostRuns: boolean;
  assignReviewers: boolean;
  revision: number;
}

export interface SwarmShownRun {
  sessionId: string;
  run: ApiRun;
  experimentName: string | null;
  experimentSlug: string;
  runNo: number;
  runCount: number;
}

export interface SwarmSpend {
  agentsUsd: number | null;
  computeUsd: number;
  agentsBilled: boolean;
  computeBilled: boolean;
}

export interface SystemMetrics {
  cpuPercent: number;
  cpuCores: number;
  cpuBrand?: string;
  perCoreCpu?: number[];
  loadAvg: number[] | null;
  memUsedBytes: number;
  memTotalBytes: number;
  memPercent: number;
  memCachedBytes?: number;
  memAvailableBytes?: number;
  swapUsedBytes?: number;
  swapTotalBytes?: number;
  diskUsedBytes?: number;
  diskTotalBytes?: number;
  diskReadBytesPerSec?: number;
  diskWriteBytesPerSec?: number;
  processes: ProcessSample[];
  sampledAt: number;
}

export interface TaskWorkspace {
  tabs: WorkspacePane[];
  active: WorkspacePane | null;
  previewKey: string | null;
  history: string[];
  expanded: Record<string, string[]>;
  scroll: Record<string, ScrollPosition>;
  sourceModes: Record<string, boolean>;
  filesView: WorkspaceFilesView;
  scope: WorkspaceScope;
  panelMax: boolean;
  treeViewport?: TreeViewport;
  terminalId?: string;
}

export interface TelemetrySettings {
  enabled: boolean;
  preferenceEnabled: boolean;
  locked: boolean;
  reason: string | null;
}

export interface TensorboardDir {
  host: string | null;
  dir: string;
}

export type TestStatus = "connected";

export interface TextAnnotation {
  text: string;
}

export type TinkerKeyStatus = "missing" | "valid" | "invalid" | "billingRequired";

export interface TinkerSettings {
  validationStatus: TinkerKeyStatus;
  processEnv: boolean;
  maskedKey: string | null;
}

export interface TooSoon {
  error: string;
  notBefore: number;
}

export type ToolInput = { command?: string; commandArgv?: string[]; filePath?: string; description?: string; retryOwner?: RetryOwner; attempt?: number; maximum?: number | null; nextRetryAt?: number | null; turnId?: string; errorKind?: string; cause?: FailureCause | null; harness?: HarnessId; profile?: string | null; recoveryAction?: RecoveryAction; [key: string]: unknown; };

export interface TrackioAnswer {
  runs: TrackioRunReport[];
}

export interface TrackioMetric {
  name: string;
  points: number;
  first: TrackioPoint;
  last: TrackioPoint;
  min: TrackioPoint;
  max: TrackioPoint;
  tailMean: number;
  series: TrackioPoint[];
}

export interface TrackioPoint {
  step: number;
  value: number;
}

export interface TrackioPreflight {
  reachable: boolean;
  version: string | null;
  writeAccess: boolean | null;
  error: string | null;
  spaceStage: string | null;
}

export interface TrackioRunMetrics {
  run: string;
  project: string;
  dashboardUrl: string | null;
  loggedSteps: number | null;
  lastStep: number | null;
  group: string | null;
  config: Record<string, unknown> | null;
  alerts: unknown[];
  metrics: TrackioMetric[];
  otherMetrics: string[];
  errors: string[];
}

export interface TrackioRunReport {
  report: TrackioRunMetrics;
  target: TrackioTarget;
}

export interface TrackioRuns {
  dashboardUrl: string | null;
  project: string;
  runs: string[];
  dashboardSign: string | null;
}

export type TrackioTarget =
  | "Local"
  | { Space: string; }
  | { Server: string; };

export interface TreeViewport {
  x: number;
  y: number;
  zoom: number;
}

export interface TurnReply {
  ok: boolean;
  turn: ChatTurnResult;
}

export type UiEvent =
  | { event: "chat.message"; data: MessageEvent; }
  | { event: "chat.session"; data: { session: ChatSession; }; }
  | { event: "chat.session.deleted"; data: { sessionId: string; }; }
  | { event: "chat.busy"; data: { sessionId: string; busy: boolean; }; }
  | { event: "chat.background"; data: { sessionId: string; }; }
  | { event: "chat.usage"; data: { sessionId: string; usage: ContextUsage | null; }; }
  | { event: "chat.branch"; data: { sessionId: string; activeLeafId: string | null; }; }
  | { event: "chat.queued"; data: QueuedList; }
  | { event: "chat.report"; data: { sessionId: string; report: ChatReport | null; }; }
  | { event: "chat.sidebar"; data: SidebarBatch; }
  | { event: "chat.runs"; data: Record<string, never>; }
  | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string; }; }
  | { event: "harness.auth"; data: { harness: HarnessId; authState: HarnessAuthState; }; }
  | { event: "harness.catalog"; data: Record<string, never>; }
  | { event: "usage.changed"; data: Record<string, never>; }
  | { event: "resync.required"; data: Record<string, never>; }
  | { event: "datadir.move.progress"; data: MoveProgress; }
  | { event: "datadir.move.done"; data: MoveOutcome; }
  | { event: "datadir.move.error"; data: { error: string; }; }
  | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId: string | null; paths: string[]; }; }
  | { event: "overleaf.live"; data: { key: string; status: OverleafLiveStatus; }; }
  | { event: "update.status"; data: UpdateStatus; }
  | { event: "project.updated"; data: { project: Project; }; }
  | { event: "files.updated"; data: { projectId: string; }; }
  | { event: "experiment.updated"; data: { experiment: LocalExperiment; }; }
  | { event: "run.updated"; data: { run: ApiRun; }; }
  | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string; }; }
  | { event: "run.monitor"; data: unknown; }
  | { event: "host.updated"; data: EngineHost; };

export interface UiState {
  onboardingCompleted: boolean;
  tourCompleted: boolean;
  preferredAgent: StoredAgentSelection | null;
  workspace: GlobalWorkspaceState | null;
  nestedDelegation: boolean;
  opencodeFreeModels: boolean;
  opencodeReviewModel: string | null;
  favoriteModels: string[];
  hiddenModels: string[];
  hiddenAgents: string[];
  modelSectionOrder: string[];
  collapsedModelSections: string[];
  modelSightings: unknown;
  runBanner: RunBannerLevel;
  runWatching: boolean;
  seenNudges: string[];
  createdAt: number | null;
  statusForNewChats: boolean;
  machineIcon: AgentIcon | null;
  machineNames: Record<string, string>;
}

export interface Unlisted {
  error: string;
  code: string;
}

export interface UpdateChanges {
  features: number;
  fixes: number;
  other: number;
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
  changes: UpdateChanges | null;
  installedVersion: string | null;
  installedTag: string | null;
  restartRequired: boolean;
  canRestart: boolean;
  instance: string;
  build: string;
}

export interface UpdatedExperiment {
  experiment: LocalExperiment;
  previousParentId: string | null;
}

export interface UpdatedHost {
  host: string;
  changed: boolean;
}

export interface UsageLimit {
  harness: HarnessId;
  profile: string | null;
  resetAt: number;
}

export interface UsageReport {
  plans: PlanUsage[] | null;
  days: string[];
  agents: AgentSpend[];
  compute: BackendSpend[];
  limits: UsageLimit[];
  chat?: ChatSpend;
}

export interface UsageReset {
  outcome: ResetOutcome;
}

export interface UserSkill {
  name: string;
  origin: string | null;
  bytes: number;
  updatedAt: number;
}

export interface UserSkillList {
  skills: UserSkill[];
  discovery: SkillDiscovery[];
}

export type VercelPlan = "hobby" | "pro" | "enterprise";

export interface VercelProject {
  id: string;
  name: string;
}

export interface VercelScopes {
  teams: VercelTeam[];
  teamId: string;
  projects: VercelProject[];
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

export interface VercelTeam {
  id: string;
  name: string;
  plan: VercelPlan | null;
}

export interface Versus {
  d: number;
  good: boolean;
  flat: boolean;
  mag: number;
  parent: number;
  step?: number;
}

export type VersusBy = "step" | "final";

export interface WatchSummary {
  template: string;
}

export interface WireMessage {
  id: string;
  role: string;
  parts: WirePart[];
  createdAt: number;
  completedAt: number | null;
  parentId: string | null;
}

export interface WirePart {
  id: string;
  type: string;
  text?: string;
  phase?: MessagePhase;
  tool?: string;
  state?: WireToolState;
  prompt?: WirePrompt;
  children?: WirePart[];
  orx?: OrxSource;
}

export interface WirePrompt {
  nativeChoices?: NativePermissionChoice[];
  kind: string;
  resolved: boolean;
  plan?: string;
  synthesized: boolean;
  tool?: string;
  toolInput?: Record<string, unknown>;
  question?: string;
  header?: string;
  options?: WireQuestionOption[];
  multiSelect: boolean;
  planExit: boolean;
  nativeId?: string;
  answers?: string[];
  approved?: boolean;
  note?: string;
  annotations?: TextAnnotation[];
  answeredBy?: string;
  variables?: EnvRequestVar[];
  instructions?: string;
  instructionsVersion?: string;
  diff?: string;
  swarmSetup?: SwarmSetupProposal;
}

export interface WireQuestionOption {
  label: string;
  description?: string;
}

export interface WireToolState {
  status: string;
  input?: ToolInput;
  output?: string;
  error?: string;
  title?: string;
}

export interface WorkingTreeDiff {
  branch: string | null;
  experimentId: string | null;
  diff: string;
  truncated: boolean;
}

export type WorkspaceExperimentView = "overview" | "terminal" | "trackio";

export type WorkspaceExperimentsView = "tree" | "table";

export type WorkspaceFileSource = "repo" | "artifacts" | "abs";

export type WorkspaceFilesView = "files" | "changes";

export type WorkspaceHomeView = "experiments" | "files" | "artifacts" | "terminal";

export type WorkspacePane =
  | { view: WorkspaceHomeView; kind: "home"; }
  | { experimentId: string; view: WorkspaceExperimentView; runId?: string; kind: "experiment"; }
  | { path: string; source?: WorkspaceFileSource; sessionId?: string; ref?: string; line?: number; branchLabel?: string; kind: "file"; }
  | { experimentId: string; branch: string; view: WorkspaceFilesView; kind: "code"; }
  | { sessionId: string; promptId: string; kind: "plan"; }
  | { sessionId: string; spawnPartId: string; kind: "subagent"; }
  | { sessionId: string | null; kind: "side"; };

export type WorkspaceScope = "agent" | "project";

export interface WorkspaceState {
  version: 1;
  lastTaskId: string | null;
  lastLocation: string | null;
  tasks: Record<string, TaskWorkspace>;
}

export interface AbsoluteFileQuery {
  path: string;
}

export interface AcpHarnessInput {
  name: string;
  executable: string;
  arguments?: string[];
}

export interface AddRemoteHostReq {
  command: string;
  keepMatched: boolean;
}

export interface AddSshHostReq {
  command: string;
}

export interface AgentEdit {
  name?: string | null;
  icon?: AgentIcon | null;
  logo?: string | null;
}

export interface AlphaXivPapersQuery {
  folder?: string | null;
  cursor?: string | null;
  search?: string | null;
}

export interface AnswerQuestionBody {
  answers?: string[];
  note?: string | null;
}

export interface AntigravityInvocation {
  payload: unknown;
  executionId?: string | null;
}

export interface ArchiveRequest {
  direction: string;
  archived: boolean;
}

export interface ArtifactPathQuery {
  path: string;
}

export interface ArtifactRevealRequest {
  path: string;
}

export interface BranchPick {
  leafId: string;
}

export interface ByName {
  name: string;
}

export interface CancelMoveQuery {
  requestedAt?: number | null;
}

export interface ChatEdit {
  agent?: StoredAgentSelectionInput | null;
  harness?: string | null;
  profile?: string | null;
  model?: string | null;
  serviceTier?: string | null;
  reasoningLevel?: string | null;
  archived?: boolean | null;
  title?: string | null;
  planMode?: boolean | null;
  permissionMode?: string | null;
  goal?: string | null;
  autonomy?: unknown;
  notifyParent?: boolean | null;
}

export interface ChatImageAttachment {
  mediaType: string;
  dataBase64: string;
  name?: string | null;
}

export interface ChatLitSourceSettingsInput {
  disabledLitSources?: LitSource[] | null;
}

export interface ChatProjectMove {
  name: string;
  path: string;
  project?: string | null;
  scratch?: boolean | null;
  proposal?: string | null;
}

export interface ChatSearchQuery {
  q: string;
  scope: SearchScope;
  sessionId?: string | null;
  projectId?: string | null;
  limit?: number | null;
  cursor?: string | null;
}

export interface ChatSend {
  text: string;
  clientTurnId?: string | null;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean | null;
  reasoningLevel?: string | null;
  images?: ChatImageAttachment[];
  annotations?: TextAnnotation[];
  mode?: SendMode | null;
}

export interface ChatTakeOver {
  agent: StoredAgentSelectionInput;
  text: string;
  clientTurnId?: string | null;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean | null;
  reasoningLevel?: string | null;
  images?: ChatImageAttachment[];
  annotations?: TextAnnotation[];
  mode?: SendMode | null;
}

export interface CheckinControlBody {
  action: string;
  intervalMs?: number | null;
}

export interface CheckoutFile {
  path: string;
  sessionId?: string | null;
}

export interface ClearLimitRequest {
  harness: string;
  profile?: string | null;
}

export interface CodeTreeQuery {
  ref?: string | null;
  sessionId?: string | null;
}

export interface CompileLatexRequest {
  path: string;
  sessionId?: string | null;
}

export interface CompleteOnboardingReq {
  profile?: string | null;
  harness: HarnessId;
  model?: string | null;
  permissionMode?: string | null;
  reasoningLevel?: string | null;
  researchAreas?: string[];
  otherArea?: string | null;
  background?: string | null;
  papers?: ProfilePaperInput[];
}

export interface ControlSwarmBody {
  action: string;
  reason?: string | null;
  extendMs?: number | null;
  clearTimeLimit?: boolean;
  spendLimitUsd?: number | null;
  clearSpendLimit?: boolean;
  computeSpendLimitUsd?: number | null;
  clearComputeSpendLimit?: boolean;
}

export interface CreatePostBody {
  body: string;
  replyTo?: number | null;
}

export interface CreateSwarmBody {
  sessionId?: string | null;
  sourceSessionId?: string | null;
  title?: string | null;
  goal: string;
  config?: SwarmConfigInput;
  launchTurns?: boolean;
}

export interface DataDirReq {
  path: string;
}

export interface DeleteProjectQuery {
  deleteArtifacts?: boolean;
}

export interface DismissReq {
  id: string;
}

export interface EnableGithubRequest {
  organization?: string | null;
}

export interface EnvAnswer {
  name: string;
  value: string;
  scope: EnvScope;
  mismatched?: boolean;
}

export interface EnvQuery {
  projectId?: string | null;
}

export interface ExpRunArgs {
  experimentId: string;
  disk?: number | null;
  provider?: string | null;
  backend?: string | null;
  flavor?: string | null;
  org?: string | null;
  host?: string | null;
  container?: string | null;
  noContainer?: boolean;
  manifest?: string | null;
  image?: string | null;
  timeout?: string | null;
  cpus?: number | null;
  mem?: string | null;
  partition?: string | null;
  qos?: string | null;
  nodelist?: string | null;
  constraint?: string | null;
  exclude?: string | null;
  sbatchArgs?: string[];
  force?: boolean;
  invocationContext?: string | null;
  agentOrigin?: string | null;
  codexThreadId?: string | null;
  callerConfigDir?: string | null;
  callerPythonOverrides?: Record<string, string>;
  callerComputeSettings?: Record<string, string | null> | null;
}

export interface ExperimentEdit {
  description?: string | null;
  parent?: string | null;
}

export interface ExperimentStatusQuery {
  scheduler?: boolean;
  run?: string | null;
}

export type FileActionKind = "rename" | "duplicate" | "delete";

export interface FileActionRequest {
  path: string;
  action: FileActionKind;
  newName?: string | null;
  sessionId?: string | null;
}

export interface FileUpload {
  filename: string;
  contentBase64: string;
}

export interface ForkRequest {
  messageId: string;
  text?: string | null;
}

export interface GlobalWorkspaceStateInput {
  lastLocation?: string | null;
  railOpen: boolean;
  panelWidth: number;
  railWidth?: number | null;
  experimentsView: WorkspaceExperimentsView;
}

export interface GpusQuery {
  backend: string;
}

export interface HarnessQuery {
  refresh?: number | null;
  retry?: number | null;
  harness?: string | null;
}

export interface ImportOverleafSessionRequest {
  host?: string | null;
}

export interface InstallCliReq {
  force?: boolean;
}

export interface InstructionsEdit {
  content: string;
  baseVersion: string;
}

export interface LimitTimerState {
  stopped: boolean;
}

export interface LocalModelConnect {
  name: string;
  icon?: AgentIcon | null;
  baseUrl: string;
  apiKey?: string;
  model: string;
  contextWindow: number;
}

export interface LocalModelProbe {
  baseUrl: string;
  apiKey?: string;
}

export interface MarkReadBody {
  postId: number;
}

export interface MilestoneNote {
  note: string;
}

export interface NativeConfiguration {
  optionId: string;
  value: string;
}

export interface NativeImportRequest {
  projectId: string;
  harness: string;
  nativeId: string;
  title?: string | null;
}

export interface NewAgentProfile {
  harness: string;
  name: string;
  icon?: AgentIcon | null;
}

export interface NewChat {
  profile?: string | null;
  projectId: string;
  harness?: string | null;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean;
  reasoningLevel?: string | null;
  disabledLitSources?: LitSource[] | null;
}

export interface NewProject {
  creationMode?: ProjectCreationMode | null;
  name: string;
  path: string;
  runCommand?: string | null;
  paperId?: string | null;
  cloneUrl?: string | null;
  createFolder?: boolean;
  requireNewFolder?: boolean;
  initializeGit?: boolean;
  githubSyncEnabled?: boolean | null;
  locale?: string | null;
  starterAgent?: StarterAgent | null;
}

export interface OpenCodeKey {
  apiKey: string;
}

export interface OpenCodeProviderAdd {
  provider: string;
  apiKey: string;
  name: string;
  icon?: AgentIcon | null;
}

export interface OpenCodeSignInRequest {
  integration: string;
  method: string;
  name: string;
  icon?: AgentIcon | null;
  answer?: Record<string, unknown> | null;
}

export interface OverleafFileQuery {
  path: string;
  sessionId?: string | null;
}

export interface OverleafFileRequest {
  path: string;
  sessionId?: string | null;
  project?: string | null;
  resolve?: Record<string, string>;
  retry?: boolean;
}

export interface OverleafSessionRequest {
  session: string;
  host?: string | null;
}

export interface OverleafTokenRequest {
  token: string;
}

export interface PaperResolveQuery {
  id: string;
}

export interface PaperSearchQuery {
  q: string;
}

export interface PathStatusQuery {
  path?: string | null;
}

export interface PrewarmRequest {
  name: string;
  paperId?: string | null;
  path?: string | null;
  locale?: string | null;
  starterAgent?: StarterAgent | null;
}

export type ProfilePaperInput = { paperId: string; title?: string | null; };

export type ProjectCreationMode = "blank" | "folder" | "paper";

export interface ProjectEdit {
  name?: string | null;
  runCommand?: string | null;
  icon?: ProjectIcon | null;
}

export interface ProjectFileQuery {
  path: string;
  sessionId?: string | null;
  ref?: string | null;
}

export interface ProjectRunsQuery {
  experiment?: string | null;
  stages?: boolean;
}

export interface ProjectSettingsEdit {
  compute?: ComputeDefault | null;
  agent?: StoredAgentSelectionReq | null;
  disabledLitSources?: LitSource[] | null;
  slurm?: SlurmDefaults | null;
  k8sNamespace?: string | null;
}

export interface PromptResponse {
  promptId: string;
  approve?: boolean;
  resumeMode?: string | null;
  answers?: string[];
  note?: string | null;
  annotations?: TextAnnotation[];
  env?: EnvAnswer[];
}

export interface RayPreflightReq {
  address?: string | null;
}

export interface RecoverRequest {
  action: string;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean | null;
  reasoningLevel?: string | null;
}

export interface RemoveLocalModelQuery {
  model?: string | null;
}

export interface RepoAccessQuery {
  owner: string;
  repo: string;
}

export interface RepoPreviewQuery {
  name: string;
}

export interface ReportEnabled {
  enabled: boolean;
}

export interface ReportModelPick {
  same?: boolean;
  harness?: string | null;
  profile?: string | null;
  model?: string | null;
}

export interface ReportRead {
  version: number;
}

export interface ResetRequest {
  profile?: string | null;
  creditId?: string | null;
  attempt: string;
}

export interface RunFilter {
  project?: string | null;
  experiment?: string | null;
  run?: string | null;
  wait?: boolean;
  follow?: boolean;
}

export interface RunLogQuery {
  start: number;
  end: number;
  ident?: string | null;
}

export interface RunLogsQuery {
  cursor?: number | null;
  generation?: string | null;
}

export interface SaveSshConfigReq {
  content: string;
  previousContent: string;
}

export interface SaveSshDefaultReq {
  host?: string | null;
}

export interface SaveSshSettingsReq {
  host: string;
  container?: string | null;
  remoteRoot?: string | null;
  keepRemoteRuns?: boolean | null;
}

export type SearchScope = "chat" | "project" | "all";

export type SendMode = "steer";

export interface SessionsQuery {
  projectId?: string | null;
  scope?: string | null;
  archived?: boolean | null;
  beforeUpdatedAt?: number | null;
  beforeId?: string | null;
}

export interface SetAutoUpdateReq {
  enabled: boolean;
}

export interface SetEnvVarReq {
  key: string;
  value?: string | null;
  description?: string | null;
  projectId?: string | null;
}

export interface SetGitSettingsReq {
  userName?: string | null;
  userEmail?: string | null;
}

export interface SetHfNamespaceReq {
  namespace?: string | null;
}

export interface SetHfTokenReq {
  token: string;
}

export interface SetK8sSettingsReq {
  context?: string | null;
  namespace?: string | null;
}

export interface SetLocaleReq {
  locale: string;
}

export interface SetModalTokenReq {
  tokenId: string;
  tokenSecret: string;
}

export interface SetProfileReq {
  researchAreas?: string[];
  otherArea?: string | null;
  background?: string | null;
  papers?: ProfilePaperInput[];
}

export interface SetProjectDefaultsReq {
  githubForNewProjects: boolean;
  githubDefaultPromptSeen?: boolean | null;
}

export interface SetRaySettingsReq {
  address?: string | null;
}

export interface SetSlurmSettingsReq {
  host?: string | null;
  partition?: string | null;
  account?: string | null;
  qos?: string | null;
  timeLimit?: string | null;
  cpusPerTask?: number | null;
  mem?: string | null;
  remoteRoot?: string | null;
  keepRemoteRuns?: boolean | null;
  sbatchArgs?: string[] | null;
  requestOneTask?: boolean | null;
}

export interface SetTelemetryReq {
  enabled: boolean;
}

export interface SetTinkerKeyReq {
  key: string;
}

export interface SetUiStateReq {
  tourCompleted?: boolean | null;
  preferredAgent?: StoredAgentSelectionReq | null;
  workspace?: GlobalWorkspaceStateInput | null;
  nestedDelegation?: boolean | null;
  opencodeFreeModels?: boolean | null;
  opencodeReviewModel?: string | null;
  favoriteModels?: string[] | null;
  hiddenModels?: string[] | null;
  hiddenAgents?: string[] | null;
  modelSectionOrder?: string[] | null;
  collapsedModelSections?: string[] | null;
  modelSightings?: unknown;
  runBanner?: RunBannerLevel | null;
  runWatching?: boolean | null;
  statusForNewChats?: boolean | null;
  seenNudges?: string[] | null;
  machineIcon?: AgentIcon | null;
  machineNames?: Record<string, string> | null;
}

export interface SetUpdateChannelReq {
  channel: ReleaseChannel;
}

export interface SetVercelReq {
  token?: string | null;
  teamId: string;
  projectId?: string | null;
  newProject?: string | null;
}

export interface ShellCommand {
  command: string;
}

export interface ShownRunsQuery {
  includeFailures?: boolean;
}

export interface SideChat {
  agent?: StoredAgentSelectionInput | null;
}

export interface SignInCode {
  code: string;
}

export interface SkillMarkdown {
  content: string;
}

export interface SkillsQuery {
  harness?: string | null;
  project?: string | null;
}

export interface SlurmPreflightReq {
  host: string;
}

export interface SshPreflightReq {
  host: string;
  container?: string | null;
}

export interface StarterAgent {
  profile?: string | null;
  harness: string;
  model?: string | null;
}

export interface StarterPromptsQuery {
  profile?: string | null;
  harness?: string | null;
  model?: string | null;
  locale?: string | null;
}

export interface StoredAgentSelectionInput {
  profile?: string | null;
  harness: HarnessId;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  reasoningLevel?: string | null;
}

export interface StoredAgentSelectionReq {
  profile?: string | null;
  harness: HarnessId;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  reasoningLevel?: string | null;
}

export interface SubagentQuery {
  partId: string;
}

export interface SwarmConfigInput {
  agents?: SwarmAgentConfig[];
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

export interface SwitchMemberAgentBody {
  agent: StoredAgentSelectionInput;
}

export interface TaskWorkspaceInput {
  tabs: WorkspacePaneInput[];
  active?: WorkspacePaneInput | null;
  previewKey?: string | null;
  history: string[];
  expanded: Record<string, string[]>;
  scroll: Record<string, ScrollPosition>;
  sourceModes: Record<string, boolean>;
  filesView: WorkspaceFilesView;
  scope: WorkspaceScope;
  panelMax: boolean;
  treeViewport?: TreeViewport | null;
  terminalId?: string | null;
}

export interface TrackioMetricsRequest {
  runs: string[];
  metrics: string[];
  points: number;
}

export interface UiEventReq {
  name: string;
  choice?: string | null;
  step?: string | null;
  kind?: string | null;
  experiment?: string | null;
  slot?: number | null;
  surface?: string | null;
  action?: string | null;
  model?: string | null;
  harness?: string | null;
  section?: string | null;
  new?: boolean | null;
  free?: boolean | null;
  pane?: string | null;
  announcement?: string | null;
}

export interface UsageQuery {
  chat?: string | null;
}

export interface VercelScopesReq {
  token?: string | null;
  teamId?: string | null;
}

export type WorkspacePaneInput =
  | { view: WorkspaceHomeView; kind: "home"; }
  | { experimentId: string; view: WorkspaceExperimentView; runId?: string | null; kind: "experiment"; }
  | { path: string; source?: WorkspaceFileSource | null; sessionId?: string | null; ref?: string | null; line?: number | null; branchLabel?: string | null; kind: "file"; }
  | { experimentId: string; branch: string; view: WorkspaceFilesView; kind: "code"; }
  | { sessionId: string; promptId: string; kind: "plan"; }
  | { sessionId: string; spawnPartId: string; kind: "subagent"; }
  | { sessionId?: string | null; kind: "side"; };

export interface WorkspaceStateInput {
  version: 1;
  lastTaskId?: string | null;
  lastLocation?: string | null;
  tasks: Record<string, TaskWorkspaceInput>;
}

export interface WriteFileRequest {
  path: string;
  content: string;
  sessionId?: string | null;
  expectedVersion?: string | null;
}

export type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export type Init = AbortSignal | { signal?: AbortSignal; keepalive?: boolean };

export type Send = <T>(method: Method, path: string, body: unknown, init?: Init) => Promise<T>;

function query(input: object) {
  const params = new URLSearchParams();
  for (const [name, value] of Object.entries(input))
    if (value !== undefined && value !== null) params.set(name, String(value));
  const text = params.toString();
  return text ? `?${text}` : "";
}

export function commands(send: Send) {
  return {
    account: {
      addSshKey: (init?: Init) => send<OkReply>("POST", `/api/settings/openresearch/ssh-key`, undefined, init),
      logout: (init?: Init) => send<OkReply>("POST", `/api/settings/openresearch/logout`, undefined, init),
      openresearch: (init?: Init) => send<OpenResearchAccount>("GET", `/api/account/openresearch`, undefined, init),
      settings: (init?: Init) => send<OpenResearchSettings>("GET", `/api/settings/openresearch`, undefined, init),
    },
    agents: {
      createProfile: (input: NewAgentProfile, init?: Init) => send<CreatedId>("POST", `/api/agent-profiles`, input, init),
      deleteProfile: (id: string, init?: Init) => send<Acknowledged>("DELETE", `/api/agent-profiles/${encodeURIComponent(id)}`, undefined, init),
      edit: (key: string, input: AgentEdit, init?: Init) => send<Done2>("PATCH", `/api/agents/${encodeURIComponent(key)}`, input, init),
      status: (init?: Init) => send<RunningAgents>("GET", `/api/agent/status`, undefined, init),
    },
    alphaxiv: {
      folders: (init?: Init) => send<unknown>("GET", `/api/alphaxiv/folders`, undefined, init),
      me: (init?: Init) => send<unknown>("GET", `/api/alphaxiv/me`, undefined, init),
      papers: (input: AlphaXivPapersQuery = {}, init?: Init) => send<unknown>("GET", `/api/alphaxiv/papers${query(input)}`, undefined, init),
    },
    app: {
      announcement: (init?: Init) => send<AnnouncementReply>("GET", `/api/announcement`, undefined, init),
      applyUpdate: (init?: Init) => send<UpdateStatus>("POST", `/api/update/apply`, undefined, init),
      autoUpdate: (input: SetAutoUpdateReq, init?: Init) => send<UpdateStatus>("POST", `/api/update/auto`, input, init),
      completeOnboarding: (input: CompleteOnboardingReq, init?: Init) => send<OnboardingCompleted>("POST", `/api/onboarding/complete`, input, init),
      dismissAnnouncement: (input: DismissReq, init?: Init) => send<OkReply>("POST", `/api/announcement/dismiss`, input, init),
      fileManager: (input: Record<string, string> = {}, init?: Init) => send<FileManagerInfo>("GET", `/api/file-manager${query(input)}`, undefined, init),
      installCli: (input: InstallCliReq, init?: Init) => send<InstalledCli>("POST", `/api/update/install-cli`, input, init),
      modelFeed: (init?: Init) => send<ModelFeed>("GET", `/api/model-feed`, undefined, init),
      search: (input: ChatSearchQuery, init?: Init) => send<ChatSearchPage>("GET", `/api/search${query(input)}`, undefined, init),
      telemetryEvent: (input: UiEventReq, init?: Init) => send<OkReply>("POST", `/api/telemetry/event`, input, init),
      telemetryLocale: (input: SetLocaleReq, init?: Init) => send<LocaleReply>("POST", `/api/telemetry/locale`, input, init),
      update: (init?: Init) => send<UpdateStatus>("GET", `/api/update`, undefined, init),
      updateChannel: (input: SetUpdateChannelReq, init?: Init) => send<UpdateStatus>("POST", `/api/update/channel`, input, init),
      updateNotes: (init?: Init) => send<BuildNotes | null>("GET", `/api/update/notes`, undefined, init),
    },
    artifacts: {
      delete: (id: string, input: ArtifactPathQuery, init?: Init) => send<Done>("DELETE", `/api/projects/${encodeURIComponent(id)}/files${query(input)}`, undefined, init),
      list: (id: string, init?: Init) => send<ProjectArtifacts>("GET", `/api/projects/${encodeURIComponent(id)}/files`, undefined, init),
      manage: (id: string, input: FileActionRequest, init?: Init) => send<FileActionResult>("PATCH", `/api/projects/${encodeURIComponent(id)}/files`, input, init),
      reveal: (id: string, input: ArtifactRevealRequest, init?: Init) => send<Done>("POST", `/api/projects/${encodeURIComponent(id)}/files/reveal`, input, init),
    },
    chats: {
      activeRuns: (init?: Init) => send<ActiveRun[]>("GET", `/api/chat/active-runs`, undefined, init),
      branch: (id: string, input: BranchPick, init?: Init) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/branch`, input, init),
      cancelMove: (id: string, input: CancelMoveQuery = {}, init?: Init) => send<Acknowledged>("DELETE", `/api/chat/sessions/${encodeURIComponent(id)}/project${query(input)}`, undefined, init),
      cancelQueued: (id: string, itemId: string, init?: Init) => send<QueueRemoved>("DELETE", `/api/chat/sessions/${encodeURIComponent(id)}/queue/${encodeURIComponent(itemId)}`, undefined, init),
      cited: (cited: string, init?: Init) => send<CitedMessage>("GET", `/api/chat/messages/${encodeURIComponent(cited)}`, undefined, init),
      compact: (id: string, init?: Init) => send<MessageReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/compact`, undefined, init),
      configure: (id: string, input: NativeConfiguration, init?: Init) => send<ChatSession>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/configuration`, input, init),
      create: (input: NewChat, init?: Init) => send<SessionReply>("POST", `/api/chat/sessions`, input, init),
      delete: (id: string, init?: Init) => send<Acknowledged>("DELETE", `/api/chat/sessions/${encodeURIComponent(id)}`, undefined, init),
      dismissShownRun: (id: string, runId: string, init?: Init) => send<Dismissed>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/shown-runs/${encodeURIComponent(runId)}/dismiss`, undefined, init),
      experiments: (id: string, init?: Init) => send<ChatExperiments>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/experiments`, undefined, init),
      fork: (id: string, input: ForkRequest, init?: Init) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/fork`, input, init),
      get: (id: string, init?: Init) => send<ChatReply>("GET", `/api/chat/sessions/${encodeURIComponent(id)}`, undefined, init),
      interrupt: (id: string, init?: Init) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/interrupt`, undefined, init),
      limitTimer: (id: string, input: LimitTimerState, init?: Init) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/limit-timer`, input, init),
      list: (input: SessionsQuery = {}, init?: Init) => send<ChatList>("GET", `/api/chat/sessions${query(input)}`, undefined, init),
      litSources: (id: string, init?: Init) => send<ChatLitSourceSettings>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/lit-sources`, undefined, init),
      markReportRead: (id: string, input: ReportRead, init?: Init) => send<ChatReport | null>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/read`, input, init),
      messages: (id: string, init?: Init) => send<ChatMessages>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/messages`, undefined, init),
      milestone: (id: string, input: MilestoneNote, init?: Init) => send<MilestoneAnswer>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/milestone`, input, init),
      move: (id: string, input: ChatProjectMove, init?: Init) => send<ChatMoved>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/project`, input, init),
      nativeImport: (input: NativeImportRequest, init?: Init) => send<SessionReply>("POST", `/api/chat/native-sessions/import`, input, init),
      nativeList: (init?: Init) => send<NativeChats>("GET", `/api/chat/native-sessions`, undefined, init),
      recoverTurn: (id: string, turnId: string, input: RecoverRequest, init?: Init) => send<TurnReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/turns/${encodeURIComponent(turnId)}/recover`, input, init),
      refreshReport: (id: string, init?: Init) => send<ChatReport | null>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/refresh`, undefined, init),
      report: (id: string, init?: Init) => send<ChatReport | null>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/report`, undefined, init),
      reportModels: (id: string, init?: Init) => send<ReportModelList>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/report/models`, undefined, init),
      respond: (id: string, input: PromptResponse, init?: Init) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/respond`, input, init),
      retryQueued: (id: string, itemId: string, init?: Init) => send<QueueRetried>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/queue/${encodeURIComponent(itemId)}`, undefined, init),
      send: (id: string, input: ChatSend, init?: Init) => send<Sent>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/message`, input, init),
      setLitSources: (id: string, input: ChatLitSourceSettingsInput, init?: Init) => send<ChatLitSourceSettings>("PUT", `/api/chat/sessions/${encodeURIComponent(id)}/lit-sources`, input, init),
      setReportEnabled: (id: string, input: ReportEnabled, init?: Init) => send<ChatReport | null>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/enabled`, input, init),
      setReportModel: (id: string, input: ReportModelPick, init?: Init) => send<ChatReport | null>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/model`, input, init),
      shell: (id: string, input: ShellCommand, init?: Init) => send<MessageReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/shell`, input, init),
      shownRuns: (input: ShownRunsQuery = {}, init?: Init) => send<ShownRunList>("GET", `/api/chat/shown-runs${query(input)}`, undefined, init),
      side: (id: string, input: SideChat, init?: Init) => send<SessionReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/side`, input, init),
      steerQueued: (id: string, itemId: string, init?: Init) => send<Steered>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/queue/${encodeURIComponent(itemId)}/steer`, undefined, init),
      stopAndArchive: (id: string, init?: Init) => send<ChatSession>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/stop-and-archive`, undefined, init),
      stopBackground: (id: string, task: string, init?: Init) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/background/${encodeURIComponent(task)}/stop`, undefined, init),
      subagent: (id: string, input: SubagentQuery, init?: Init) => send<WirePart | null>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/subagent${query(input)}`, undefined, init),
      submission: (id: string, clientId: string, init?: Init) => send<SubmissionState>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/submissions/${encodeURIComponent(clientId)}`, undefined, init),
      swarm: (id: string, init?: Init) => send<MaybeSwarm>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/swarm`, undefined, init),
      takeOver: (id: string, input: ChatTakeOver, init?: Init) => send<Sent>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/takeover`, input, init),
      update: (id: string, input: ChatEdit, init?: Init) => send<SessionReply>("PATCH", `/api/chat/sessions/${encodeURIComponent(id)}`, input, init),
      worktree: (id: string, init?: Init) => send<ChatWorktree>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/worktree`, undefined, init),
    },
    compute: {
      action: (action: string, input: unknown, init?: Init) => send<unknown>("POST", `/api/compute/${encodeURIComponent(action)}`, input, init),
      addSshHost: (input: AddSshHostReq, init?: Init) => send<AddedHost>("POST", `/api/settings/ssh/hosts`, input, init),
      backends: (init?: Init) => send<BackendList>("GET", `/api/compute/backends`, undefined, init),
      configure: (backend: string, input: unknown, init?: Init) => send<unknown>("POST", `/api/compute/configure/${encodeURIComponent(backend)}`, input, init),
      gpus: (input: GpusQuery, init?: Init) => send<ComputeGpus>("GET", `/api/compute/gpus${query(input)}`, undefined, init),
      hf: (init?: Init) => send<HfSettings>("GET", `/api/settings/hf`, undefined, init),
      hosts: (init?: Init) => send<EngineHost[]>("GET", `/api/compute/hosts`, undefined, init),
      k8s: (init?: Init) => send<K8sSettings>("GET", `/api/settings/k8s`, undefined, init),
      local: (init?: Init) => send<LocalHardware>("GET", `/api/settings/local`, undefined, init),
      modal: (init?: Init) => send<ModalSettings>("GET", `/api/settings/modal`, undefined, init),
      ray: (init?: Init) => send<RaySettings>("GET", `/api/settings/ray`, undefined, init),
      rayPreflight: (input: RayPreflightReq, init?: Init) => send<RayPreflight>("POST", `/api/settings/ray/preflight`, input, init),
      removeSshHost: (host: string, init?: Init) => send<OkReply>("DELETE", `/api/settings/ssh/hosts/${encodeURIComponent(host)}`, undefined, init),
      retryHost: (alias: string, init?: Init) => send<EngineHost>("POST", `/api/compute/hosts/${encodeURIComponent(alias)}/retry`, undefined, init),
      saveHf: (input: SetHfTokenReq, init?: Init) => send<HfSettings>("POST", `/api/settings/hf`, input, init),
      saveHfNamespace: (input: SetHfNamespaceReq, init?: Init) => send<HfSettings>("POST", `/api/settings/hf/namespace`, input, init),
      saveK8s: (input: SetK8sSettingsReq, init?: Init) => send<K8sSettings>("POST", `/api/settings/k8s`, input, init),
      saveModal: (input: SetModalTokenReq, init?: Init) => send<SavedModalToken>("POST", `/api/settings/modal`, input, init),
      saveRay: (input: SetRaySettingsReq, init?: Init) => send<RaySettings>("POST", `/api/settings/ray`, input, init),
      saveSlurm: (input: SetSlurmSettingsReq, init?: Init) => send<SlurmSettings>("POST", `/api/settings/slurm`, input, init),
      saveSsh: (input: SaveSshSettingsReq, init?: Init) => send<OkReply>("POST", `/api/settings/ssh`, input, init),
      saveSshConfig: (input: SaveSshConfigReq, init?: Init) => send<OkReply>("PUT", `/api/settings/ssh/config`, input, init),
      saveTinker: (input: SetTinkerKeyReq, init?: Init) => send<TinkerSettings>("POST", `/api/settings/tinker`, input, init),
      saveVercel: (input: SetVercelReq, init?: Init) => send<VercelSettings>("POST", `/api/settings/vercel`, input, init),
      slurm: (init?: Init) => send<SlurmSettings>("GET", `/api/settings/slurm`, undefined, init),
      slurmPreflight: (input: SlurmPreflightReq, init?: Init) => send<SlurmPreflight>("POST", `/api/settings/slurm/preflight`, input, init),
      ssh: (init?: Init) => send<SshSettings>("GET", `/api/settings/ssh`, undefined, init),
      sshConfig: (init?: Init) => send<SshConfigFile>("GET", `/api/settings/ssh/config`, undefined, init),
      sshDefault: (input: SaveSshDefaultReq, init?: Init) => send<OkReply>("POST", `/api/settings/ssh/default`, input, init),
      sshMaster: (input: SshPreflightReq, init?: Init) => send<SshMasterStatus>("GET", `/api/settings/ssh/master${query(input)}`, undefined, init),
      sshPreflight: (input: SshPreflightReq, init?: Init) => send<SshExecutionPreflight>("POST", `/api/settings/ssh/preflight`, input, init),
      sshServiceActiveRuns: (init?: Init) => send<ActiveRuns>("GET", `/api/ssh-service/active-runs`, undefined, init),
      systemMetrics: (init?: Init) => send<SystemMetrics>("GET", `/api/system/metrics`, undefined, init),
      tinker: (init?: Init) => send<TinkerSettings>("GET", `/api/settings/tinker`, undefined, init),
      vercel: (init?: Init) => send<VercelSettings>("GET", `/api/settings/vercel`, undefined, init),
      vercelScopes: (input: VercelScopesReq, init?: Init) => send<VercelScopes>("POST", `/api/settings/vercel/scopes`, input, init),
    },
    experiments: {
      archive: (id: string, input: ArchiveRequest, init?: Init) => send<ArchivedExperiments>("PATCH", `/api/experiments/${encodeURIComponent(id)}/archive`, input, init),
      commitDiff: (id: string, sha: string, init?: Init) => send<DiffPayload>("GET", `/api/experiments/${encodeURIComponent(id)}/commits/${encodeURIComponent(sha)}/diff`, undefined, init),
      commits: (id: string, init?: Init) => send<ExperimentCommits>("GET", `/api/experiments/${encodeURIComponent(id)}/commits`, undefined, init),
      delete: (id: string, init?: Init) => send<DeletedExperiment>("DELETE", `/api/experiments/${encodeURIComponent(id)}`, undefined, init),
      diff: (id: string, init?: Init) => send<DiffPayload>("GET", `/api/experiments/${encodeURIComponent(id)}/diff`, undefined, init),
      estimate: (id: string, input: ExpRunArgs, init?: Init) => send<EstimateReply>("POST", `/api/experiments/${encodeURIComponent(id)}/estimate`, input, init),
      get: (id: string, init?: Init) => send<ExperimentReply>("GET", `/api/experiments/${encodeURIComponent(id)}`, undefined, init),
      list: (id: string, init?: Init) => send<ExperimentList>("GET", `/api/projects/${encodeURIComponent(id)}/experiments`, undefined, init),
      status: (id: string, input: ExperimentStatusQuery = {}, init?: Init) => send<ExperimentStatus>("GET", `/api/experiments/${encodeURIComponent(id)}/status${query(input)}`, undefined, init),
      update: (id: string, input: ExperimentEdit, init?: Init) => send<UpdatedExperiment>("PATCH", `/api/experiments/${encodeURIComponent(id)}`, input, init),
    },
    files: {
      absolute: (input: AbsoluteFileQuery, init?: Init) => send<ProjectFile>("GET", `/api/files/abs${query(input)}`, undefined, init),
      codeTree: (id: string, input: CodeTreeQuery = {}, init?: Init) => send<CodeTree>("GET", `/api/projects/${encodeURIComponent(id)}/code-tree${query(input)}`, undefined, init),
      compileLatex: (id: string, input: CompileLatexRequest, init?: Init) => send<LatexCompileResult>("POST", `/api/projects/${encodeURIComponent(id)}/file/latex`, input, init),
      get: (id: string, input: ProjectFileQuery, init?: Init) => send<ProjectFile>("GET", `/api/projects/${encodeURIComponent(id)}/file${query(input)}`, undefined, init),
      manage: (id: string, input: FileActionRequest, init?: Init) => send<FileActionResult>("PATCH", `/api/projects/${encodeURIComponent(id)}/file`, input, init),
      open: (id: string, input: CheckoutFile, init?: Init) => send<Done>("POST", `/api/projects/${encodeURIComponent(id)}/file/open`, input, init),
      reveal: (id: string, input: CheckoutFile, init?: Init) => send<Done>("POST", `/api/projects/${encodeURIComponent(id)}/file/reveal`, input, init),
      workingTree: (id: string, init?: Init) => send<WorkingTreeDiff>("GET", `/api/projects/${encodeURIComponent(id)}/working-tree`, undefined, init),
      write: (id: string, input: WriteFileRequest, init?: Init) => send<SavedFile>("PUT", `/api/projects/${encodeURIComponent(id)}/file`, input, init),
    },
    git: {
      init: (id: string, init?: Init) => send<ProjectGitStatus>("POST", `/api/projects/${encodeURIComponent(id)}/git/init`, undefined, init),
      install: (init?: Init) => send<GitInstalled>("POST", `/api/git/install`, undefined, init),
      status: (id: string, init?: Init) => send<ProjectGitStatus>("GET", `/api/projects/${encodeURIComponent(id)}/git`, undefined, init),
    },
    github: {
      account: (init?: Init) => send<GithubLogin>("GET", `/api/github/account`, undefined, init),
      disable: (id: string, init?: Init) => send<GithubReply>("POST", `/api/projects/${encodeURIComponent(id)}/github/disable`, undefined, init),
      enable: (id: string, input: EnableGithubRequest, init?: Init) => send<GithubReply>("POST", `/api/projects/${encodeURIComponent(id)}/github`, input, init),
      organizations: (init?: Init) => send<GithubOrganizationList>("GET", `/api/github/organizations`, undefined, init),
      push: (id: string, init?: Init) => send<GithubReply>("POST", `/api/projects/${encodeURIComponent(id)}/github/push`, undefined, init),
      repoAccess: (input: RepoAccessQuery, init?: Init) => send<RepoAccess>("GET", `/api/github/repo-access${query(input)}`, undefined, init),
      repoPreview: (input: RepoPreviewQuery, init?: Init) => send<RepoPreview>("GET", `/api/github/project-repo-preview${query(input)}`, undefined, init),
    },
    harnesses: {
      acp: (init?: Init) => send<AcpDefinition[]>("GET", `/api/harnesses/acp`, undefined, init),
      acpPresets: (init?: Init) => send<AcpPreset[]>("GET", `/api/harnesses/acp/presets`, undefined, init),
      allowClaudeRootFullAccess: (init?: Init) => send<Done2>("POST", `/api/harnesses/claude-code/root-full-access`, undefined, init),
      createAcp: (input: AcpHarnessInput, init?: Init) => send<AcpDefinition>("POST", `/api/harnesses/acp`, input, init),
      deleteAcp: (id: string, init?: Init) => send<Acknowledged>("DELETE", `/api/harnesses/acp/${encodeURIComponent(id)}`, undefined, init),
      list: (input: HarnessQuery = {}, init?: Init) => send<unknown>("GET", `/api/harnesses${query(input)}`, undefined, init),
      removeInstall: (id: string, init?: Init) => send<null>("DELETE", `/api/harnesses/${encodeURIComponent(id)}/install`, undefined, init),
      setupCommands: (init?: Init) => send<SetupCommandsByAgent>("GET", `/api/harnesses/setup/commands`, undefined, init),
      snapshot: (id: string, init?: Init) => send<unknown>("GET", `/api/harnesses/${encodeURIComponent(id)}/snapshot`, undefined, init),
      testAcp: (input: AcpHarnessInput, init?: Init) => send<AcpTest>("POST", `/api/harnesses/acp/test`, input, init),
      updateAcp: (id: string, input: AcpHarnessInput, init?: Init) => send<AcpDefinition>("PUT", `/api/harnesses/acp/${encodeURIComponent(id)}`, input, init),
    },
    instructions: {
      get: (init?: Init) => send<Instructions>("GET", `/api/settings/instructions`, undefined, init),
      save: (input: InstructionsEdit, init?: Init) => send<Instructions>("PUT", `/api/settings/instructions`, input, init),
    },
    latex: {
      engine: (init?: Init) => send<LatexEngine>("GET", `/api/latex/engine`, undefined, init),
    },
    latexTemplates: {
      delete: (input: ByName, init?: Init) => send<Acknowledged>("DELETE", `/api/latex-templates${query(input)}`, undefined, init),
      list: (init?: Init) => send<LatexTemplateList>("GET", `/api/latex-templates`, undefined, init),
      upload: (input: FileUpload, init?: Init) => send<SavedLatexTemplate>("POST", `/api/latex-templates`, input, init),
    },
    localModels: {
      check: (id: string, init?: Init) => send<CheckedModels>("POST", `/api/local-models/${encodeURIComponent(id)}/check`, undefined, init),
      connect: (input: LocalModelConnect, init?: Init) => send<ConnectedModel>("POST", `/api/local-models`, input, init),
      discover: (input: LocalModelProbe, init?: Init) => send<DiscoveredModels>("POST", `/api/local-models/discover`, input, init),
      list: (init?: Init) => send<LocalModelConnection[]>("GET", `/api/local-models`, undefined, init),
      remove: (id: string, input: RemoveLocalModelQuery = {}, init?: Init) => send<Acknowledged>("DELETE", `/api/local-models/${encodeURIComponent(id)}${query(input)}`, undefined, init),
    },
    opencode: {
      addProvider: (input: OpenCodeProviderAdd, init?: Init) => send<CreatedId>("POST", `/api/opencode/providers`, input, init),
      cancelSignIn: (attempt: string, init?: Init) => send<Acknowledged>("DELETE", `/api/opencode/sign-in/${encodeURIComponent(attempt)}`, undefined, init),
      integrations: (init?: Init) => send<unknown>("GET", `/api/opencode/integrations`, undefined, init),
      providers: (init?: Init) => send<OpenCodeProvider[]>("GET", `/api/opencode/providers`, undefined, init),
      removeFoundProvider: (id: string, init?: Init) => send<Acknowledged>("DELETE", `/api/opencode/found-providers/${encodeURIComponent(id)}`, undefined, init),
      removeProvider: (id: string, init?: Init) => send<Acknowledged>("DELETE", `/api/opencode/providers/${encodeURIComponent(id)}`, undefined, init),
      replaceKey: (id: string, input: OpenCodeKey, init?: Init) => send<Acknowledged>("PUT", `/api/opencode/providers/${encodeURIComponent(id)}/key`, input, init),
      signIn: (input: OpenCodeSignInRequest, init?: Init) => send<OpenCodeSignIn>("POST", `/api/opencode/sign-in`, input, init),
      signInCode: (attempt: string, input: SignInCode, init?: Init) => send<Acknowledged>("POST", `/api/opencode/sign-in/${encodeURIComponent(attempt)}/code`, input, init),
      signInStatus: (attempt: string, init?: Init) => send<OpenCodeSignInStatus>("GET", `/api/opencode/sign-in/${encodeURIComponent(attempt)}`, undefined, init),
    },
    operations: {
      get: (id: string, init?: Init) => send<Operation>("GET", `/api/operations/${encodeURIComponent(id)}`, undefined, init),
    },
    overleaf: {
      connect: (id: string, input: OverleafFileRequest, init?: Init) => send<OverleafState>("POST", `/api/projects/${encodeURIComponent(id)}/file/overleaf`, input, init),
      deleteSession: (init?: Init) => send<OverleafSession>("DELETE", `/api/overleaf/session`, undefined, init),
      deleteToken: (init?: Init) => send<OverleafToken>("DELETE", `/api/overleaf/token`, undefined, init),
      importSession: (input: ImportOverleafSessionRequest, init?: Init) => send<OverleafSession>("POST", `/api/overleaf/session/import`, input, init),
      link: (id: string, input: OverleafFileQuery, init?: Init) => send<OverleafState>("GET", `/api/projects/${encodeURIComponent(id)}/file/overleaf${query(input)}`, undefined, init),
      setSession: (input: OverleafSessionRequest, init?: Init) => send<OverleafSession>("POST", `/api/overleaf/session`, input, init),
      setToken: (input: OverleafTokenRequest, init?: Init) => send<OverleafToken>("POST", `/api/overleaf/token`, input, init),
      settings: (init?: Init) => send<OverleafSettings>("GET", `/api/overleaf/settings`, undefined, init),
      startLive: (id: string, input: OverleafFileRequest, init?: Init) => send<OverleafLive>("POST", `/api/projects/${encodeURIComponent(id)}/file/overleaf/live`, input, init),
      status: (id: string, input: OverleafFileQuery, init?: Init) => send<OverleafRemote>("GET", `/api/projects/${encodeURIComponent(id)}/file/overleaf/status${query(input)}`, undefined, init),
      stopLive: (id: string, input: OverleafFileQuery, init?: Init) => send<OverleafLive>("DELETE", `/api/projects/${encodeURIComponent(id)}/file/overleaf/live${query(input)}`, undefined, init),
      sync: (id: string, input: OverleafFileRequest, init?: Init) => send<OverleafSyncResult>("POST", `/api/projects/${encodeURIComponent(id)}/file/overleaf/sync`, input, init),
      unlink: (id: string, input: OverleafFileQuery, init?: Init) => send<OverleafState>("DELETE", `/api/projects/${encodeURIComponent(id)}/file/overleaf${query(input)}`, undefined, init),
    },
    papers: {
      resolve: (input: PaperResolveQuery, init?: Init) => send<ResolvedPaperReply>("GET", `/api/papers/resolve${query(input)}`, undefined, init),
      search: (input: PaperSearchQuery, init?: Init) => send<PaperHits>("GET", `/api/papers/search${query(input)}`, undefined, init),
    },
    projectPath: {
      pick: (init?: Init) => send<PickedFolder>("POST", `/api/project-path/pick`, undefined, init),
      status: (input: PathStatusQuery = {}, init?: Init) => send<ProjectPathStatus>("GET", `/api/project-path/status${query(input)}`, undefined, init),
    },
    projectSettings: {
      get: (id: string, init?: Init) => send<ProjectSettings>("GET", `/api/projects/${encodeURIComponent(id)}/settings`, undefined, init),
      update: (id: string, input: ProjectSettingsEdit, init?: Init) => send<ProjectSettings>("PATCH", `/api/projects/${encodeURIComponent(id)}/settings`, input, init),
    },
    projects: {
      activity: (init?: Init) => send<ProjectActivityList>("GET", `/api/projects/activity`, undefined, init),
      create: (input: NewProject, init?: Init) => send<CreatedProject>("POST", `/api/projects`, input, init),
      delete: (id: string, input: DeleteProjectQuery = {}, init?: Init) => send<DeletedProject>("DELETE", `/api/projects/${encodeURIComponent(id)}${query(input)}`, undefined, init),
      get: (id: string, init?: Init) => send<ProjectReply>("GET", `/api/projects/${encodeURIComponent(id)}`, undefined, init),
      list: (init?: Init) => send<ProjectList>("GET", `/api/projects`, undefined, init),
      open: (id: string, init?: Init) => send<ProjectReply>("POST", `/api/projects/${encodeURIComponent(id)}/open`, undefined, init),
      scratch: (init?: Init) => send<ProjectReply>("POST", `/api/projects/scratch`, undefined, init),
      update: (id: string, input: ProjectEdit, init?: Init) => send<ProjectReply>("PATCH", `/api/projects/${encodeURIComponent(id)}`, input, init),
    },
    remote: {
      addHost: (input: AddRemoteHostReq, init?: Init) => send<AddedHost>("POST", `/api/remote/hosts`, input, init),
      disconnect: (id: string, init?: Init) => send<RemoteSessionInfo>("POST", `/api/remote/sessions/${encodeURIComponent(id)}/disconnect`, undefined, init),
      hosts: (init?: Init) => send<RemoteHosts>("GET", `/api/remote/hosts`, undefined, init),
      reconnect: (id: string, init?: Init) => send<RemoteSessionInfo>("POST", `/api/remote/sessions/${encodeURIComponent(id)}/reconnect`, undefined, init),
      removeHost: (host: string, init?: Init) => send<OkReply>("DELETE", `/api/remote/hosts/${encodeURIComponent(host)}`, undefined, init),
      session: (id: string, init?: Init) => send<RemoteSessionInfo>("GET", `/api/remote/sessions/${encodeURIComponent(id)}`, undefined, init),
      sessions: (init?: Init) => send<RemoteSessions>("GET", `/api/remote/sessions`, undefined, init),
      update: (id: string, init?: Init) => send<RemoteSessionInfo>("POST", `/api/remote/sessions/${encodeURIComponent(id)}/update`, undefined, init),
      updateHost: (host: string, input: AddSshHostReq, init?: Init) => send<UpdatedHost>("PUT", `/api/remote/hosts/${encodeURIComponent(host)}`, input, init),
    },
    runs: {
      abandon: (id: string, init?: Init) => send<ApiRun>("POST", `/api/runs/${encodeURIComponent(id)}/abandon`, undefined, init),
      cleanup: (id: string, init?: Init) => send<unknown>("POST", `/api/runs/${encodeURIComponent(id)}/cleanup`, undefined, init),
      diff: (id: string, init?: Init) => send<DiffPayload>("GET", `/api/runs/${encodeURIComponent(id)}/diff`, undefined, init),
      get: (id: string, init?: Init) => send<RunReply>("GET", `/api/runs/${encodeURIComponent(id)}`, undefined, init),
      instances: (init?: Init) => send<InstanceList>("GET", `/api/instances`, undefined, init),
      list: (input: RunFilter = {}, init?: Init) => send<StoredRunList>("GET", `/api/runs${query(input)}`, undefined, init),
      listProject: (id: string, input: ProjectRunsQuery = {}, init?: Init) => send<ProjectRunList>("GET", `/api/projects/${encodeURIComponent(id)}/runs${query(input)}`, undefined, init),
      log: (id: string, input: RunLogQuery, init?: Init) => send<unknown>("GET", `/api/runs/${encodeURIComponent(id)}/log${query(input)}`, undefined, init),
      logs: (id: string, input: RunLogsQuery = {}, init?: Init) => send<LogChunk>("GET", `/api/runs/${encodeURIComponent(id)}/logs${query(input)}`, undefined, init),
      look: (id: string, init?: Init) => send<unknown>("POST", `/api/runs/${encodeURIComponent(id)}/look`, undefined, init),
      tensorboard: (id: string, init?: Init) => send<TensorboardDir>("GET", `/api/runs/${encodeURIComponent(id)}/tensorboard`, undefined, init),
    },
    settings: {
      bugReports: (init?: Init) => send<BugReportSettings>("GET", `/api/settings/bug-reports`, undefined, init),
      dataDir: (init?: Init) => send<DataDirSettings>("GET", `/api/settings/data-dir`, undefined, init),
      deleteEnv: (key: string, input: EnvQuery = {}, init?: Init) => send<EnvSettings>("DELETE", `/api/settings/env/${encodeURIComponent(key)}${query(input)}`, undefined, init),
      env: (input: EnvQuery = {}, init?: Init) => send<EnvSettings>("GET", `/api/settings/env${query(input)}`, undefined, init),
      git: (init?: Init) => send<GitSettings>("GET", `/api/settings/git`, undefined, init),
      litSources: (init?: Init) => send<LitSourcesSettings>("GET", `/api/settings/lit-sources`, undefined, init),
      moveDataDir: (input: DataDirReq, init?: Init) => send<Started>("POST", `/api/settings/data-dir/move`, input, init),
      network: (init?: Init) => send<PublicNetwork>("GET", `/api/settings/network`, undefined, init),
      profile: (init?: Init) => send<ResearchProfile>("GET", `/api/settings/profile`, undefined, init),
      projects: (init?: Init) => send<ProjectDefaultsSettings>("GET", `/api/settings/projects`, undefined, init),
      runEngine: (init?: Init) => send<RunEngineSettings>("GET", `/api/settings/run-engine`, undefined, init),
      setBugReports: (input: BugReportSettings, init?: Init) => send<BugReportSettings>("POST", `/api/settings/bug-reports`, input, init),
      setDataDir: (input: DataDirReq, init?: Init) => send<DataDirSettings>("POST", `/api/settings/data-dir`, input, init),
      setEnv: (input: SetEnvVarReq, init?: Init) => send<EnvSettings>("POST", `/api/settings/env`, input, init),
      setGit: (input: SetGitSettingsReq, init?: Init) => send<GitSettings>("POST", `/api/settings/git`, input, init),
      setLitSources: (input: LitSourcesSettings, init?: Init) => send<LitSourcesSettings>("POST", `/api/settings/lit-sources`, input, init),
      setProfile: (input: SetProfileReq, init?: Init) => send<ResearchProfile>("POST", `/api/settings/profile`, input, init),
      setProjects: (input: SetProjectDefaultsReq, init?: Init) => send<ProjectDefaultsSettings>("POST", `/api/settings/projects`, input, init),
      setRunEngine: (init?: Init) => send<RunEngineSettings>("POST", `/api/settings/run-engine`, undefined, init),
      setTelemetry: (input: SetTelemetryReq, init?: Init) => send<TelemetrySettings>("POST", `/api/settings/telemetry`, input, init),
      setUiState: (input: SetUiStateReq, init?: Init) => send<UiState>("POST", `/api/settings/ui-state`, input, init),
      telemetry: (init?: Init) => send<TelemetrySettings>("GET", `/api/settings/telemetry`, undefined, init),
      uiState: (init?: Init) => send<UiState>("GET", `/api/settings/ui-state`, undefined, init),
      validateDataDir: (input: DataDirReq, init?: Init) => send<DataDirValidation>("POST", `/api/settings/data-dir/validate`, input, init),
    },
    sharing: {
      get: (slug: string, init?: Init) => send<SharedProjectReply>("GET", `/api/shared-projects/${encodeURIComponent(slug)}`, undefined, init),
      link: (id: string, init?: Init) => send<ProjectLink>("GET", `/api/projects/${encodeURIComponent(id)}/publish`, undefined, init),
    },
    skills: {
      get: (name: string, input: SkillsQuery = {}, init?: Init) => send<SkillContent>("GET", `/api/skills/${encodeURIComponent(name)}${query(input)}`, undefined, init),
      list: (input: SkillsQuery = {}, init?: Init) => send<SkillList>("GET", `/api/skills${query(input)}`, undefined, init),
    },
    starterPrompts: {
      get: (id: string, input: StarterPromptsQuery = {}, init?: Init) => send<ProjectStarterPrompts>("GET", `/api/projects/${encodeURIComponent(id)}/starter-prompts${query(input)}`, undefined, init),
      prewarm: (input: PrewarmRequest, init?: Init) => send<Prewarmed>("POST", `/api/projects/starter-prompts/prewarm`, input, init),
    },
    swarms: {
      answerQuestion: (id: string, questionId: string, input: AnswerQuestionBody, init?: Init) => send<SwarmQuestionReply>("POST", `/api/swarms/${encodeURIComponent(id)}/questions/${encodeURIComponent(questionId)}/answer`, input, init),
      checkin: (id: string, input: CheckinControlBody, init?: Init) => send<SwarmDetail>("POST", `/api/swarms/${encodeURIComponent(id)}/checkin`, input, init),
      control: (id: string, input: ControlSwarmBody, init?: Init) => send<SwarmDetail>("POST", `/api/swarms/${encodeURIComponent(id)}/control`, input, init),
      create: (id: string, input: CreateSwarmBody, init?: Init) => send<SwarmDetail>("POST", `/api/projects/${encodeURIComponent(id)}/swarms`, input, init),
      get: (id: string, init?: Init) => send<SwarmDetail>("GET", `/api/swarms/${encodeURIComponent(id)}`, undefined, init),
      list: (id: string, init?: Init) => send<SwarmList>("GET", `/api/projects/${encodeURIComponent(id)}/swarms`, undefined, init),
      markRead: (id: string, input: MarkReadBody, init?: Init) => send<Acknowledged>("POST", `/api/swarms/${encodeURIComponent(id)}/read`, input, init),
      post: (id: string, input: CreatePostBody, init?: Init) => send<SwarmPostReply>("POST", `/api/swarms/${encodeURIComponent(id)}/posts`, input, init),
      switchMemberAgent: (id: string, memberId: string, input: SwitchMemberAgentBody, init?: Init) => send<SwarmDetail>("POST", `/api/swarms/${encodeURIComponent(id)}/members/${encodeURIComponent(memberId)}/agent`, input, init),
    },
    terminals: {
      close: (id: string, terminalId: string, init?: Init) => send<Done>("DELETE", `/api/projects/${encodeURIComponent(id)}/terminals/${encodeURIComponent(terminalId)}`, undefined, init),
    },
    tools: {
      answer: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/answer`, input, init),
      cancel: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/cancel`, input, init),
      chats: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/chats`, input, init),
      delegate: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/delegate`, input, init),
      models: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/models`, input, init),
      propose_instructions: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/propose_instructions`, input, init),
      propose_swarm: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/propose_swarm`, input, init),
      read: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/read`, input, init),
      request_env: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/request_env`, input, init),
      send: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/send`, input, init),
      status: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/status`, input, init),
      subscribe: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/subscribe`, input, init),
      swarm_ask: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_ask`, input, init),
      swarm_post: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_post`, input, init),
      swarm_question_dedupe: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_question_dedupe`, input, init),
      swarm_question_dismiss: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_question_dismiss`, input, init),
      swarm_questions: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_questions`, input, init),
      swarm_read: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_read`, input, init),
      swarm_reply: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_reply`, input, init),
      swarm_status: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_status`, input, init),
      swarm_steer: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_steer`, input, init),
      swarm_swap_model: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_swap_model`, input, init),
      swarm_triage_question: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_triage_question`, input, init),
      swarm_who: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_who`, input, init),
      unsubscribe: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/unsubscribe`, input, init),
      wait: (id: string, input: unknown, init?: Init) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/wait`, input, init),
    },
    trackio: {
      metrics: (input: TrackioMetricsRequest, init?: Init) => send<TrackioAnswer>("POST", `/api/trackio/metrics`, input, init),
      preflight: (init?: Init) => send<TrackioPreflight>("POST", `/api/settings/trackio/preflight`, undefined, init),
      projectRuns: (id: string, init?: Init) => send<TrackioRuns>("GET", `/api/trackio/projects/${encodeURIComponent(id)}/runs`, undefined, init),
      runMetrics: (id: string, run: string, init?: Init) => send<TrackioRunMetrics>("GET", `/api/trackio/projects/${encodeURIComponent(id)}/runs/${encodeURIComponent(run)}/metrics`, undefined, init),
    },
    usage: {
      clearLimit: (input: ClearLimitRequest, init?: Init) => send<Acknowledged>("POST", `/api/usage/limit/clear`, input, init),
      get: (input: UsageQuery = {}, init?: Init) => send<UsageReport>("GET", `/api/usage${query(input)}`, undefined, init),
      recordAntigravityInvocation: (input: AntigravityInvocation, init?: Init) => send<Done2>("POST", `/api/usage/antigravity-invocations`, input, init),
      refresh: (input: UsageQuery = {}, init?: Init) => send<UsageReport>("POST", `/api/usage/refresh${query(input)}`, undefined, init),
      reset: (input: ResetRequest, init?: Init) => send<UsageReset>("POST", `/api/usage/reset`, input, init),
    },
    userSkills: {
      delete: (input: ByName, init?: Init) => send<Acknowledged>("DELETE", `/api/user-skills${query(input)}`, undefined, init),
      get: (name: string, init?: Init) => send<SkillContent>("GET", `/api/user-skills/${encodeURIComponent(name)}`, undefined, init),
      list: (init?: Init) => send<UserSkillList>("GET", `/api/user-skills`, undefined, init),
      update: (name: string, input: SkillMarkdown, init?: Init) => send<SavedUserSkill>("PUT", `/api/user-skills/${encodeURIComponent(name)}`, input, init),
      upload: (input: FileUpload, init?: Init) => send<SavedUserSkill>("POST", `/api/user-skills`, input, init),
    },
    workspace: {
      get: (id: string, init?: Init) => send<WorkspaceState | null>("GET", `/api/projects/${encodeURIComponent(id)}/ui-state`, undefined, init),
      save: (id: string, input: WorkspaceStateInput, init?: Init) => send<WorkspaceState>("POST", `/api/projects/${encodeURIComponent(id)}/ui-state`, input, init),
    },
  };
}
