export interface AccountFailure {
  kind: string;
  apiUrl: string;
  status: number | null;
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

export interface Announcement {
  id: string;
  message: string;
  link?: AnnouncementLink | null;
  until?: Day | null;
}

export interface AnnouncementLink {
  label: string;
  url: string;
}

export interface AnnouncementReply {
  announcement: Announcement | null;
}

export interface BugReportSettings {
  linear: boolean;
}

export interface BuildNotes {
  base: string;
  commits: string[];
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

export interface ContainerCheck {
  reference: string;
  ready: boolean;
  error: string | null;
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
  error?: string | null;
  treeBytes?: number | null;
  freeBytes?: number | null;
  sameFilesystem?: boolean | null;
}

export type Day = string;

export interface DeletedProject {
  ok: boolean;
  artifactsError?: string | null;
}

export interface DemoSelection {
  profile: string | null;
  harness: string;
  model: string | null;
  permissionMode: string | null;
  reasoningLevel: string | null;
}

export interface EnvSettings {
  vars: EnvVar[];
  projectVars?: EnvVar[] | null;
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

export interface FeaturedModel {
  model: string;
}

export interface FieldErrors {
  error: string;
  fields: Record<string, string[]>;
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

export interface GitSettings {
  gitVersion: string | null;
  userName: string | null;
  userEmail: string | null;
  ghInstalled: boolean;
  githubAuthenticated: boolean;
}

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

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
  error?: string | null;
}

export interface K8sSettings {
  configured: boolean;
  contexts: string[];
  currentContext: string | null;
  context: string | null;
  namespace: string;
  preflight: K8sPreflight;
}

export interface LitSourcesSettings {
  alphaxiv: boolean;
  openalex: boolean;
  biorxiv: boolean;
  pubmed: boolean;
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

export interface LocaleReply {
  locale: string;
}

export interface Message {
  error: string;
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
  until?: string | null;
  message?: string | null;
  colors: NudgeColors;
}

export interface NudgeColors {
  from: string;
  to: string;
  icon?: string | null;
}

export type NudgeKind = "new" | "trial";

export interface OkReply {
  ok: boolean;
}

export interface OnboardingCompleted {
  project: Project;
  selection: DemoSelection;
}

export type OpenResearchAccount =
  | { loggedIn: boolean; apiUrl: string | null; user: CurrentUser | null; }
  | { failure: AccountFailure; };

export interface OpenResearchSettings {
  loggedIn: boolean;
  apiUrl: string | null;
  orgs: string[];
  organizations: Org[] | null;
  sshKeyStatus: string;
  sshKeyPath?: string | null;
  sshKeyToAdd?: SshKeyToAdd | null;
  error: string | null;
}

export interface Org {
  id: string;
  name: string;
  createdBy: string;
}

export interface PageUnavailable {
  error: string;
  host: string | null;
  since: number;
  contact: string;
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
  proposal?: string | null;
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

export interface ProjectDefaultsSettings {
  githubForNewProjects: boolean;
  githubDefaultPromptSeen: boolean;
  ghInstalled: boolean;
  githubAuthenticated: boolean;
}

export type ProjectIcon =
  | AgentIcon
  | { color?: AgentIconColor; file: string; };

export interface ProjectList {
  projects: Project[];
}

export interface ProjectReply {
  project: Project;
}

export interface PublicNetwork {
  ip: string;
  isDatacenter: boolean | null;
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
  hosts: unknown[];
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

export interface ResearchProfile {
  researchAreas: string[];
  otherArea: string | null;
  background: string | null;
  papers: ProfilePaper[];
}

export type RunBannerLevel = "line" | "strip";

export interface RunEngineSettings {
  enabled: boolean;
  forcedBy: string | null;
}

export interface SavedModalToken {
  tokenConfigured: boolean;
  tokenSource: string;
  processEnv: boolean;
  maskedTokenId: string;
  maskedTokenSecret: string;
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
  hosts: unknown[];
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

export interface SshKeyToAdd {
  path: string;
  fingerprint: string | null;
}

export interface SshMasterStatus {
  running: boolean;
}

export interface SshSettings {
  hosts: unknown[];
  defaultHost: string | null;
}

export interface Started {
  started: boolean;
}

export interface StoredAgentSelection {
  profile: string | null;
  harness: string;
  model: string | null;
  serviceTier: string | null;
  permissionMode: string | null;
  reasoningLevel: string | null;
}

export interface SystemMetrics {
  cpuPercent: number;
  cpuCores: number;
  cpuBrand?: string | null;
  perCoreCpu?: number[] | null;
  loadAvg: number[] | null;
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
  processes: ProcessSample[];
  sampledAt: number;
}

export interface TelemetrySettings {
  enabled: boolean;
  preferenceEnabled: boolean;
  locked: boolean;
  reason: string | null;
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
  | { event: "overleaf.live"; data: { key: string; status: unknown; }; }
  | { event: "update.status"; data: unknown; }
  | { event: "project.updated"; data: { project: unknown; }; }
  | { event: "files.updated"; data: { projectId: string; }; }
  | { event: "experiment.updated"; data: { experiment: unknown; }; }
  | { event: "run.updated"; data: { run: unknown; }; }
  | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string | null; }; }
  | { event: "run.monitor"; data: unknown; }
  | { event: "host.updated"; data: unknown; };

export interface UiState {
  onboardingCompleted: boolean;
  tourCompleted: boolean;
  preferredAgent: StoredAgentSelection | null;
  workspace: unknown;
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
  channel: string;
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

export interface UpdatedHost {
  host: string;
  changed: boolean;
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

export interface AddRemoteHostReq {
  command: string;
  keepMatched: boolean;
}

export interface AddSshHostReq {
  command: string;
}

export interface AlphaXivPapersQuery {
  folder?: string | null;
  cursor?: string | null;
  search?: string | null;
}

export interface ChatSearchQuery {
  q: string;
  scope: SearchScope;
  sessionId?: string | null;
  projectId?: string | null;
  limit?: number | null;
  cursor?: string | null;
}

export interface CompleteOnboardingReq {
  profile?: string | null;
  harness: string;
  model?: string | null;
  permissionMode?: string | null;
  reasoningLevel?: string | null;
  researchAreas?: string[];
  otherArea?: string | null;
  background?: string | null;
  papers?: ProfilePaperInput[];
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

export interface EnvQuery {
  projectId?: string | null;
}

export interface GpusQuery {
  backend: string;
}

export interface InstallCliReq {
  force?: boolean;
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

export type ProfilePaperInput = { paperId: string; title?: string | null; };

export type ProjectCreationMode = "blank" | "folder" | "paper";

export interface ProjectEdit {
  name?: string | null;
  runCommand?: string | null;
  icon?: ProjectIcon | null;
}

export interface RayPreflightReq {
  address?: string | null;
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
  workspace?: unknown;
  nestedDelegation?: boolean | null;
  opencodeFreeModels?: boolean | null;
  opencodeReviewModel?: string | null;
  favoriteModels?: string[] | null;
  hiddenModels?: string[] | null;
  hiddenAgents?: string[] | null;
  modelSectionOrder?: string[] | null;
  collapsedModelSections?: string[] | null;
  modelSightings?: unknown;
  runBanner?: string | null;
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

export interface StoredAgentSelectionReq {
  profile?: string | null;
  harness: string;
  model?: string | null;
  serviceTier?: string | null;
  permissionMode?: string | null;
  reasoningLevel?: string | null;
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

export interface VercelScopesReq {
  token?: string | null;
  teamId?: string | null;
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
    compute: {
      addSshHost: (input: AddSshHostReq, signal?: AbortSignal) => send<AddedHost>("POST", `/api/settings/ssh/hosts`, input, signal),
      configure: (backend: string, input: unknown, signal?: AbortSignal) => send<unknown>("POST", `/api/compute/configure/${encodeURIComponent(backend)}`, input, signal),
      gpus: (input: GpusQuery, signal?: AbortSignal) => send<ComputeGpus>("GET", `/api/compute/gpus${query(input)}`, undefined, signal),
      hf: (signal?: AbortSignal) => send<HfSettings>("GET", `/api/settings/hf`, undefined, signal),
      k8s: (signal?: AbortSignal) => send<K8sSettings>("GET", `/api/settings/k8s`, undefined, signal),
      local: (signal?: AbortSignal) => send<LocalHardware>("GET", `/api/settings/local`, undefined, signal),
      modal: (signal?: AbortSignal) => send<ModalSettings>("GET", `/api/settings/modal`, undefined, signal),
      ray: (signal?: AbortSignal) => send<RaySettings>("GET", `/api/settings/ray`, undefined, signal),
      rayPreflight: (input: RayPreflightReq, signal?: AbortSignal) => send<RayPreflight>("POST", `/api/settings/ray/preflight`, input, signal),
      removeSshHost: (host: string, signal?: AbortSignal) => send<OkReply>("DELETE", `/api/settings/ssh/hosts/${encodeURIComponent(host)}`, undefined, signal),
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
  };
}
