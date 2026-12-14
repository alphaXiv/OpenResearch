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
  run: unknown;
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
  harness: HarnessId;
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
  status: string;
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
  backend: unknown;
  command?: string;
  lostReason: string | null;
  noticeError: string | null;
  chatSessionId?: string;
  logCollection?: string;
  logCollectionError?: string;
  monitor: unknown;
  outcome: unknown;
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

export interface BugReportSettings {
  linear: boolean;
}

export interface BuildNotes {
  base: string;
  commits: string[];
}

export interface ChatCompute {
  runs: number;
  costMicros: number;
  currency: string;
  running: boolean;
  unpriced: number;
}

export interface ChatExperiment {
  experiment: unknown;
  projectName: string;
  currentRun: unknown;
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
  messages: unknown[];
  queued: unknown[];
  activeLeafId: string | null;
}

export type ChatMoved =
  | MovedChat
  | PendingMove;

export interface ChatReply {
  session: unknown;
  reportedModel: string | null;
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

export interface ChatSpend {
  agent: Money[];
  compute: ChatCompute | null;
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
  harness: string | null;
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
  | { type: "live"; }
  | { since: number; cause: string; type: "unreachable"; }
  | { since: number; cause: string; type: "needs_auth"; }
  | { since: number; detail: string; type: "unreconciled"; }
  | { since: number; count: number; type: "stopping"; };

export interface ContainerCheck {
  reference: string;
  ready: boolean;
  error: string | null;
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

export interface HarnessSetupCommands {
  install: string;
  installUrl: string | null;
  managedFrom: string;
  login: string;
  update: string;
  requiresNpm: boolean;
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

export type MaybeSwarm =
  | unknown
  | NoSwarm;

export interface Message {
  error: string;
}

export interface MessageReply {
  message: unknown;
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

export interface ModelNudge {
  id: string;
  model: string;
  kind: NudgeKind;
  until?: string;
  message?: string;
  colors: NudgeColors;
}

export interface Money {
  micros: number;
  currency: string;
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

export interface NoSwarm {
  swarm: unknown;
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

export interface Org {
  id: string;
  name: string;
  createdBy: string;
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

export interface PickedFolder {
  path: string | null;
}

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

export interface ReportModel {
  harness: string;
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

export type RunBannerLevel = "line" | "strip";

export interface RunEngineSettings {
  enabled: boolean;
  forcedBy: string | null;
}

export interface RunInstance {
  id: string;
  experimentId: string;
  status: string;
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
  backend: unknown;
  command?: string;
  lostReason: string | null;
  noticeError: string | null;
  chatSessionId?: string;
  logCollection?: string;
  logCollectionError?: string;
  monitor: unknown;
  outcome: unknown;
  projectName?: string;
}

export interface RunReply {
  run: ApiRun;
}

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

export type Sent =
  | TurnReply
  | Steered;

export interface SessionList {
  sessions: unknown[];
}

export interface SessionReply {
  session: unknown;
}

export interface SessionWorktree {
  exists: boolean;
  branch: string | null;
  baselineBranch: string;
  baseSha: string;
  files: unknown;
  diff: unknown;
}

export type SetupCommandsByAgent = Record<string, HarnessSetupCommands>;

export interface SharedProjectReply {
  sharedProject: PublicProject;
}

export interface ShownRun {
  sessionId: string;
  run: unknown;
  experimentName: string | null;
  experimentSlug: string;
  runNo: number;
  runCount: number;
  watch: unknown;
}

export type ShownRunList =
  | ShownRunsWithFailures
  | ShownRun[];

export interface ShownRunsWithFailures {
  runs: ShownRun[];
  failedSessions: string[];
}

export interface SidebarCursor {
  updatedAt: number;
  id: string;
}

export interface SidebarPage {
  sessions: unknown[];
  next: SidebarCursor | null;
  total: number;
  totals: unknown;
}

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

export interface SwarmList {
  swarms: unknown[];
}

export interface SwarmPostReply {
  post: unknown;
}

export interface SwarmQuestionReply {
  question: unknown;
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
  turn: unknown;
}

export type UiEvent =
  | { event: "chat.message"; data: unknown; }
  | { event: "chat.session"; data: { session: unknown; }; }
  | { event: "chat.session.deleted"; data: { sessionId: string; }; }
  | { event: "chat.busy"; data: { sessionId: string; busy: boolean; }; }
  | { event: "chat.background"; data: { sessionId: string; }; }
  | { event: "chat.usage"; data: { sessionId: string; usage: unknown; }; }
  | { event: "chat.branch"; data: { sessionId: string; activeLeafId: string | null; }; }
  | { event: "chat.queued"; data: unknown; }
  | { event: "chat.report"; data: { sessionId: string; report: unknown; }; }
  | { event: "chat.sidebar"; data: unknown; }
  | { event: "chat.runs"; data: Record<string, never>; }
  | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string; }; }
  | { event: "harness.auth"; data: { harness: string; authState: HarnessAuthState; }; }
  | { event: "harness.catalog"; data: Record<string, never>; }
  | { event: "usage.changed"; data: Record<string, never>; }
  | { event: "resync.required"; data: Record<string, never>; }
  | { event: "datadir.move.progress"; data: unknown; }
  | { event: "datadir.move.done"; data: unknown; }
  | { event: "datadir.move.error"; data: { error: string; }; }
  | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId: string | null; paths: string[]; }; }
  | { event: "overleaf.live"; data: { key: string; status: OverleafLiveStatus; }; }
  | { event: "update.status"; data: unknown; }
  | { event: "project.updated"; data: { project: unknown; }; }
  | { event: "files.updated"; data: { projectId: string; }; }
  | { event: "experiment.updated"; data: { experiment: unknown; }; }
  | { event: "run.updated"; data: { run: unknown; }; }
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
  agent?: unknown;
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
  images?: unknown[];
  annotations?: unknown[];
  mode?: SendMode | null;
}

export interface ChatTakeOver {
  agent: unknown;
  text: string;
  clientTurnId?: string | null;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  planMode?: boolean | null;
  reasoningLevel?: string | null;
  images?: unknown[];
  annotations?: unknown[];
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

export type ControlSwarmBody = { action: string; reason?: string | null; };

export interface CreatePostBody {
  body: string;
  replyTo?: number | null;
}

export interface CreateSwarmBody {
  sessionId?: string | null;
  sourceSessionId?: string | null;
  title?: string | null;
  goal: string;
  config?: unknown;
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
  annotations?: unknown[];
  env?: unknown[];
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
  agent?: unknown;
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

export interface SwitchMemberAgentBody {
  agent: unknown;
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

export type Send = <T>(method: Method, path: string, body: unknown, signal?: AbortSignal) => Promise<T>;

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
      addSshKey: (signal?: AbortSignal) => send<OkReply>("POST", `/api/settings/openresearch/ssh-key`, undefined, signal),
      logout: (signal?: AbortSignal) => send<OkReply>("POST", `/api/settings/openresearch/logout`, undefined, signal),
      openresearch: (signal?: AbortSignal) => send<OpenResearchAccount>("GET", `/api/account/openresearch`, undefined, signal),
      settings: (signal?: AbortSignal) => send<OpenResearchSettings>("GET", `/api/settings/openresearch`, undefined, signal),
    },
    agents: {
      createProfile: (input: NewAgentProfile, signal?: AbortSignal) => send<CreatedId>("POST", `/api/agent-profiles`, input, signal),
      deleteProfile: (id: string, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/agent-profiles/${encodeURIComponent(id)}`, undefined, signal),
      edit: (key: string, input: AgentEdit, signal?: AbortSignal) => send<Done2>("PATCH", `/api/agents/${encodeURIComponent(key)}`, input, signal),
      status: (signal?: AbortSignal) => send<RunningAgents>("GET", `/api/agent/status`, undefined, signal),
    },
    alphaxiv: {
      folders: (signal?: AbortSignal) => send<unknown>("GET", `/api/alphaxiv/folders`, undefined, signal),
      me: (signal?: AbortSignal) => send<unknown>("GET", `/api/alphaxiv/me`, undefined, signal),
      papers: (input: AlphaXivPapersQuery = {}, signal?: AbortSignal) => send<unknown>("GET", `/api/alphaxiv/papers${query(input)}`, undefined, signal),
    },
    app: {
      announcement: (signal?: AbortSignal) => send<AnnouncementReply>("GET", `/api/announcement`, undefined, signal),
      applyUpdate: (signal?: AbortSignal) => send<UpdateStatus>("POST", `/api/update/apply`, undefined, signal),
      autoUpdate: (input: SetAutoUpdateReq, signal?: AbortSignal) => send<UpdateStatus>("POST", `/api/update/auto`, input, signal),
      completeOnboarding: (input: CompleteOnboardingReq, signal?: AbortSignal) => send<OnboardingCompleted>("POST", `/api/onboarding/complete`, input, signal),
      dismissAnnouncement: (input: DismissReq, signal?: AbortSignal) => send<OkReply>("POST", `/api/announcement/dismiss`, input, signal),
      fileManager: (input: Record<string, string> = {}, signal?: AbortSignal) => send<FileManagerInfo>("GET", `/api/file-manager${query(input)}`, undefined, signal),
      installCli: (input: InstallCliReq, signal?: AbortSignal) => send<InstalledCli>("POST", `/api/update/install-cli`, input, signal),
      modelFeed: (signal?: AbortSignal) => send<ModelFeed>("GET", `/api/model-feed`, undefined, signal),
      search: (input: ChatSearchQuery, signal?: AbortSignal) => send<ChatSearchPage>("GET", `/api/search${query(input)}`, undefined, signal),
      telemetryEvent: (input: UiEventReq, signal?: AbortSignal) => send<OkReply>("POST", `/api/telemetry/event`, input, signal),
      telemetryLocale: (input: SetLocaleReq, signal?: AbortSignal) => send<LocaleReply>("POST", `/api/telemetry/locale`, input, signal),
      update: (signal?: AbortSignal) => send<UpdateStatus>("GET", `/api/update`, undefined, signal),
      updateChannel: (input: SetUpdateChannelReq, signal?: AbortSignal) => send<UpdateStatus>("POST", `/api/update/channel`, input, signal),
      updateNotes: (signal?: AbortSignal) => send<BuildNotes | null>("GET", `/api/update/notes`, undefined, signal),
    },
    artifacts: {
      delete: (id: string, input: ArtifactPathQuery, signal?: AbortSignal) => send<Done>("DELETE", `/api/projects/${encodeURIComponent(id)}/files${query(input)}`, undefined, signal),
      list: (id: string, signal?: AbortSignal) => send<ProjectArtifacts>("GET", `/api/projects/${encodeURIComponent(id)}/files`, undefined, signal),
      manage: (id: string, input: FileActionRequest, signal?: AbortSignal) => send<FileActionResult>("PATCH", `/api/projects/${encodeURIComponent(id)}/files`, input, signal),
      reveal: (id: string, input: ArtifactRevealRequest, signal?: AbortSignal) => send<Done>("POST", `/api/projects/${encodeURIComponent(id)}/files/reveal`, input, signal),
    },
    chats: {
      activeRuns: (signal?: AbortSignal) => send<ActiveRun[]>("GET", `/api/chat/active-runs`, undefined, signal),
      branch: (id: string, input: BranchPick, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/branch`, input, signal),
      cancelMove: (id: string, input: CancelMoveQuery = {}, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/chat/sessions/${encodeURIComponent(id)}/project${query(input)}`, undefined, signal),
      cancelQueued: (id: string, itemId: string, signal?: AbortSignal) => send<QueueRemoved>("DELETE", `/api/chat/sessions/${encodeURIComponent(id)}/queue/${encodeURIComponent(itemId)}`, undefined, signal),
      cited: (cited: string, signal?: AbortSignal) => send<CitedMessage>("GET", `/api/chat/messages/${encodeURIComponent(cited)}`, undefined, signal),
      compact: (id: string, signal?: AbortSignal) => send<MessageReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/compact`, undefined, signal),
      configure: (id: string, input: NativeConfiguration, signal?: AbortSignal) => send<unknown>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/configuration`, input, signal),
      create: (input: NewChat, signal?: AbortSignal) => send<SessionReply>("POST", `/api/chat/sessions`, input, signal),
      delete: (id: string, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/chat/sessions/${encodeURIComponent(id)}`, undefined, signal),
      dismissShownRun: (id: string, runId: string, signal?: AbortSignal) => send<Dismissed>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/shown-runs/${encodeURIComponent(runId)}/dismiss`, undefined, signal),
      experiments: (id: string, signal?: AbortSignal) => send<ChatExperiments>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/experiments`, undefined, signal),
      fork: (id: string, input: ForkRequest, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/fork`, input, signal),
      get: (id: string, signal?: AbortSignal) => send<ChatReply>("GET", `/api/chat/sessions/${encodeURIComponent(id)}`, undefined, signal),
      interrupt: (id: string, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/interrupt`, undefined, signal),
      limitTimer: (id: string, input: LimitTimerState, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/limit-timer`, input, signal),
      list: (input: SessionsQuery = {}, signal?: AbortSignal) => send<ChatList>("GET", `/api/chat/sessions${query(input)}`, undefined, signal),
      litSources: (id: string, signal?: AbortSignal) => send<ChatLitSourceSettings>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/lit-sources`, undefined, signal),
      markReportRead: (id: string, input: ReportRead, signal?: AbortSignal) => send<unknown>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/read`, input, signal),
      messages: (id: string, signal?: AbortSignal) => send<ChatMessages>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/messages`, undefined, signal),
      milestone: (id: string, input: MilestoneNote, signal?: AbortSignal) => send<MilestoneAnswer>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/milestone`, input, signal),
      move: (id: string, input: ChatProjectMove, signal?: AbortSignal) => send<ChatMoved>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/project`, input, signal),
      nativeImport: (input: NativeImportRequest, signal?: AbortSignal) => send<SessionReply>("POST", `/api/chat/native-sessions/import`, input, signal),
      nativeList: (signal?: AbortSignal) => send<NativeChats>("GET", `/api/chat/native-sessions`, undefined, signal),
      recoverTurn: (id: string, turnId: string, input: RecoverRequest, signal?: AbortSignal) => send<TurnReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/turns/${encodeURIComponent(turnId)}/recover`, input, signal),
      refreshReport: (id: string, signal?: AbortSignal) => send<unknown>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/refresh`, undefined, signal),
      report: (id: string, signal?: AbortSignal) => send<unknown>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/report`, undefined, signal),
      reportModels: (id: string, signal?: AbortSignal) => send<ReportModelList>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/report/models`, undefined, signal),
      respond: (id: string, input: PromptResponse, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/respond`, input, signal),
      retryQueued: (id: string, itemId: string, signal?: AbortSignal) => send<QueueRetried>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/queue/${encodeURIComponent(itemId)}`, undefined, signal),
      send: (id: string, input: ChatSend, signal?: AbortSignal) => send<Sent>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/message`, input, signal),
      setLitSources: (id: string, input: ChatLitSourceSettingsInput, signal?: AbortSignal) => send<ChatLitSourceSettings>("PUT", `/api/chat/sessions/${encodeURIComponent(id)}/lit-sources`, input, signal),
      setReportEnabled: (id: string, input: ReportEnabled, signal?: AbortSignal) => send<unknown>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/enabled`, input, signal),
      setReportModel: (id: string, input: ReportModelPick, signal?: AbortSignal) => send<unknown>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/report/model`, input, signal),
      shell: (id: string, input: ShellCommand, signal?: AbortSignal) => send<MessageReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/shell`, input, signal),
      shownRuns: (input: ShownRunsQuery = {}, signal?: AbortSignal) => send<ShownRunList>("GET", `/api/chat/shown-runs${query(input)}`, undefined, signal),
      side: (id: string, input: SideChat, signal?: AbortSignal) => send<SessionReply>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/side`, input, signal),
      steerQueued: (id: string, itemId: string, signal?: AbortSignal) => send<Steered>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/queue/${encodeURIComponent(itemId)}/steer`, undefined, signal),
      stopAndArchive: (id: string, signal?: AbortSignal) => send<unknown>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/stop-and-archive`, undefined, signal),
      stopBackground: (id: string, task: string, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/background/${encodeURIComponent(task)}/stop`, undefined, signal),
      subagent: (id: string, input: SubagentQuery, signal?: AbortSignal) => send<unknown>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/subagent${query(input)}`, undefined, signal),
      submission: (id: string, clientId: string, signal?: AbortSignal) => send<SubmissionState>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/submissions/${encodeURIComponent(clientId)}`, undefined, signal),
      swarm: (id: string, signal?: AbortSignal) => send<MaybeSwarm>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/swarm`, undefined, signal),
      takeOver: (id: string, input: ChatTakeOver, signal?: AbortSignal) => send<Sent>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/takeover`, input, signal),
      update: (id: string, input: ChatEdit, signal?: AbortSignal) => send<SessionReply>("PATCH", `/api/chat/sessions/${encodeURIComponent(id)}`, input, signal),
      worktree: (id: string, signal?: AbortSignal) => send<ChatWorktree>("GET", `/api/chat/sessions/${encodeURIComponent(id)}/worktree`, undefined, signal),
    },
    compute: {
      action: (action: string, input: unknown, signal?: AbortSignal) => send<unknown>("POST", `/api/compute/${encodeURIComponent(action)}`, input, signal),
      addSshHost: (input: AddSshHostReq, signal?: AbortSignal) => send<AddedHost>("POST", `/api/settings/ssh/hosts`, input, signal),
      backends: (signal?: AbortSignal) => send<BackendList>("GET", `/api/compute/backends`, undefined, signal),
      configure: (backend: string, input: unknown, signal?: AbortSignal) => send<unknown>("POST", `/api/compute/configure/${encodeURIComponent(backend)}`, input, signal),
      gpus: (input: GpusQuery, signal?: AbortSignal) => send<ComputeGpus>("GET", `/api/compute/gpus${query(input)}`, undefined, signal),
      hf: (signal?: AbortSignal) => send<HfSettings>("GET", `/api/settings/hf`, undefined, signal),
      hosts: (signal?: AbortSignal) => send<EngineHost[]>("GET", `/api/compute/hosts`, undefined, signal),
      k8s: (signal?: AbortSignal) => send<K8sSettings>("GET", `/api/settings/k8s`, undefined, signal),
      local: (signal?: AbortSignal) => send<LocalHardware>("GET", `/api/settings/local`, undefined, signal),
      modal: (signal?: AbortSignal) => send<ModalSettings>("GET", `/api/settings/modal`, undefined, signal),
      ray: (signal?: AbortSignal) => send<RaySettings>("GET", `/api/settings/ray`, undefined, signal),
      rayPreflight: (input: RayPreflightReq, signal?: AbortSignal) => send<RayPreflight>("POST", `/api/settings/ray/preflight`, input, signal),
      removeSshHost: (host: string, signal?: AbortSignal) => send<OkReply>("DELETE", `/api/settings/ssh/hosts/${encodeURIComponent(host)}`, undefined, signal),
      retryHost: (alias: string, signal?: AbortSignal) => send<EngineHost>("POST", `/api/compute/hosts/${encodeURIComponent(alias)}/retry`, undefined, signal),
      saveHf: (input: SetHfTokenReq, signal?: AbortSignal) => send<HfSettings>("POST", `/api/settings/hf`, input, signal),
      saveHfNamespace: (input: SetHfNamespaceReq, signal?: AbortSignal) => send<HfSettings>("POST", `/api/settings/hf/namespace`, input, signal),
      saveK8s: (input: SetK8sSettingsReq, signal?: AbortSignal) => send<K8sSettings>("POST", `/api/settings/k8s`, input, signal),
      saveModal: (input: SetModalTokenReq, signal?: AbortSignal) => send<SavedModalToken>("POST", `/api/settings/modal`, input, signal),
      saveRay: (input: SetRaySettingsReq, signal?: AbortSignal) => send<RaySettings>("POST", `/api/settings/ray`, input, signal),
      saveSlurm: (input: SetSlurmSettingsReq, signal?: AbortSignal) => send<SlurmSettings>("POST", `/api/settings/slurm`, input, signal),
      saveSsh: (input: SaveSshSettingsReq, signal?: AbortSignal) => send<OkReply>("POST", `/api/settings/ssh`, input, signal),
      saveSshConfig: (input: SaveSshConfigReq, signal?: AbortSignal) => send<OkReply>("PUT", `/api/settings/ssh/config`, input, signal),
      saveTinker: (input: SetTinkerKeyReq, signal?: AbortSignal) => send<TinkerSettings>("POST", `/api/settings/tinker`, input, signal),
      saveVercel: (input: SetVercelReq, signal?: AbortSignal) => send<VercelSettings>("POST", `/api/settings/vercel`, input, signal),
      slurm: (signal?: AbortSignal) => send<SlurmSettings>("GET", `/api/settings/slurm`, undefined, signal),
      slurmPreflight: (input: SlurmPreflightReq, signal?: AbortSignal) => send<SlurmPreflight>("POST", `/api/settings/slurm/preflight`, input, signal),
      ssh: (signal?: AbortSignal) => send<SshSettings>("GET", `/api/settings/ssh`, undefined, signal),
      sshConfig: (signal?: AbortSignal) => send<SshConfigFile>("GET", `/api/settings/ssh/config`, undefined, signal),
      sshDefault: (input: SaveSshDefaultReq, signal?: AbortSignal) => send<OkReply>("POST", `/api/settings/ssh/default`, input, signal),
      sshMaster: (input: SshPreflightReq, signal?: AbortSignal) => send<SshMasterStatus>("GET", `/api/settings/ssh/master${query(input)}`, undefined, signal),
      sshPreflight: (input: SshPreflightReq, signal?: AbortSignal) => send<SshExecutionPreflight>("POST", `/api/settings/ssh/preflight`, input, signal),
      sshServiceActiveRuns: (signal?: AbortSignal) => send<ActiveRuns>("GET", `/api/ssh-service/active-runs`, undefined, signal),
      systemMetrics: (signal?: AbortSignal) => send<SystemMetrics>("GET", `/api/system/metrics`, undefined, signal),
      tinker: (signal?: AbortSignal) => send<TinkerSettings>("GET", `/api/settings/tinker`, undefined, signal),
      vercel: (signal?: AbortSignal) => send<VercelSettings>("GET", `/api/settings/vercel`, undefined, signal),
      vercelScopes: (input: VercelScopesReq, signal?: AbortSignal) => send<VercelScopes>("POST", `/api/settings/vercel/scopes`, input, signal),
    },
    experiments: {
      archive: (id: string, input: ArchiveRequest, signal?: AbortSignal) => send<ArchivedExperiments>("PATCH", `/api/experiments/${encodeURIComponent(id)}/archive`, input, signal),
      commitDiff: (id: string, sha: string, signal?: AbortSignal) => send<DiffPayload>("GET", `/api/experiments/${encodeURIComponent(id)}/commits/${encodeURIComponent(sha)}/diff`, undefined, signal),
      commits: (id: string, signal?: AbortSignal) => send<ExperimentCommits>("GET", `/api/experiments/${encodeURIComponent(id)}/commits`, undefined, signal),
      delete: (id: string, signal?: AbortSignal) => send<DeletedExperiment>("DELETE", `/api/experiments/${encodeURIComponent(id)}`, undefined, signal),
      diff: (id: string, signal?: AbortSignal) => send<DiffPayload>("GET", `/api/experiments/${encodeURIComponent(id)}/diff`, undefined, signal),
      estimate: (id: string, input: ExpRunArgs, signal?: AbortSignal) => send<EstimateReply>("POST", `/api/experiments/${encodeURIComponent(id)}/estimate`, input, signal),
      get: (id: string, signal?: AbortSignal) => send<ExperimentReply>("GET", `/api/experiments/${encodeURIComponent(id)}`, undefined, signal),
      list: (id: string, signal?: AbortSignal) => send<ExperimentList>("GET", `/api/projects/${encodeURIComponent(id)}/experiments`, undefined, signal),
      status: (id: string, input: ExperimentStatusQuery = {}, signal?: AbortSignal) => send<ExperimentStatus>("GET", `/api/experiments/${encodeURIComponent(id)}/status${query(input)}`, undefined, signal),
      update: (id: string, input: ExperimentEdit, signal?: AbortSignal) => send<UpdatedExperiment>("PATCH", `/api/experiments/${encodeURIComponent(id)}`, input, signal),
    },
    files: {
      absolute: (input: AbsoluteFileQuery, signal?: AbortSignal) => send<ProjectFile>("GET", `/api/files/abs${query(input)}`, undefined, signal),
      codeTree: (id: string, input: CodeTreeQuery = {}, signal?: AbortSignal) => send<CodeTree>("GET", `/api/projects/${encodeURIComponent(id)}/code-tree${query(input)}`, undefined, signal),
      compileLatex: (id: string, input: CompileLatexRequest, signal?: AbortSignal) => send<LatexCompileResult>("POST", `/api/projects/${encodeURIComponent(id)}/file/latex`, input, signal),
      get: (id: string, input: ProjectFileQuery, signal?: AbortSignal) => send<ProjectFile>("GET", `/api/projects/${encodeURIComponent(id)}/file${query(input)}`, undefined, signal),
      manage: (id: string, input: FileActionRequest, signal?: AbortSignal) => send<FileActionResult>("PATCH", `/api/projects/${encodeURIComponent(id)}/file`, input, signal),
      open: (id: string, input: CheckoutFile, signal?: AbortSignal) => send<Done>("POST", `/api/projects/${encodeURIComponent(id)}/file/open`, input, signal),
      reveal: (id: string, input: CheckoutFile, signal?: AbortSignal) => send<Done>("POST", `/api/projects/${encodeURIComponent(id)}/file/reveal`, input, signal),
      workingTree: (id: string, signal?: AbortSignal) => send<WorkingTreeDiff>("GET", `/api/projects/${encodeURIComponent(id)}/working-tree`, undefined, signal),
      write: (id: string, input: WriteFileRequest, signal?: AbortSignal) => send<SavedFile>("PUT", `/api/projects/${encodeURIComponent(id)}/file`, input, signal),
    },
    git: {
      init: (id: string, signal?: AbortSignal) => send<ProjectGitStatus>("POST", `/api/projects/${encodeURIComponent(id)}/git/init`, undefined, signal),
      install: (signal?: AbortSignal) => send<GitInstalled>("POST", `/api/git/install`, undefined, signal),
      status: (id: string, signal?: AbortSignal) => send<ProjectGitStatus>("GET", `/api/projects/${encodeURIComponent(id)}/git`, undefined, signal),
    },
    github: {
      account: (signal?: AbortSignal) => send<GithubLogin>("GET", `/api/github/account`, undefined, signal),
      disable: (id: string, signal?: AbortSignal) => send<GithubReply>("POST", `/api/projects/${encodeURIComponent(id)}/github/disable`, undefined, signal),
      enable: (id: string, input: EnableGithubRequest, signal?: AbortSignal) => send<GithubReply>("POST", `/api/projects/${encodeURIComponent(id)}/github`, input, signal),
      organizations: (signal?: AbortSignal) => send<GithubOrganizationList>("GET", `/api/github/organizations`, undefined, signal),
      push: (id: string, signal?: AbortSignal) => send<GithubReply>("POST", `/api/projects/${encodeURIComponent(id)}/github/push`, undefined, signal),
      repoAccess: (input: RepoAccessQuery, signal?: AbortSignal) => send<RepoAccess>("GET", `/api/github/repo-access${query(input)}`, undefined, signal),
      repoPreview: (input: RepoPreviewQuery, signal?: AbortSignal) => send<RepoPreview>("GET", `/api/github/project-repo-preview${query(input)}`, undefined, signal),
    },
    harnesses: {
      acp: (signal?: AbortSignal) => send<AcpDefinition[]>("GET", `/api/harnesses/acp`, undefined, signal),
      acpPresets: (signal?: AbortSignal) => send<AcpPreset[]>("GET", `/api/harnesses/acp/presets`, undefined, signal),
      allowClaudeRootFullAccess: (signal?: AbortSignal) => send<Done2>("POST", `/api/harnesses/claude-code/root-full-access`, undefined, signal),
      createAcp: (input: AcpHarnessInput, signal?: AbortSignal) => send<AcpDefinition>("POST", `/api/harnesses/acp`, input, signal),
      deleteAcp: (id: string, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/harnesses/acp/${encodeURIComponent(id)}`, undefined, signal),
      list: (input: HarnessQuery = {}, signal?: AbortSignal) => send<unknown>("GET", `/api/harnesses${query(input)}`, undefined, signal),
      removeInstall: (id: string, signal?: AbortSignal) => send<null>("DELETE", `/api/harnesses/${encodeURIComponent(id)}/install`, undefined, signal),
      setupCommands: (signal?: AbortSignal) => send<SetupCommandsByAgent>("GET", `/api/harnesses/setup/commands`, undefined, signal),
      snapshot: (id: string, signal?: AbortSignal) => send<unknown>("GET", `/api/harnesses/${encodeURIComponent(id)}/snapshot`, undefined, signal),
      testAcp: (input: AcpHarnessInput, signal?: AbortSignal) => send<AcpTest>("POST", `/api/harnesses/acp/test`, input, signal),
      updateAcp: (id: string, input: AcpHarnessInput, signal?: AbortSignal) => send<AcpDefinition>("PUT", `/api/harnesses/acp/${encodeURIComponent(id)}`, input, signal),
    },
    instructions: {
      get: (signal?: AbortSignal) => send<Instructions>("GET", `/api/settings/instructions`, undefined, signal),
      save: (input: InstructionsEdit, signal?: AbortSignal) => send<Instructions>("PUT", `/api/settings/instructions`, input, signal),
    },
    latex: {
      engine: (signal?: AbortSignal) => send<LatexEngine>("GET", `/api/latex/engine`, undefined, signal),
    },
    latexTemplates: {
      delete: (input: ByName, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/latex-templates${query(input)}`, undefined, signal),
      list: (signal?: AbortSignal) => send<LatexTemplateList>("GET", `/api/latex-templates`, undefined, signal),
      upload: (input: FileUpload, signal?: AbortSignal) => send<SavedLatexTemplate>("POST", `/api/latex-templates`, input, signal),
    },
    localModels: {
      check: (id: string, signal?: AbortSignal) => send<CheckedModels>("POST", `/api/local-models/${encodeURIComponent(id)}/check`, undefined, signal),
      connect: (input: LocalModelConnect, signal?: AbortSignal) => send<ConnectedModel>("POST", `/api/local-models`, input, signal),
      discover: (input: LocalModelProbe, signal?: AbortSignal) => send<DiscoveredModels>("POST", `/api/local-models/discover`, input, signal),
      list: (signal?: AbortSignal) => send<LocalModelConnection[]>("GET", `/api/local-models`, undefined, signal),
      remove: (id: string, input: RemoveLocalModelQuery = {}, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/local-models/${encodeURIComponent(id)}${query(input)}`, undefined, signal),
    },
    opencode: {
      addProvider: (input: OpenCodeProviderAdd, signal?: AbortSignal) => send<CreatedId>("POST", `/api/opencode/providers`, input, signal),
      cancelSignIn: (attempt: string, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/opencode/sign-in/${encodeURIComponent(attempt)}`, undefined, signal),
      integrations: (signal?: AbortSignal) => send<unknown>("GET", `/api/opencode/integrations`, undefined, signal),
      providers: (signal?: AbortSignal) => send<OpenCodeProvider[]>("GET", `/api/opencode/providers`, undefined, signal),
      removeFoundProvider: (id: string, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/opencode/found-providers/${encodeURIComponent(id)}`, undefined, signal),
      removeProvider: (id: string, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/opencode/providers/${encodeURIComponent(id)}`, undefined, signal),
      replaceKey: (id: string, input: OpenCodeKey, signal?: AbortSignal) => send<Acknowledged>("PUT", `/api/opencode/providers/${encodeURIComponent(id)}/key`, input, signal),
      signIn: (input: OpenCodeSignInRequest, signal?: AbortSignal) => send<OpenCodeSignIn>("POST", `/api/opencode/sign-in`, input, signal),
      signInCode: (attempt: string, input: SignInCode, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/opencode/sign-in/${encodeURIComponent(attempt)}/code`, input, signal),
      signInStatus: (attempt: string, signal?: AbortSignal) => send<OpenCodeSignInStatus>("GET", `/api/opencode/sign-in/${encodeURIComponent(attempt)}`, undefined, signal),
    },
    operations: {
      get: (id: string, signal?: AbortSignal) => send<Operation>("GET", `/api/operations/${encodeURIComponent(id)}`, undefined, signal),
    },
    overleaf: {
      connect: (id: string, input: OverleafFileRequest, signal?: AbortSignal) => send<OverleafState>("POST", `/api/projects/${encodeURIComponent(id)}/file/overleaf`, input, signal),
      deleteSession: (signal?: AbortSignal) => send<OverleafSession>("DELETE", `/api/overleaf/session`, undefined, signal),
      deleteToken: (signal?: AbortSignal) => send<OverleafToken>("DELETE", `/api/overleaf/token`, undefined, signal),
      importSession: (input: ImportOverleafSessionRequest, signal?: AbortSignal) => send<OverleafSession>("POST", `/api/overleaf/session/import`, input, signal),
      link: (id: string, input: OverleafFileQuery, signal?: AbortSignal) => send<OverleafState>("GET", `/api/projects/${encodeURIComponent(id)}/file/overleaf${query(input)}`, undefined, signal),
      setSession: (input: OverleafSessionRequest, signal?: AbortSignal) => send<OverleafSession>("POST", `/api/overleaf/session`, input, signal),
      setToken: (input: OverleafTokenRequest, signal?: AbortSignal) => send<OverleafToken>("POST", `/api/overleaf/token`, input, signal),
      settings: (signal?: AbortSignal) => send<OverleafSettings>("GET", `/api/overleaf/settings`, undefined, signal),
      startLive: (id: string, input: OverleafFileRequest, signal?: AbortSignal) => send<OverleafLive>("POST", `/api/projects/${encodeURIComponent(id)}/file/overleaf/live`, input, signal),
      status: (id: string, input: OverleafFileQuery, signal?: AbortSignal) => send<OverleafRemote>("GET", `/api/projects/${encodeURIComponent(id)}/file/overleaf/status${query(input)}`, undefined, signal),
      stopLive: (id: string, input: OverleafFileQuery, signal?: AbortSignal) => send<OverleafLive>("DELETE", `/api/projects/${encodeURIComponent(id)}/file/overleaf/live${query(input)}`, undefined, signal),
      sync: (id: string, input: OverleafFileRequest, signal?: AbortSignal) => send<OverleafSyncResult>("POST", `/api/projects/${encodeURIComponent(id)}/file/overleaf/sync`, input, signal),
      unlink: (id: string, input: OverleafFileQuery, signal?: AbortSignal) => send<OverleafState>("DELETE", `/api/projects/${encodeURIComponent(id)}/file/overleaf${query(input)}`, undefined, signal),
    },
    papers: {
      resolve: (input: PaperResolveQuery, signal?: AbortSignal) => send<ResolvedPaperReply>("GET", `/api/papers/resolve${query(input)}`, undefined, signal),
      search: (input: PaperSearchQuery, signal?: AbortSignal) => send<PaperHits>("GET", `/api/papers/search${query(input)}`, undefined, signal),
    },
    projectPath: {
      pick: (signal?: AbortSignal) => send<PickedFolder>("POST", `/api/project-path/pick`, undefined, signal),
      status: (input: PathStatusQuery = {}, signal?: AbortSignal) => send<ProjectPathStatus>("GET", `/api/project-path/status${query(input)}`, undefined, signal),
    },
    projectSettings: {
      get: (id: string, signal?: AbortSignal) => send<ProjectSettings>("GET", `/api/projects/${encodeURIComponent(id)}/settings`, undefined, signal),
      update: (id: string, input: ProjectSettingsEdit, signal?: AbortSignal) => send<ProjectSettings>("PATCH", `/api/projects/${encodeURIComponent(id)}/settings`, input, signal),
    },
    projects: {
      activity: (signal?: AbortSignal) => send<ProjectActivityList>("GET", `/api/projects/activity`, undefined, signal),
      create: (input: NewProject, signal?: AbortSignal) => send<CreatedProject>("POST", `/api/projects`, input, signal),
      delete: (id: string, input: DeleteProjectQuery = {}, signal?: AbortSignal) => send<DeletedProject>("DELETE", `/api/projects/${encodeURIComponent(id)}${query(input)}`, undefined, signal),
      get: (id: string, signal?: AbortSignal) => send<ProjectReply>("GET", `/api/projects/${encodeURIComponent(id)}`, undefined, signal),
      list: (signal?: AbortSignal) => send<ProjectList>("GET", `/api/projects`, undefined, signal),
      open: (id: string, signal?: AbortSignal) => send<ProjectReply>("POST", `/api/projects/${encodeURIComponent(id)}/open`, undefined, signal),
      scratch: (signal?: AbortSignal) => send<ProjectReply>("POST", `/api/projects/scratch`, undefined, signal),
      update: (id: string, input: ProjectEdit, signal?: AbortSignal) => send<ProjectReply>("PATCH", `/api/projects/${encodeURIComponent(id)}`, input, signal),
    },
    remote: {
      addHost: (input: AddRemoteHostReq, signal?: AbortSignal) => send<AddedHost>("POST", `/api/remote/hosts`, input, signal),
      disconnect: (id: string, signal?: AbortSignal) => send<RemoteSessionInfo>("POST", `/api/remote/sessions/${encodeURIComponent(id)}/disconnect`, undefined, signal),
      hosts: (signal?: AbortSignal) => send<RemoteHosts>("GET", `/api/remote/hosts`, undefined, signal),
      reconnect: (id: string, signal?: AbortSignal) => send<RemoteSessionInfo>("POST", `/api/remote/sessions/${encodeURIComponent(id)}/reconnect`, undefined, signal),
      removeHost: (host: string, signal?: AbortSignal) => send<OkReply>("DELETE", `/api/remote/hosts/${encodeURIComponent(host)}`, undefined, signal),
      session: (id: string, signal?: AbortSignal) => send<RemoteSessionInfo>("GET", `/api/remote/sessions/${encodeURIComponent(id)}`, undefined, signal),
      sessions: (signal?: AbortSignal) => send<RemoteSessions>("GET", `/api/remote/sessions`, undefined, signal),
      update: (id: string, signal?: AbortSignal) => send<RemoteSessionInfo>("POST", `/api/remote/sessions/${encodeURIComponent(id)}/update`, undefined, signal),
      updateHost: (host: string, input: AddSshHostReq, signal?: AbortSignal) => send<UpdatedHost>("PUT", `/api/remote/hosts/${encodeURIComponent(host)}`, input, signal),
    },
    runs: {
      abandon: (id: string, signal?: AbortSignal) => send<ApiRun>("POST", `/api/runs/${encodeURIComponent(id)}/abandon`, undefined, signal),
      cleanup: (id: string, signal?: AbortSignal) => send<unknown>("POST", `/api/runs/${encodeURIComponent(id)}/cleanup`, undefined, signal),
      diff: (id: string, signal?: AbortSignal) => send<DiffPayload>("GET", `/api/runs/${encodeURIComponent(id)}/diff`, undefined, signal),
      get: (id: string, signal?: AbortSignal) => send<RunReply>("GET", `/api/runs/${encodeURIComponent(id)}`, undefined, signal),
      instances: (signal?: AbortSignal) => send<InstanceList>("GET", `/api/instances`, undefined, signal),
      list: (input: RunFilter = {}, signal?: AbortSignal) => send<StoredRunList>("GET", `/api/runs${query(input)}`, undefined, signal),
      listProject: (id: string, input: ProjectRunsQuery = {}, signal?: AbortSignal) => send<ProjectRunList>("GET", `/api/projects/${encodeURIComponent(id)}/runs${query(input)}`, undefined, signal),
      log: (id: string, input: RunLogQuery, signal?: AbortSignal) => send<unknown>("GET", `/api/runs/${encodeURIComponent(id)}/log${query(input)}`, undefined, signal),
      logs: (id: string, input: RunLogsQuery = {}, signal?: AbortSignal) => send<LogChunk>("GET", `/api/runs/${encodeURIComponent(id)}/logs${query(input)}`, undefined, signal),
      look: (id: string, signal?: AbortSignal) => send<unknown>("POST", `/api/runs/${encodeURIComponent(id)}/look`, undefined, signal),
      tensorboard: (id: string, signal?: AbortSignal) => send<TensorboardDir>("GET", `/api/runs/${encodeURIComponent(id)}/tensorboard`, undefined, signal),
    },
    settings: {
      bugReports: (signal?: AbortSignal) => send<BugReportSettings>("GET", `/api/settings/bug-reports`, undefined, signal),
      dataDir: (signal?: AbortSignal) => send<DataDirSettings>("GET", `/api/settings/data-dir`, undefined, signal),
      deleteEnv: (key: string, input: EnvQuery = {}, signal?: AbortSignal) => send<EnvSettings>("DELETE", `/api/settings/env/${encodeURIComponent(key)}${query(input)}`, undefined, signal),
      env: (input: EnvQuery = {}, signal?: AbortSignal) => send<EnvSettings>("GET", `/api/settings/env${query(input)}`, undefined, signal),
      git: (signal?: AbortSignal) => send<GitSettings>("GET", `/api/settings/git`, undefined, signal),
      litSources: (signal?: AbortSignal) => send<LitSourcesSettings>("GET", `/api/settings/lit-sources`, undefined, signal),
      moveDataDir: (input: DataDirReq, signal?: AbortSignal) => send<Started>("POST", `/api/settings/data-dir/move`, input, signal),
      network: (signal?: AbortSignal) => send<PublicNetwork>("GET", `/api/settings/network`, undefined, signal),
      profile: (signal?: AbortSignal) => send<ResearchProfile>("GET", `/api/settings/profile`, undefined, signal),
      projects: (signal?: AbortSignal) => send<ProjectDefaultsSettings>("GET", `/api/settings/projects`, undefined, signal),
      runEngine: (signal?: AbortSignal) => send<RunEngineSettings>("GET", `/api/settings/run-engine`, undefined, signal),
      setBugReports: (input: BugReportSettings, signal?: AbortSignal) => send<BugReportSettings>("POST", `/api/settings/bug-reports`, input, signal),
      setDataDir: (input: DataDirReq, signal?: AbortSignal) => send<DataDirSettings>("POST", `/api/settings/data-dir`, input, signal),
      setEnv: (input: SetEnvVarReq, signal?: AbortSignal) => send<EnvSettings>("POST", `/api/settings/env`, input, signal),
      setGit: (input: SetGitSettingsReq, signal?: AbortSignal) => send<GitSettings>("POST", `/api/settings/git`, input, signal),
      setLitSources: (input: LitSourcesSettings, signal?: AbortSignal) => send<LitSourcesSettings>("POST", `/api/settings/lit-sources`, input, signal),
      setProfile: (input: SetProfileReq, signal?: AbortSignal) => send<ResearchProfile>("POST", `/api/settings/profile`, input, signal),
      setProjects: (input: SetProjectDefaultsReq, signal?: AbortSignal) => send<ProjectDefaultsSettings>("POST", `/api/settings/projects`, input, signal),
      setRunEngine: (signal?: AbortSignal) => send<RunEngineSettings>("POST", `/api/settings/run-engine`, undefined, signal),
      setTelemetry: (input: SetTelemetryReq, signal?: AbortSignal) => send<TelemetrySettings>("POST", `/api/settings/telemetry`, input, signal),
      setUiState: (input: SetUiStateReq, signal?: AbortSignal) => send<UiState>("POST", `/api/settings/ui-state`, input, signal),
      telemetry: (signal?: AbortSignal) => send<TelemetrySettings>("GET", `/api/settings/telemetry`, undefined, signal),
      uiState: (signal?: AbortSignal) => send<UiState>("GET", `/api/settings/ui-state`, undefined, signal),
      validateDataDir: (input: DataDirReq, signal?: AbortSignal) => send<DataDirValidation>("POST", `/api/settings/data-dir/validate`, input, signal),
    },
    sharing: {
      get: (slug: string, signal?: AbortSignal) => send<SharedProjectReply>("GET", `/api/shared-projects/${encodeURIComponent(slug)}`, undefined, signal),
      link: (id: string, signal?: AbortSignal) => send<ProjectLink>("GET", `/api/projects/${encodeURIComponent(id)}/publish`, undefined, signal),
    },
    skills: {
      get: (name: string, input: SkillsQuery = {}, signal?: AbortSignal) => send<SkillContent>("GET", `/api/skills/${encodeURIComponent(name)}${query(input)}`, undefined, signal),
      list: (input: SkillsQuery = {}, signal?: AbortSignal) => send<SkillList>("GET", `/api/skills${query(input)}`, undefined, signal),
    },
    starterPrompts: {
      get: (id: string, input: StarterPromptsQuery = {}, signal?: AbortSignal) => send<ProjectStarterPrompts>("GET", `/api/projects/${encodeURIComponent(id)}/starter-prompts${query(input)}`, undefined, signal),
      prewarm: (input: PrewarmRequest, signal?: AbortSignal) => send<Prewarmed>("POST", `/api/projects/starter-prompts/prewarm`, input, signal),
    },
    swarms: {
      answerQuestion: (id: string, questionId: string, input: AnswerQuestionBody, signal?: AbortSignal) => send<SwarmQuestionReply>("POST", `/api/swarms/${encodeURIComponent(id)}/questions/${encodeURIComponent(questionId)}/answer`, input, signal),
      checkin: (id: string, input: CheckinControlBody, signal?: AbortSignal) => send<unknown>("POST", `/api/swarms/${encodeURIComponent(id)}/checkin`, input, signal),
      control: (id: string, input: ControlSwarmBody, signal?: AbortSignal) => send<unknown>("POST", `/api/swarms/${encodeURIComponent(id)}/control`, input, signal),
      create: (id: string, input: CreateSwarmBody, signal?: AbortSignal) => send<unknown>("POST", `/api/projects/${encodeURIComponent(id)}/swarms`, input, signal),
      get: (id: string, signal?: AbortSignal) => send<unknown>("GET", `/api/swarms/${encodeURIComponent(id)}`, undefined, signal),
      list: (id: string, signal?: AbortSignal) => send<SwarmList>("GET", `/api/projects/${encodeURIComponent(id)}/swarms`, undefined, signal),
      markRead: (id: string, input: MarkReadBody, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/swarms/${encodeURIComponent(id)}/read`, input, signal),
      post: (id: string, input: CreatePostBody, signal?: AbortSignal) => send<SwarmPostReply>("POST", `/api/swarms/${encodeURIComponent(id)}/posts`, input, signal),
      switchMemberAgent: (id: string, memberId: string, input: SwitchMemberAgentBody, signal?: AbortSignal) => send<unknown>("POST", `/api/swarms/${encodeURIComponent(id)}/members/${encodeURIComponent(memberId)}/agent`, input, signal),
    },
    terminals: {
      close: (id: string, terminalId: string, signal?: AbortSignal) => send<Done>("DELETE", `/api/projects/${encodeURIComponent(id)}/terminals/${encodeURIComponent(terminalId)}`, undefined, signal),
    },
    tools: {
      answer: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/answer`, input, signal),
      cancel: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/cancel`, input, signal),
      chats: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/chats`, input, signal),
      delegate: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/delegate`, input, signal),
      models: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/models`, input, signal),
      propose_instructions: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/propose_instructions`, input, signal),
      propose_swarm: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/propose_swarm`, input, signal),
      read: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/read`, input, signal),
      request_env: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/request_env`, input, signal),
      send: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/send`, input, signal),
      status: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/status`, input, signal),
      subscribe: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/subscribe`, input, signal),
      swarm_ask: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_ask`, input, signal),
      swarm_post: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_post`, input, signal),
      swarm_question_dedupe: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_question_dedupe`, input, signal),
      swarm_question_dismiss: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_question_dismiss`, input, signal),
      swarm_questions: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_questions`, input, signal),
      swarm_read: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_read`, input, signal),
      swarm_reply: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_reply`, input, signal),
      swarm_status: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_status`, input, signal),
      swarm_steer: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_steer`, input, signal),
      swarm_swap_model: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_swap_model`, input, signal),
      swarm_triage_question: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_triage_question`, input, signal),
      swarm_who: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/swarm_who`, input, signal),
      unsubscribe: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/unsubscribe`, input, signal),
      wait: (id: string, input: unknown, signal?: AbortSignal) => send<string>("POST", `/api/chat/sessions/${encodeURIComponent(id)}/tools/wait`, input, signal),
    },
    trackio: {
      metrics: (input: TrackioMetricsRequest, signal?: AbortSignal) => send<TrackioAnswer>("POST", `/api/trackio/metrics`, input, signal),
      preflight: (signal?: AbortSignal) => send<TrackioPreflight>("POST", `/api/settings/trackio/preflight`, undefined, signal),
      projectRuns: (id: string, signal?: AbortSignal) => send<TrackioRuns>("GET", `/api/trackio/projects/${encodeURIComponent(id)}/runs`, undefined, signal),
      runMetrics: (id: string, run: string, signal?: AbortSignal) => send<TrackioRunMetrics>("GET", `/api/trackio/projects/${encodeURIComponent(id)}/runs/${encodeURIComponent(run)}/metrics`, undefined, signal),
    },
    usage: {
      clearLimit: (input: ClearLimitRequest, signal?: AbortSignal) => send<Acknowledged>("POST", `/api/usage/limit/clear`, input, signal),
      get: (input: UsageQuery = {}, signal?: AbortSignal) => send<UsageReport>("GET", `/api/usage${query(input)}`, undefined, signal),
      recordAntigravityInvocation: (input: AntigravityInvocation, signal?: AbortSignal) => send<Done2>("POST", `/api/usage/antigravity-invocations`, input, signal),
      refresh: (input: UsageQuery = {}, signal?: AbortSignal) => send<UsageReport>("POST", `/api/usage/refresh${query(input)}`, undefined, signal),
      reset: (input: ResetRequest, signal?: AbortSignal) => send<UsageReset>("POST", `/api/usage/reset`, input, signal),
    },
    userSkills: {
      delete: (input: ByName, signal?: AbortSignal) => send<Acknowledged>("DELETE", `/api/user-skills${query(input)}`, undefined, signal),
      get: (name: string, signal?: AbortSignal) => send<SkillContent>("GET", `/api/user-skills/${encodeURIComponent(name)}`, undefined, signal),
      list: (signal?: AbortSignal) => send<UserSkillList>("GET", `/api/user-skills`, undefined, signal),
      update: (name: string, input: SkillMarkdown, signal?: AbortSignal) => send<SavedUserSkill>("PUT", `/api/user-skills/${encodeURIComponent(name)}`, input, signal),
      upload: (input: FileUpload, signal?: AbortSignal) => send<SavedUserSkill>("POST", `/api/user-skills`, input, signal),
    },
    workspace: {
      get: (id: string, signal?: AbortSignal) => send<WorkspaceState | null>("GET", `/api/projects/${encodeURIComponent(id)}/ui-state`, undefined, signal),
      save: (id: string, input: WorkspaceStateInput, signal?: AbortSignal) => send<WorkspaceState>("POST", `/api/projects/${encodeURIComponent(id)}/ui-state`, input, signal),
    },
  };
}
