export type AbsoluteFileQuery = { path: string };

export type AccountFailure = { kind: AccountFailureKind; apiUrl: string; status?: number | null };

export type AccountFailureKind = "offline" | "server";

export type Acknowledged = { ok: boolean };

export type AcpAgentInfo = { name?: string; title?: string | null; version?: string };

export type AcpDefinition = { id: `acp:${string}`; name: string; executable: string; arguments?: string[] };

export type AcpHarnessInput = { name: string; executable: string; arguments?: string[] };

export type ActiveRuns = { count: number; runs?: unknown[] };

export type AddProvider = { provider: string; apiKey: string; name: string; icon?: unknown };

export type AddProviderFromEnvReq = { provider: string; envKey: string; projectId?: string | null; name: string; icon?: unknown };

export type AddRemoteHostReq = { command: string; keepMatched: boolean };

export type AddSshHostReq = { command: string };

export type AfterQuit = "continues" | "needsApp";

export type AgentIcon = { color?: AgentIconColor } & { brand: true } | { color?: AgentIconColor } & { glyph: string } | { color?: AgentIconColor } & { emoji: string } | { color?: AgentIconColor } & { image: IconImage };

export type AgentIconColor = "gray" | "red" | "orange" | "amber" | "green" | "teal" | "blue" | "indigo" | "purple" | "pink";

export type AgentKeyPath = { key: string };

export type AgentLabel = { name?: string; icon?: AgentIcon; logo?: string };

export type AgentProfile = { id: string; name: string; icon?: AgentIcon; logo?: string };

export type AgentSpend = { harness: HarnessId; currency: string; dayMicros: number[]; unpriced: number };

export type AgentStatus = { running: boolean; port?: number | null; projectId?: string | null; sessionId?: string | null; model?: string | null };

export type AgentStatusReply = { running: boolean; agents: AgentStatus[] };

export type Allocation = { gpus: number | null; model: string | null; memoryBytes: number | null; runs: Record<string, number>; others: number | null };

export type AlphaXivFolders = { id: string; name: string; parentId: string | null; paperCount: number }[];

export type AlphaXivPage = { papers: { paperGroupId: string; title: string; authors: string[]; authorCount: number; url: string }[]; nextCursor: string | null };

export type AlphaXivPapersQuery = { folder?: string | null; cursor?: string | null; search?: string | null };

export type Announcement = { id: string; message: string; link?: Link | null; until?: string | null };

export type AnnouncementView = { announcement?: Announcement | null };

export type AnswerQuestionBody = { answers?: string[]; note?: string | null };

export type AnsweredQuestion = { question: StoredSwarmQuestion };

export type AntigravityInvocation = { payload: unknown; executionId?: string | null };

export type ApiError = { error: string };

export type ApiRun = { id: string; experimentId: string; status: RunStatus; commitSha?: string | null; resultMarkdown?: string | null; updatedAt: number; startedAt?: number | null; exitCode?: number | null; contact?: Contact | null; cancelling: boolean; cancelError?: string | null; cancelUnconfirmed?: number[] | null; waitingReason?: string | null; host?: string | null; cancelReason?: string | null; createdAt: number; endedAt?: number | null; logError?: string | null; projectId: string; backend?: Record<string, unknown> | null; command?: string | null; lostReason?: string | null; noticeError?: string | null; chatSessionId?: string | null; logCollection?: string | null; logCollectionError?: string | null; monitor?: unknown; outcome?: RunOutcome | null };

export type AppWindowBusy = { busy: boolean };

export type ArchiveExperimentRequest = { direction: string; archived: boolean };

export type ArchivedExperiments = { ids: string[] };

export type ArtifactEntry = { name: string; path: string; isDir: boolean; size: number; modifiedAt: number; presentation?: FilePresentation | null; children?: ArtifactEntry[] };

export type ArtifactPathQuery = { path: string };

export type ArtifactRevealReq = { path: string };

export type ArtifactsListing = { dir: string; entries: ArtifactEntry[]; truncated: boolean };

export type AttachmentRef = { fileName: string; displayName?: string | null };

export type BackendPath = { backend: string };

export type BackendSpend = { backend: string; currency: string; dayMicros: number[]; unpriced: number };

export type BackgroundTaskPath = { id: string; task: string };

export type BugReportSettings = { linear: boolean };

export type BuildNotes = { base: string; commits: string[] };

export type BuiltinHarness = "claude-code" | "codex" | "opencode" | "cursor" | "antigravity";

export type CancelChatProjectMoveQ = { requestedAt?: number | null };

export type CancelRunReq = { reason?: string | null };

export type CancelledRun = { ok: boolean; alreadyTerminal: boolean } | { ok: boolean; run: ApiRun };

export type ChangedFile = { path: string; status: ChangedStatus; oldPath?: string | null };

export type ChangedStatus = "added" | "modified" | "deleted" | "renamed" | "untracked";

export type Changes = { features: number; fixes: number; other: number };

export type ChatActiveRun = { sessionId: string; run: ApiRun; experimentName: string | null };

export type ChatBackground = { count: number; since: number; tasks?: { id: string; name: string; chat?: boolean }[] };

export type ChatCompute = { runs: number; costMicros: number; currency: string; running: boolean; unpriced: number };

export type ChatLitSources = { disabledLitSources?: string[] | null };

export type ChatMessages = { messages: WireMessage[]; queued: QueuedMessage[]; activeLeafId?: string | null };

export type ChatProjectMove = { project: ProjectView; pending: false } | { pending: true };

export type ChatProjectReq = { name: string; path: string; project?: string | null; scratch?: boolean | null; proposal?: string | null };

export type ChatSession = { id: string; projectId: string; pendingProject: PendingProject | null; harness: HarnessId; profile: string | null; harnessName: string | null; harnessOptions: HarnessOptions | null; nativeConfiguration?: unknown; nativeModels: HarnessModel[] | null; title: string | null; titleSource: string | null; suggestedProjectName: string | null; model: string | null; serviceTier: string | null; permissionMode: string | null; planMode: boolean; reasoningLevel: string | null; archived: boolean; createdAt: number; updatedAt: number; busy: boolean; paused?: boolean; contextUsage?: ContextUsage | null; activeLeafId: string | null; sideParentSessionId: string | null; delegate: DelegateLink | null; swarmId: string | null; goal: string | null; limitTimerStopped: boolean | null; researching?: boolean | null };

export type ChatSessionDetail = { session: ChatSession; reportedModel?: string | null };

export type ChatSessionList = { sessions: SidebarSession[]; next: SidebarCursor | null; total: number; totals: SidebarTotals } | { sessions: SidebarSession[] };

export type ChatShownRun = { sessionId: string; run: ApiRun; experimentName: string | null; experimentSlug: string; runNo: number; runCount: number; watch: ChatWatchSummary | null };

export type ChatShownRunList = { runs: ChatShownRun[]; failedSessions: string[] };

export type ChatShownRunsQuery = { includeFailures?: boolean };

export type ChatSpend = { agent: Cost[]; compute: ChatCompute | null };

export type ChatWatchSummary = { lookId: string; at: number; runIds: string[]; keys: Record<string, string>; summary: SummaryTemplate | null };

export type CheckedModels = { models: string[] };

export type CheckinControlBody = { action: string; intervalMs?: number | null };

export type CitedMessage = { projectId?: string | null; sessionId: string; messageId: string; harness?: HarnessId | null; preview: string };

export type CitedPath = { cited: string };

export type CleanupAck = "accepted" | "nothing_lingering";

export type ClearLimitRequest = { model?: string | null; harness: string; profile?: string | null };

export type ClientFrame = { type: "hello" } | { id: number; machine: string; type: "subscribe" } | { id: number; method: string; path: string; headers: Record<string, string>; body?: string | null; keep?: boolean; upload?: string | null; type: "request" } | { id: number; type: "unsubscribe" };

export type CodeTree = { root: "worktree" | "clone" | "branch"; path?: string | null; branch?: string | null; entries: string[]; truncated: boolean };

export type CodeTreeQuery = { ref?: string | null; sessionId?: string | null };

export type Commit = { sha: string; subject: string; committedAt: number };

export type CommitList = { commits: Commit[] };

export type CommitPath = { id: string; sha: string };

export type CompileLatexReq = { path: string; sessionId?: string | null };

export type CompleteOnboardingReq = { profile?: string | null; harness: string; model?: string | null; permissionMode?: string | null; reasoningLevel?: string | null; researchAreas?: string[]; otherArea?: string | null; background?: string | null; papers?: ProfilePaper[] };

export type ComputeActionPath = { action: string };

export type ComputeArgs = { backend?: string | null; host?: string | null; container?: string | null; noContainer?: boolean; address?: string | null; callerPythonOverrides?: Record<string, string> | null; prompt?: PromptEndpoint | null };

export type ComputeCheck = { ready: boolean; error?: string };

export type ComputeDefault = { backend: ComputeTargetId; flavor?: string | null };

export type ComputeSettings = { defaultBackend: ComputeTargetId; defaultFlavor?: string | null; configuredDefaultBackend?: ComputeTargetId | null; configuredDefaultFlavor?: string | null; targets: ComputeTarget[]; projectDefault?: ComputeDefault | null; projectSlurm?: SlurmDefaults; projectK8sNamespace?: string | null; project?: ProjectRef };

export type ComputeSettingsQuery = { projectId?: string | null };

export type ComputeTarget = { id: ComputeTargetId; configured: boolean; fromEnvironmentTab?: boolean | null; unverified?: boolean | null; signedIn?: boolean | null; summary: string; enabled: boolean; disabledReason?: string | null };

export type ComputeTargetId = "local" | "tinker" | "hf" | "modal" | "k8s" | "ssh" | "slurm" | "ray" | "vercel" | "kaggle" | "openresearch";

export type ComputeUsage = { sampledAt: number; targets: UsageTarget[]; runs: UsageRun[] };

export type ConfiguredBackend = { clearedSavedCredentials?: boolean } & SshSettings | { clearedSavedCredentials?: boolean } & SlurmSettings | { clearedSavedCredentials?: boolean } & RaySettings | { clearedSavedCredentials?: boolean } & K8sSettings | { clearedSavedCredentials?: boolean } & HfSettings | { clearedSavedCredentials?: boolean } & ModalSettings | { clearedSavedCredentials?: boolean } & SavedModalToken | { clearedSavedCredentials?: boolean } & TinkerSettings | { clearedSavedCredentials?: boolean } & { error: string };

export type Connect = { name: string; icon?: unknown; baseUrl: string; apiKey?: string; model: string; contextWindow: number; outputLimit?: number | null };

export type ConnectedModel = { model: string; created: boolean };

export type ConnectionView = { id: string; name: string; baseUrl: string; models: Record<string, number>; hasApiKey: boolean; icon: AgentIcon | null; logo?: string | null };

export type Contact = { type: "live" } | { since: number; cause: string; type: "unreachable" } | { since: number; cause: string; type: "needs_auth" } | { since: number; detail: string; type: "unreconciled" } | { since: number; count: number; type: "stopping" };

export type ContainerCheck = { reference: string; ready: boolean; error: string | null };

export type ContextUsage = { usedTokens: number; contextWindow?: number | null; compactAt?: number | null; cacheTtlSecs?: number | null; cacheWarmedAt?: number | null };

export type ControlSwarmBody = { action: string; reason?: string | null; extendMs?: number | null; clearTimeLimit?: boolean; spendLimitUsd?: number | null; clearSpendLimit?: boolean; computeSpendLimitUsd?: number | null; clearComputeSpendLimit?: boolean };

export type Cost = { micros: number; currency: string };

export type CreateAgentProfileReq = { harness: string; name: string; icon?: unknown };

export type CreateChatSessionReq = { profile?: string | null; projectId: string; harness?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean; reasoningLevel?: string | null; disabledLitSources?: string[] | null };

export type CreateExperimentReq = { title: string; description?: string | null; parent?: string | null; baseline?: boolean; runCommand?: string | null };

export type CreatePostBody = { body: string; replyTo?: number | null };

export type CreateProjectReq = { creationMode?: ProjectCreationMode | null; name: string; path: string; runCommand?: string | null; paperId?: string | null; cloneUrl?: string | null; createFolder?: boolean; requireNewFolder?: boolean; initializeGit?: boolean; githubSyncEnabled?: boolean | null; locale?: string | null; starterAgent?: StarterAgent | null };

export type CreateRemoteSessionReq = { host: string; uiPreferences?: RemoteUiPreferences };

export type CreateSwarmBody = { sessionId?: string | null; sourceSessionId?: string | null; title?: string | null; goal: string; config?: SwarmConfig; launchTurns?: boolean };

export type CreatedExperiment = { experiment: LocalExperiment; defaultedParent: boolean; warnings: string[]; repo: string };

export type CreatedId = { id: string };

export type CreatedProject = { project: ProjectView; githubPublicationError?: string | null };

export type CurrentUser = { id: string; email: string; firstName: string | null; lastName: string | null; alphaxivUrl: string | null };

export type DashboardLocale = { locale: string };

export type DataDirReq = { path: string };

export type DataDirSettings = { current: string; defaultPath: string; isDefault: boolean; source: DataDirSource };

export type DataDirSource = "env" | "config" | "xdg" | "default";

export type DataDirValidation = { ok: boolean; treeBytes: number; freeBytes?: number | null; sameFilesystem: boolean } | { ok: boolean; error: string };

export type DelegateLink = { parentId: string; depth: number; notifies: boolean; state: string | null; answer: string | null; error: string | null; asking: string | null };

export type DeleteByNameQ = { name: string };

export type DeleteProjectQuery = { deleteArtifacts?: boolean };

export type DeletedExperiment = { ok: boolean; branchCommit?: string | null; experiment: LocalExperiment; runs: number };

export type DemoSelection = { profile?: string | null; harness: string; model?: string | null; permissionMode?: string | null; reasoningLevel?: string | null };

export type DiffView = { diff: string; truncated: boolean; bytesRead: number; byteLimit: number };

export type DisabledLitSources = { disabledLitSources: string[] };

export type DiscoveredModels = { models: string[]; ownedBy?: string | null };

export type DismissReq = { id: string };

export type Dismissed = { dismissed: boolean };

export type Does = "stop" | "ask";

export type Done = { ok: boolean };

export type Edit = { name?: string | null; logo?: string | null; icon?: unknown };

export type EditQueuedReq = { text: string };

export type Empty = Record<string, unknown>;

export type EnableProjectGithubReq = { organization?: string | null };

export type EntryPath = { id: string };

export type EnvAnswer = { name: string; value: string; scope: EnvScope; mismatched?: boolean };

export type EnvQuery = { projectId?: string | null };

export type EnvRequestVar = { name: string; description?: string | null; secret?: boolean; pattern?: string | null; example?: string | null; savedTo?: EnvScope | null };

export type EnvScope = "global" | "project";

export type EnvSettings = { vars: EnvVarView[]; projectVars?: EnvVarView[] | null };

export type EnvVarKey = { key: string };

export type EnvVarView = { key: string; maskedValue: string; value?: string | null; description?: string | null; inProcessEnv: boolean };

export type ErrorDetail = { error: string; code: FileChangedCode; currentVersion?: string | null; exists: boolean } | { error: string; code: UnlistedCode } | { error: string; host?: string | null; since: number; contact: string } | { error: string; fields: Record<string, string[]> } | { error: string; notBefore: number } | { error: string };

export type Estimated = { text: string };

export type ExpRunArgs = { experimentId: string; disk?: number | null; provider?: string | null; backend?: string | null; flavor?: string | null; org?: string | null; host?: string | null; container?: string | null; noContainer?: boolean; manifest?: string | null; image?: string | null; timeout?: string | null; cpus?: number | null; mem?: string | null; partition?: string | null; qos?: string | null; nodelist?: string | null; constraint?: string | null; exclude?: string | null; sbatchArgs?: string[]; force?: boolean; invocationContext?: string | null; agentOrigin?: string | null; codexThreadId?: string | null; callerConfigDir?: string | null; callerPythonOverrides?: Record<string, string>; callerComputeSettings?: Record<string, string | null> | null };

export type ExperimentDetail = { experiment: LocalExperiment };

export type ExperimentList = { experiments: LocalExperiment[]; project: ProjectView };

export type ExperimentPath = { id: string };

export type ExperimentView = "overview" | "terminal" | "trackio";

export type ExperimentsView = "tree" | "table";

export type FailureCause = "sign_in" | "usage_limit" | "credits" | "model_unavailable" | "context_full" | "overloaded" | "network";

export type FastPaperHit = { paperId: string; title: string; snippet?: string | null };

export type FeaturedModel = { model: string };

export type FileAction = "rename" | "duplicate" | "delete";

export type FileChangedCode = "fileChanged";

export type FileManagerInput = { locale?: string | null };

export type FileManagerOutput = { os: string; name?: string | null };

export type FilePresentation = "image" | "audio" | "video" | "pdf" | "text" | "unknown" | "download";

export type FileSource = "repo" | "artifacts" | "abs";

export type FilesView = "files" | "changes";

export type Filter = { project?: string | null; experiment?: string | null; run?: string | null; wait?: boolean; follow?: boolean };

export type FlagChosen = { flag: unknown; run: ApiRun };

export type FlagRequest = { flagId: string; choice: string; reason?: string | null; requestId?: string | null };

export type ForkChatReq = { messageId: string; text?: string | null };

export type GitIdentity = { name?: string | null; email?: string | null; nameSource?: string | null; emailSource?: string | null };

export type GitRemote = { name: string; url: string };

export type GitSettings = { gitVersion?: string | null; userName?: string | null; userEmail?: string | null; ghInstalled: boolean; githubAuthenticated: boolean };

export type GithubAccess = { canPush: boolean };

export type GithubLogin = { login?: string | null };

export type GithubOrganizationList = { organizations: string[] };

export type GithubRepoName = { repo: string };

export type GlobalWorkspaceState = { lastLocation?: string | null; railOpen: boolean; panelWidth: number; railWidth?: number | null; experimentsView: ExperimentsView };

export type Gpu = { name: string; memMib: number | null };

export type GpuMachine = { name: string; model: string | null; memoryBytes: number | null; total: number | null; runs: Record<string, number>; others: number | null; gpus: GpuUse[] };

export type GpuProcess = { pid: number | null; user: string | null; command: string | null; runId: string | null; memoryBytes: number | null };

export type GpuReport = { sampledAt: number; machines: GpuMachine[]; gaps: string[]; flavors: Record<string, string> };

export type GpuUsage = { index: number; name: string; uuid: string | null; sharedMemory: boolean; utilization: number | null; memoryUsedBytes: number | null; memoryTotalBytes: number | null; temperatureC: number | null; powerWatts: number | null; powerLimitWatts: number | null; processes: GpuProcess[] | null };

export type GpuUse = { index: number; runId: string | null; busy: boolean | null; utilization: number | null; memoryUsedBytes: number | null; memoryTotalBytes: number | null; powerWatts: number | null; temperatureC: number | null };

export type GpusQuery = { backend: string };

export type Harness = { id: HarnessId; profile?: AgentProfile; label?: AgentLabel; off?: boolean; hasChats?: boolean; foundProviders?: { id: string; name?: string; baseUrl?: string; npm?: string; env?: string[]; sources: ("auth" | "config" | "env" | "catalog")[]; configPath?: string; removable: boolean; label?: AgentLabel }[]; offProviders?: string[]; name: string; installed: boolean; installBroken: boolean; binPath?: string; managed?: boolean; version?: string; authenticated: boolean; authState: HarnessAuthState; authMethod?: "oauth" | "apiKey" | "thirdParty" | "local"; authProvider?: string; loginEligible?: boolean; authCheckFailed?: boolean; accountLoading?: boolean; account?: string; accountName?: string; org?: string; plan?: string; agentReady: boolean; agentNote?: string; setupUrl?: string; authEnvKey?: string; needsConnectionAdapter?: boolean; adapterMissing?: boolean; logo?: string; needsConfigRepair?: boolean; supportsSteering: boolean; supportsCompaction: boolean; catalogPending?: boolean; catalogEmpty?: boolean; fullAccessNeedsRootConsent?: boolean; models: HarnessModel[]; defaultModel?: string; options?: HarnessOptions };

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

export type HarnessId = BuiltinHarness | `acp:${string}` | string;

export type HarnessList = { harnesses: Harness[] };

export type HarnessModel = { id: string; contextWindow?: number; reasoningLevels?: OptionChoice[]; displayName?: string; description?: string; defaultReasoningLevel?: string; serviceTiers?: OptionChoice[]; imageInput?: boolean; resolvedModel?: string; free?: boolean; icon?: IconImage; parsed: ModelName };

export type HarnessOptions = { permissionModes: OptionChoice[]; defaultPermissionMode?: string | null; planActivation?: PlanActivation | null; reasoningLevels: OptionChoice[]; defaultReasoningLevel?: string | null };

export type HarnessQuery = { refresh?: number | null; retry?: number | null; harness?: string | null };

export type HeadlessStopping = { stopping: boolean };

export type HealthOutput = { ok: boolean; version: string; dashboardProtocol: number; instanceId?: string | null };

export type HfSettings = { configured: boolean; source?: HfTokenSource | null; maskedToken?: string | null; validationStatus: HfValidationStatus; validationError?: string | null; username?: string | null; jobsWrite?: boolean | null; sourceStaging?: boolean | null; sourceStagingError?: string | null; namespace?: string | null; namespaceSource?: SyncedSource | null; namespaceError?: string | null; orgs: OrgSummary[] };

export type HfTokenSource = "env" | "openresearchEnv" | "hfCache";

export type HfValidationStatus = "missing" | "valid" | "invalid" | "unreachable";

export type HomeView = "experiments" | "files" | "artifacts" | "terminal";

export type HostAdded = { host: string };

export type HostAliasPath = { alias: string };

export type HostClassName = "key" | "interactive";

export type HostPath = { host: string };

export type HostStatus = "idle" | "connecting" | "live" | "backoff" | "needs_auth";

export type HostView = { alias: string; root: string; status: HostStatus; class: HostClassName | null; sinceMs: number; nextRetryMs: number | null; cause: string | null };

export type IconImage = { type: "image/webp" | "image/png"; data: string };

export type ImportNativeChatReq = { projectId: string; harness: string; nativeId: string; title?: string | null };

export type ImportOverleafSessionReq = { host?: string | null };

export type ImportedOverleafSession = { hasSession: boolean; source: string };

export type InstallCliReq = { force?: boolean };

export type InstalledCli = { link: string; dir: string; target: string; onPath: boolean; alreadyCurrent: boolean };

export type Instance = { id: string; experimentId: string; status: RunStatus; commitSha?: string | null; resultMarkdown?: string | null; updatedAt: number; startedAt?: number | null; exitCode?: number | null; contact?: Contact | null; cancelling: boolean; cancelError?: string | null; cancelUnconfirmed?: number[] | null; waitingReason?: string | null; host?: string | null; cancelReason?: string | null; createdAt: number; endedAt?: number | null; logError?: string | null; projectId: string; backend?: Record<string, unknown> | null; command?: string | null; lostReason?: string | null; noticeError?: string | null; chatSessionId?: string | null; logCollection?: string | null; logCollectionError?: string | null; monitor?: unknown; outcome?: RunOutcome | null; projectName?: string | null };

export type InstanceList = { instances: Instance[] };

export type Instructions = { content: string; version: string; path: string };

export type Integration = { id: string; name: string; methods: IntegrationMethod[]; connected: boolean };

export type IntegrationMethod = { type: MethodKind; id?: string | null; label?: string | null; form?: OpenCodeFormField[] | null };

export type InvocationRecorded = Record<string, unknown>;

export type K8sSettings = { configured: boolean; contexts: string[]; currentContext: string | null; context: string | null; namespace: string; preflight: Preflight };

export type KaggleAccount = { username: string; enabled: string[]; quota?: KaggleQuota | null; sessions: KaggleSession[]; error?: string | null };

export type KaggleChange = { token: string; enabled: string[]; action: "add" } | { username: string; enabled: string[]; token?: string | null; action: "update" } | { username: string; action: "remove" } | { action: "refresh" } | { username: string; kind: string; action: "start" } | { username: string; kind: string; session: string; action: "stop" };

export type KaggleQuota = { checkedAt: number; refreshAt?: string | null; resources: KaggleResource[] };

export type KaggleResource = { kind: string; used: number; reserved?: number | null; total: number; remaining: number };

export type KaggleSession = { kind: string; sessionId: string; runId?: string | null; status: string; started: number };

export type KaggleSettings = { accounts: KaggleAccount[] };

export type KeyStatus = "missing" | "valid" | "invalid" | "billingRequired";

export type KeyToAdd = { path: string; fingerprint?: string | null };

export type LastTurn = { state: string; startedAt: number; errorKind: string | null; error: string | null };

export type LatexCompiled = { ok: boolean; pdfPath?: string | null; engine: string; note?: string | null; hadErrors: boolean; log: string };

export type LatexEngineOutput = { engine?: string | null; hint?: string | null; installCommand?: string | null };

export type LatexTemplate = { name: string; entry: string; supportFiles: string[]; bytes: number; updatedAt: number };

export type LatexTemplateList = { templates: LatexTemplate[] };

export type LaunchedRun = { run: ApiRun; backend: string; warnings: string[]; demoRunLabel?: string | null };

export type LegacyImageAttachment = { mediaType: string; dataBase64: string; name?: string | null };

export type LimitTimerReq = { stopped: boolean };

export type Link = { label: string; url: string };

export type LitSourcesSettings = { alphaxiv: boolean; openalex: boolean; biorxiv: boolean; pubmed: boolean };

export type LocalExperiment = { id: string; projectId: string; parentExperimentId?: string | null; slug: string; branchName: string; title?: string | null; description?: string | null; runCommand: string; agentStatus: string; createdAt: number; updatedAt: number; chatSessionId?: string | null; archived: boolean };

export type LocalHardware = { hostname: string; os: string; arch: string; chip: string | null; osName: string | null; model: string | null; laptop: boolean; cpuCount: number; memBytes: number | null; gpus: Gpu[] };

export type LogChunk = { generation: string; offset: number; dataBase64: string; nextCursor: number; eof: boolean };

export type LogQuery = { start: number; end: number; ident?: string | null };

export type LogsQuery = { cursor?: number | null; generation?: string | null };

export type LookStarted = { lookId: number; state: LookState };

export type LookState = "prepared" | "sent";

export type MachineUsage = { sampledAt: number; hostname?: string | null; cpuPercent: number; cpuCores: number; cpuLimit?: number | null; cpuBrand?: string | null; perCoreCpu?: number[] | null; loadAvg?: number[] | null; memUsedBytes: number; memTotalBytes: number; memPercent: number; memCachedBytes?: number | null; memAvailableBytes?: number | null; swapUsedBytes?: number | null; swapTotalBytes?: number | null; diskUsedBytes?: number | null; diskTotalBytes?: number | null; diskReadBytesPerSec?: number | null; diskWriteBytesPerSec?: number | null; processes: ProcessUsage[]; gpus?: GpuUsage[]; gaps?: string[] };

export type ManageFileReq = { path: string; action: FileAction; newName?: string | null; sessionId?: string | null };

export type ManagedFile = { ok: boolean; path: string };

export type MarkReadBody = { postId: number };

export type MasterStatus = { running: boolean };

export type Me = { name: string | null; avatarUrl: string | null };

export type MemberFailing = { cause: FailureCause | null; resetsAt: number | null };

export type MessagePhase = "commentary" | "final_answer";

export type MessageReply = { message: WireMessage };

export type MethodKind = "oauth" | "key";

export type MetricPoint = { step: number; value: number };

export type MetricSummary = { name: string; points: number; first: MetricPoint; last: MetricPoint; min: MetricPoint; max: MetricPoint; tailMean: number; series: MetricPoint[] };

export type MetricsAnswer = { runs: MetricsRunReport[] };

export type MetricsRequest = { runs: string[]; metrics: string[]; points: number };

export type MetricsRunReport = { report: RunMetrics; target: TrackioTarget };

export type ModalSettings = { tokenConfigured: boolean; tokenSource?: ModalTokenSource | null; maskedTokenId?: string | null; maskedTokenSecret?: string | null; processEnv: boolean };

export type ModalTokenSource = "env" | "syncedEnv" | "modalToml";

export type ModelFeed = { featured: FeaturedModel[]; nudge: ModelNudge | null; releases?: Record<string, string> };

export type ModelName = { key: string; family: string; series: string; version: number[] | null; label: string; variant: ModelVariant; variantRank: number; superseded: boolean };

export type ModelNudge = { id: string; model: string; kind: NudgeKind; until?: string | null; message?: string | null; colors: NudgeColors };

export type ModelVariant = { effort: string | null; speed: string | null; fast: boolean; thinking: boolean; context: string | null };

export type MoveOutcome = { path: string; oldPathLeft?: string | null };

export type MovePhase = "preparing" | "copying" | "verifying" | "finalizing";

export type MoveProgress = { phase: MovePhase; copiedBytes: number; totalBytes: number };

export type MoveStarted = { started: boolean };

export type NativeChatView = { harness: HarnessId; nativeId: string; title?: string | null; cwd?: string | null; updatedAt: number };

export type NativeChats = { chats: NativeChatView[] };

export type NativeConfigurationInput = { optionId: string; value: string };

export type NativePermissionChoice = { id: string; label: string; kind: string };

export type NeedsUser = "signIn" | "hostKeyChanged";

export type NudgeColors = { from: string; to: string; icon?: string | null };

export type NudgeKind = "new" | "trial";

export type OkReply = { ok: boolean };

export type OnboardingCompletion = { project: ProjectView; selection: DemoSelection };

export type OpenCodeError = { error: string; code: UnlistedCode } | ApiError;

export type OpenCodeFormField = { key: string; type: string; title?: string; description?: string; placeholder?: string; required?: boolean; hidden?: boolean; default?: string | number | boolean; options?: { value: string; label: string; description?: string }[]; when?: { key: string; op: "eq" | "neq"; value: string | number | boolean }[] };

export type OpenCodeSignInCode = { code: string };

export type OpenProjectFileReq = { path: string; sessionId?: string | null };

export type OpenResearchAccount = { loggedIn: boolean; apiUrl: string | null; user: CurrentUser | null } | { failure: AccountFailure };

export type OpenResearchSettings = SignedOut | SignedIn;

export type OpenSideChatReq = { agent?: StoredAgentSelection | null };

export type OpenedSession = { id: string; host: string; user: string | null; status: RemoteSessionStatus; version: string | null; buildId: string | null; gatewayUrl: string; error: string | null; repairCommand: string | null; needsUser: NeedsUser | null; installPaths: RemoteInstallPathsInfo | null; uiPreferences: RemoteUiPreferences; canStartNewHost: boolean; canUpdate: boolean; connections: number };

export type Operation = { phase: OperationPhase; bytes: number; totalBytes?: number | null; result?: OperationResult | null; error?: string | null };

export type OperationAnswer = OperationResult | { operationId: string };

export type OperationPhase = "downloading" | "unpacking" | "opening" | "preparing" | "uploading";

export type OperationResult = { sharedProject: PublishedProject; skipped: string[]; project: ProjectView; counts: ShareCounts } | { project: ProjectView; missingBranches: string[]; counts: ShareCounts };

export type OptionChoice = { id: string; label: string; description?: string | null };

export type Org = { id: string; name: string; createdBy: string };

export type OrgSummary = { name: string; plan?: string | null; canPay?: boolean | null; role?: string | null };

export type OrxKind = "task" | "message" | "answer" | "question" | "run" | "other";

export type OrxSource = { kind: OrxKind; from?: string | null; status?: string | null; postIds?: number[] };

export type OverleafFileQ = { path: string; sessionId?: string | null };

export type OverleafFileReq = { path: string; sessionId?: string | null; project?: string | null; resolve?: Record<string, string>; retry?: boolean };

export type OverleafLinkView = { projectId: string; host: string; url: string };

export type OverleafLive = { key: string; status?: OverleafLiveStatus | null };

export type OverleafLiveState = "connecting" | "live" | "stopped";

export type OverleafLiveStatus = { state: OverleafLiveState; error?: string | null; needsSession: boolean; note?: string | null };

export type OverleafRemote = { remoteChanged: boolean };

export type OverleafSession = { hasSession: boolean };

export type OverleafSettings = { hasToken: boolean; hasSession: boolean };

export type OverleafState = { hasToken: boolean; hasSession: boolean; link?: OverleafLinkView | null };

export type OverleafSynced = { ok: boolean; pulled: string[]; pushed: string[]; conflicts: string[]; note?: string | null };

export type OverleafToken = { hasToken: boolean };

export type Pane = { view: HomeView; kind: "home" } | { experimentId: string; view: ExperimentView; runId?: string | null; kind: "experiment" } | { path: string; source?: FileSource | null; sessionId?: string | null; ref?: string | null; line?: number | null; branchLabel?: string | null; kind: "file" } | { experimentId: string; branch: string; view: FilesView; kind: "code" } | { sessionId: string; promptId: string; kind: "plan" } | { sessionId: string; spawnPartId: string; kind: "subagent" } | { sessionId?: string | null; kind: "side" };

export type PaperHits = { papers: FastPaperHit[] };

export type PaperResolveQ = { id: string };

export type PaperSearchQ = { q: string };

export type PathStatus = { gitVersion?: string | null; gitInstallable?: boolean | null; resolvedPath?: string | null; exists?: boolean | null; directory?: boolean | null; empty?: boolean | null; initialized?: boolean | null; gitState?: RepositoryState | null; githubOwner?: string | null; githubRepo?: string | null };

export type PendingAgent = { projectId: string; project?: string | null; sessionId: string; sideParentId?: string | null; harness: HarnessId; title?: string | null; resumesAfterRestart: boolean };

export type PendingProject = { name: string; path: string; proposal: string | null; requestedAt: number };

export type PendingRun = { projectId: string; project?: string | null; experimentId: string; runId: string; sessionId?: string | null; name: string; backend?: string | null; afterQuit: AfterQuit };

export type PendingSession = { kind: SessionKind; detail?: string | null; projectId?: string | null; project?: string | null };

export type PendingWork = { agents: PendingAgent[]; runs: PendingRun[]; sessions?: PendingSession[]; writes?: PendingWrite[] };

export type PendingWrite = { request: string; sessionId?: string | null };

export type PickedFolder = { path?: string | null };

export type PlanActivation = "permission" | "command";

export type PlanCredits = { balance?: string | null; unlimited: boolean };

export type PlanError = { version: string; kind: "unsupported" } | { message: string; kind: "failed" };

export type PlanExtraUsage = { usedMicros: number; limitMicros: number | null; currency: string };

export type PlanResets = { available: number; credits: ResetCredit[] | null };

export type PlanUsage = { harness: HarnessId; profile?: string | null; plan: string | null; account: string | null; windows: PlanWindow[]; credits?: PlanCredits | null; extraUsage?: PlanExtraUsage | null; resets?: PlanResets | null; readAt: string | null; error?: PlanError | null };

export type PlanWindow = { minutes: number | null; model: string | null; remainingPercent: number; resetsAt: string | null };

export type PostReply = { post: StoredSwarmPost };

export type Preflight = { kubectlFound: boolean; reachable: boolean; canCreateJobs: boolean; canPatchJobs: boolean; error?: string | null };

export type Preset = { id: `acp:${string}`; name: string; executable: string; arguments?: string[]; setupUrl: string; needsConnectionAdapter: boolean };

export type PrewarmStarterPromptsReq = { name: string; paperId?: string | null; path?: string | null; locale?: string | null; starterAgent?: StarterAgent | null };

export type Probe = { baseUrl: string; apiKey?: string };

export type ProcessUsage = { pid: number; name: string; cpuPercent: number; memBytes: number };

export type ProfilePaper = { paperId: string; title?: string | null };

export type Project = { id: string; name: string };

export type ProjectActivity = { projectId: string; activeAgents: number; totalAgents: number; runningExperiments: number; totalExperiments: number; lastMessageAt?: number | null; lastActivityAt: number };

export type ProjectActivityList = { activity: ProjectActivity[] };

export type ProjectCreationMode = "blank" | "folder" | "paper";

export type ProjectDefaultsSettings = { githubForNewProjects: boolean; githubDefaultPromptSeen: boolean; ghInstalled: boolean; githubAuthenticated: boolean };

export type ProjectDeleted = { ok: boolean; artifactsError?: string | null };

export type ProjectFileQuery = { path: string; sessionId?: string | null; ref?: string | null };

export type ProjectFileResponse = { path: string; content: string; truncated: boolean; binary: boolean; notFound: boolean; root: "worktree" | "clone" | "branch" | "abs"; presentation: FilePresentation; version?: string | null };

export type ProjectGit = { path: string; gitVersion?: string | null; initialized: boolean; baselineBranch: string; currentBranch?: string | null; clean?: boolean | null; remotes: GitRemote[]; identity: GitIdentity; github: ProjectGithub };

export type ProjectGithub = { ghInstalled: boolean; authenticated: boolean; enabled: boolean; owner: string; repo: string; url?: string | null; syncStatus?: string | null };

export type ProjectIcon = AgentIcon | { color?: AgentIconColor; file: string };

export type ProjectIdPath = { id: string };

export type ProjectLink = { signedIn: boolean; sharedProject?: PublishedProject | null };

export type ProjectList = { projects: ProjectView[] };

export type ProjectOutput = { project: ProjectView };

export type ProjectPathStatusQ = { path?: string | null };

export type ProjectRef = { id: string; name: string };

export type ProjectRepoPreviewQuery = { name: string };

export type ProjectRunList = { runs: ApiRun[]; experimentTitles: Record<string, unknown>; stages?: Record<string, unknown> | null };

export type ProjectRuns = { dashboardUrl?: string | null; project: string; runs: string[]; dashboardSign?: string | null };

export type ProjectRunsQuery = { stages?: boolean; experiment?: string | null };

export type ProjectSettings = { compute?: ComputeDefault | null; agent?: StoredAgentSelection | null; disabledLitSources?: string[] | null; slurm?: SlurmDefaults; k8sNamespace?: string | null };

export type ProjectSettingsEdit = { compute?: ComputeDefault | null; agent?: StoredAgentSelectionReq | null; disabledLitSources?: string[] | null; slurm?: SlurmDefaults | null; k8sNamespace?: string | null };

export type ProjectView = { id: string; name: string; slug: string; githubOwner: string; githubRepo: string; githubSyncEnabled: boolean; baselineBranch: string; repoPath: string; runCommand?: string | null; paperId?: string | null; icon?: ProjectIcon; proposal?: string | null; createdAt: number; updatedAt: number; artifactsDir: string; filesDir: string; path: string; githubEnabled: boolean; scratch: boolean; unnamed: boolean; githubUrl?: string | null };

export type ProjectWithGit = { project: ProjectView; git: ProjectGit };

export type PromptEndpoint = { port: number; token: string };

export type ProviderKind = "key" | "oauth";

export type ProviderView = { id: string; name: string; icon?: AgentIcon | null; logo?: string | null; kind: ProviderKind; keyEnding?: string | null; canonical?: string | null };

export type PublicNetwork = { ip: string; isDatacenter?: boolean | null };

export type PublicProject = { slug: string; url: string; name: string; byteSize: number; publisher?: string | null };

export type PublishedProject = { id: string; slug: string; url: string; sourceProjectId: string; name: string; byteSize: number; publishedAt: string };

export type PublishedProjectOutput = { sharedProject: PublicProject };

export type QueueItemPath = { id: string; itemId: string };

export type QueueRemoved = { ok: boolean; removed: boolean };

export type QueueRetried = { ok: boolean; retried: boolean };

export type QueueSteered = { ok: boolean; steered: boolean };

export type QueuedMessage = { id: string; text: string; orx?: OrxSource | null; images?: string[]; annotations?: string[]; target?: { harness: HarnessId; profile: string | null; model: string | null } | null; planMode?: boolean | null; canSteer?: boolean; canEdit?: boolean; dispatchState: "queued" | "retrying" | "blocked" | "steering"; nextRetryAt?: number | null; error?: string | null };

export type RayPreflight = { reachable: boolean; address: string; rayVersion: string | null; error: string | null };

export type RayPreflightReq = { address?: string | null };

export type RaySettings = { address: string | null; resolvedAddress: string; source: string };

export type RecoverChatReq = { action: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null };

export type ReleaseChannel = "stable" | "canary";

export type RemoteHostUpdated = { host: string; changed: boolean };

export type RemoteHosts = { hosts: SshHost[] };

export type RemoteInstallPathsInfo = { binary: string; database: string; cache: string };

export type RemoteSessionInfo = { id: string; host: string; user: string | null; status: RemoteSessionStatus; version: string | null; buildId: string | null; gatewayUrl: string; error: string | null; repairCommand: string | null; needsUser: NeedsUser | null; installPaths: RemoteInstallPathsInfo | null; uiPreferences: RemoteUiPreferences; canStartNewHost: boolean; canUpdate: boolean; connections: number };

export type RemoteSessionPath = { id: string };

export type RemoteSessionStatus = "connecting" | "needsInstall" | "needsUpdate" | "needsLocalUpdate" | "applying" | "connected" | "reconnecting" | "restarting" | "disconnected";

export type RemoteSessions = { sessions: RemoteSessionInfo[] };

export type RemoteUiPreferences = { theme?: string | null; locale?: string | null };

export type RemoveLocalModelQuery = { model?: string | null };

export type RepoAccessQuery = { owner: string; repo: string };

export type RepositoryState = "notRepository" | "unborn" | "ready" | "detached" | "invalid";

export type ResearchProfile = { researchAreas?: string[]; otherArea?: string | null; background?: string | null; papers?: ProfilePaper[] };

export type ResetCredit = { id: string; title: string | null; description: string | null; expiresAt: string | null };

export type ResetOutcome = "reset" | "nothingToReset" | "noCredit" | "alreadyRedeemed";

export type ResetRequest = { profile?: string | null; creditId?: string | null; attempt: string };

export type ResolvedPaper = { paperId: string; title?: string | null; authors?: string[]; publishedAt?: number | null; repoUrl?: string | null; repoStars?: number | null };

export type ResolvedPaperOutput = { paper: ResolvedPaper };

export type RespondReq = { promptId: string; approve?: boolean; resumeMode?: string | null; answers?: string[]; note?: string | null; annotations?: TextAnnotation[]; env?: EnvAnswer[] };

export type RestartReq = { stopAgents?: boolean; stopSessions?: boolean };

export type Restarting = { restarting: boolean; version: string };

export type ResumeChatReq = { model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null };

export type Resumed = { ok: boolean; turn?: SendMessageResult | null };

export type ReviseRequest = { experimentId: string };

export type Revised = { run: ApiRun; revising: boolean };

export type Rule = { name: string; text: string; does: Does };

export type RunBannerLevel = "line" | "strip";

export type RunDir = { host?: string | null; dir: string };

export type RunEngine = { enabled: boolean; forcedBy?: string | null };

export type RunError = ErrorDetail;

export type RunLogPage = { kind: "data"; len: number | null; ident: string; start: number; data: string; eof: boolean; kept: [number, number][] } | { kind: "reset"; info: { ident: string; len: number } | null };

export type RunMetrics = { run: string; project: string; dashboardUrl?: string | null; loggedSteps?: number | null; lastStep?: number | null; group?: string | null; config?: Record<string, unknown> | null; alerts: unknown[]; metrics: MetricSummary[]; otherMetrics: string[]; errors: string[] };

export type RunOutcome = { by: StopBy; at: number; reason: string | null; rule?: Rule };

export type RunPath = { id: string };

export type RunRows = { runs: StoredRun[] };

export type RunStatus = "submitting" | "starting" | "running" | "done" | "failed" | "cancelled" | "lost";

export type RunView = { run: ApiRun };

export type RuntimeInfo = { version: string; buildChannel: "production" | "development"; kind: "local" } | { version: string; buildChannel: "production" | "development"; session: RemoteSessionInfo; kind: "ssh" };

export type SaveAcpKeyReq = { apiKey: string };

export type SaveFileError = ErrorDetail;

export type SaveInstructionsReq = { content: string; baseVersion: string };

export type SaveOpenCodeKeyReq = { apiKey: string };

export type SaveSshConfigReq = { content: string; previousContent: string };

export type SaveSshDefaultReq = { host?: string | null };

export type SaveSshSettingsReq = { host: string; container?: string | null; remoteRoot?: string | null; keepRemoteRuns?: boolean | null };

export type SavedEnvVar = { envKey: string; projectId?: string | null };

export type SavedLatexTemplate = { template: LatexTemplate };

export type SavedModalToken = { tokenConfigured: boolean; tokenSource: ModalTokenSource; processEnv: boolean; maskedTokenId: string; maskedTokenSecret: string };

export type SavedProjectFile = { ok: boolean; root: string; bytesWritten: number; version: string };

export type SavedUserSkill = { skill: UserSkillView };

export type Scope = "agent" | "project";

export type ScrollPosition = { top: number; left: number };

export type SearchHit = { sessionId: string; projectId: string; messageId: string; partId?: string | null; spawnPartId?: string | null; role: string; createdAt: number; chatTitle?: string | null; archived: boolean; onActiveBranch: boolean; snippet: string };

export type SearchPage = { hits: SearchHit[]; cursor?: string | null; requiresLongerQuery: boolean };

export type SearchRequest = { q: string; scope: SearchScope; sessionId?: string | null; projectId?: string | null; limit?: number | null; cursor?: string | null };

export type SearchScope = "chat" | "project" | "all";

export type SelectBranchReq = { leafId: string };

export type SendChatReq = { text: string; clientTurnId?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null; attachments?: AttachmentRef[]; images?: LegacyImageAttachment[]; annotations?: TextAnnotation[]; mode?: SendMode | null };

export type SendMessageResult = { turnId: string; queued: boolean; existing: boolean };

export type SendMode = "steer" | "queue";

export type ServerFrame = { requests?: boolean; type: "hello" } | { id: number; type: "ready" } | { id: number; type: "down" } | { id: number; event: string; data: unknown; type: "event" } | { id: number; loaded: number; type: "progress" } | { id: number; status: number; headers: Record<string, string>; type: "response" };

export type SessionCurrentRun = { id: string; experimentId: string; status: RunStatus; commitSha?: string | null; resultMarkdown?: string | null; updatedAt: number; startedAt?: number | null; exitCode?: number | null; contact?: Contact | null; cancelling: boolean; cancelError?: string | null; cancelUnconfirmed?: number[] | null; waitingReason?: string | null; host?: string | null; cancelReason?: string | null; createdAt: number; endedAt?: number | null; logError?: string | null; projectId: string; backend?: Record<string, unknown> | null; command?: string | null; lostReason?: string | null; noticeError?: string | null; chatSessionId?: string | null; logCollection?: string | null; logCollectionError?: string | null; monitor?: unknown; outcome?: RunOutcome | null; cancelRequested: boolean };

export type SessionExperimentRow = { experiment: LocalExperiment; projectName: string; currentRun: SessionCurrentRun | null };

export type SessionExperiments = { experiments: SessionExperimentRow[] };

export type SessionKind = "terminal" | "command" | "signIn" | "agentSetup" | "ssh" | "share" | "import" | "dataDirectoryMove";

export type SessionPath = { id: string };

export type SessionReply = { session: ChatSession };

export type SessionSwarm = SwarmDetail | { swarm: null };

export type SessionWorktree = WorktreeChanges | { exists: false };

export type SessionsQuery = { projectId?: string | null; scope?: string | null; archived?: boolean | null; beforeUpdatedAt?: number | null; beforeId?: string | null };

export type SetAgentProfileKeyReq = { apiKey: string };

export type SetAutoUpdateReq = { enabled: boolean };

export type SetComputeDefaultReq = { backend?: string | null; flavor?: string | null; projectId?: string | null };

export type SetEnvVarReq = { key: string; value?: string | null; description?: string | null; projectId?: string | null };

export type SetGitSettingsReq = { userName?: string | null; userEmail?: string | null };

export type SetHfNamespaceReq = { namespace?: string | null };

export type SetHfTokenReq = { token: string };

export type SetK8sSettingsReq = { context?: string | null; namespace?: string | null };

export type SetModalTokenReq = { tokenId: string; tokenSecret: string };

export type SetOverleafSessionReq = { session: string; host?: string | null };

export type SetOverleafTokenReq = { token: string };

export type SetProfileReq = { researchAreas?: string[]; otherArea?: string | null; background?: string | null; papers?: ProfilePaper[] };

export type SetProjectDefaultsReq = { githubForNewProjects: boolean; githubDefaultPromptSeen?: boolean | null };

export type SetRaySettingsReq = { address?: string | null };

export type SetSlurmSettingsReq = { host?: string | null; partition?: string | null; account?: string | null; qos?: string | null; timeLimit?: string | null; cpusPerTask?: number | null; mem?: string | null; remoteRoot?: string | null; keepRemoteRuns?: boolean | null; sbatchArgs?: string[] | null; requestOneTask?: boolean | null };

export type SetTelemetryReq = { enabled: boolean };

export type SetTinkerKeyReq = { key: string };

export type SetUiStateReq = { tourCompleted?: boolean | null; preferredAgent?: StoredAgentSelectionReq | null; workspace?: GlobalWorkspaceState | null; nestedDelegation?: boolean | null; opencodeFreeModels?: boolean | null; opencodeReviewModel?: string | null; favoriteModels?: string[] | null; hiddenModels?: string[] | null; hiddenAgents?: string[] | null; modelSectionOrder?: string[] | null; collapsedModelSections?: string[] | null; modelSightings?: unknown; runBanner?: string | null; runWatching?: boolean | null; keepResearching?: boolean | null; seenNudges?: string[] | null; machineIcon?: unknown; machineNames?: Record<string, string> | null };

export type SetUpdateChannelReq = { channel: ReleaseChannel };

export type SetVercelReq = { token?: string | null; teamId: string; projectId?: string | null; newProject?: string | null };

export type SetupCommand = { install: string; installUrl: string | null; managedFrom: string; login: string; update: string; requiresNpm: boolean };

export type ShareCounts = { experiments: number; runs: number; chats: number };

export type ShellCommandReq = { command: string };

export type ShownRunPath = { id: string; run_id: string };

export type ShownRuns = ChatShownRun[] | ChatShownRunList;

export type SidebarCard = { sessionId: string; session?: SidebarSession | null; atWork: boolean };

export type SidebarCursor = { updatedAt: number; id: string };

export type SidebarSession = { id: string; projectId: string; pendingProject: PendingProject | null; harness: HarnessId; profile: string | null; harnessName: string | null; harnessOptions: HarnessOptions | null; nativeConfiguration?: unknown; nativeModels: HarnessModel[] | null; title: string | null; titleSource: string | null; suggestedProjectName: string | null; model: string | null; serviceTier: string | null; permissionMode: string | null; planMode: boolean; reasoningLevel: string | null; archived: boolean; createdAt: number; updatedAt: number; busy: boolean; paused?: boolean; contextUsage?: ContextUsage | null; activeLeafId: string | null; sideParentSessionId: string | null; delegate: DelegateLink | null; swarmId: string | null; goal: string | null; limitTimerStopped: boolean | null; researching?: boolean | null; background: ChatBackground | null; awaitingInput: boolean; lastTurn: LastTurn | null; lastRun?: ApiRun | null };

export type SidebarTotals = { active: number; archived: number };

export type SignIn = { integration: string; method: string; name: string; icon?: unknown; answer?: Record<string, unknown> | null };

export type SignInMode = "auto" | "code";

export type SignInPath = { attempt: string };

export type SignInStarted = { attempt: string; url: string; mode: SignInMode; instructions: string };

export type SignInStatus = { status: "pending" } | { status: "complete" } | { message: string; status: "failed" } | { status: "expired" };

export type SignedIn = { loggedIn: true; apiUrl: string; orgs: string[]; organizations?: Org[] | null; sshKeyStatus: string; sshKeyPath?: string | null; sshKeyToAdd?: KeyToAdd | null; error?: string | null };

export type SignedOut = { loggedIn: false; apiUrl?: string | null; orgs: string[]; organizations?: Org[] | null; sshKeyStatus: string; error?: string | null };

export type SkillContent = { name: string; content: string };

export type SkillDiscovery = { agent: string; origin: string; path: string; status: SkillRootStatus; accepted: number; skipped: SkippedSkill[] };

export type SkillEntry = { name: string; description: string; source: SkillSource; plugin?: string | null; harness?: string | null };

export type SkillList = { skills: SkillEntry[] };

export type SkillNamePath = { name: string };

export type SkillRootStatus = "scanned" | "missing" | "unreadable";

export type SkillSource = "builtin" | "user" | "project";

export type SkillsQ = { harness?: string | null; project?: string | null };

export type SkippedSkill = { path: string; reason: string };

export type SlugPath = { slug: string };

export type SlurmDefaults = { account?: string | null; partition?: string | null; qos?: string | null };

export type SlurmPreflight = { reachable: boolean; slurmFound: boolean; toolsFound: boolean; partitions: string[]; error: string | null };

export type SlurmPreflightReq = { host: string };

export type SlurmSaveError = ErrorDetail;

export type SlurmSettings = { host?: string | null; partition?: string | null; account?: string | null; qos?: string | null; timeLimit?: string | null; cpusPerTask?: number | null; mem?: string | null; remoteRoot?: string | null; keepRemoteRuns: boolean; sbatchArgs: string[]; requestOneTask: boolean; hosts: SshHost[] };

export type SshConfigFile = { path: string; content: string };

export type SshHost = { host: string; saved?: boolean; hostname?: string; user?: string; port?: string; identityFile?: string; command?: string; container?: string | null; remoteRoot?: string | null; keepRemoteRuns?: boolean; masterRunning?: boolean | null; lastTest?: SshHostTest };

export type SshHostTest = { reachable: boolean; toolsFound: boolean; missingTools: string[]; error: string | null; testedAt: number };

export type SshPreflight = { reachable: boolean; toolsFound: boolean; missingTools: string[]; error: string | null; testedAt: number; container: ContainerCheck | null };

export type SshPreflightReq = { host: string; container?: string | null };

export type SshSettings = { hosts: SshHost[]; defaultHost?: string | null };

export type StartResearchRequest = { goal: string };

export type StarterAgent = { profile?: string | null; harness: string; model?: string | null };

export type StarterPrompt = { title: string; prompt: string };

export type StarterPrompts = { prompts?: StarterPrompt[] | null; blank: boolean };

export type StarterPromptsQuery = { profile?: string | null; harness?: string | null; model?: string | null; locale?: string | null };

export type StatusQuery = { scheduler?: boolean; run?: string | null };

export type StatusView = { experiment: LocalExperiment; parentBranch?: string | null; projectRunCommand?: string | null; runs: ApiRun[]; selected?: string | null; monitor: unknown; monitorError?: string | null; scheduler?: unknown };

export type StopBy = "user" | "agent" | "rule";

export type StopHostPreview = { instanceId: string; activeTurnCount: number; queuedMessageCount: number; pendingPermissionCount: number; activeRunCount: number; attachmentCount: number };

export type StoredAgentSelection = { profile?: string | null; harness: HarnessId; model: string | null; serviceTier?: string | null; permissionMode: string | null; reasoningLevel: string | null };

export type StoredAgentSelectionReq = { profile?: string | null; harness: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; reasoningLevel?: string | null };

export type StoredRun = { id: string; experimentId: string; projectId: string; status: RunStatus; backendJson: unknown; command: string; createdAt: number; updatedAt: number; endedAt?: number | null; exitCode?: number | null; commitSha?: string | null; resultMarkdown?: string | null; cancelRequested: boolean; cancelReason?: string | null; chatSessionId?: string | null };

export type StoredSwarm = { id: string; projectId: string; sessionId: string; title: string; goal: string; status: SwarmStatus; config: SwarmConfig; userLastReadPostId: number; startedAt: number; endsAt: number | null; endedAt: number | null; stopReason: string | null; createdAt: number; updatedAt: number; companionSessionId?: string | null; companionLastReadPostId?: number; checkinIntervalMs?: number | null; checkinPaused?: boolean; nextCheckinAt?: number | null; lastCheckinAt?: number | null; openOperatorQuestions?: number };

export type StoredSwarmPost = { id: number; swarmId: string; authorKind: string; authorMemberId?: string | null; replyToPostId?: number | null; body: string; meta?: SwarmPostMeta | null; mentions: string[]; createdAt: number };

export type StoredSwarmQuestion = { id: string; swarmId: string; askerKind: string; askerMemberId?: string | null; audience: string; status: SwarmQuestionStatus; title: string; body: string; options?: SwarmQuestionOption[]; multiSelect?: boolean; fallbackAction?: string | null; directorNote?: string | null; boardPostId?: number | null; mergedIntoId?: string | null; subscriberMemberIds?: string[]; answerOptions?: string[]; answerText?: string | null; answeredBy?: string | null; answeredAt?: number | null; answerDeliveredAt?: number | null; createdAt: number; updatedAt: number };

export type SubagentQuery = { partId: string };

export type Submission = { accepted: boolean };

export type SubmissionPath = { id: string; client_id: string };

export type Submitted = { ok: boolean; turn: SendMessageResult } | { ok: boolean; steered: boolean };

export type SummaryTemplate = { template: string };

export type SwarmAgentConfig = { harness: HarnessId; profileId?: string | null; model: string; reasoningLevel?: string | null; count: number };

export type SwarmConfig = { agents?: SwarmAgentConfig[]; computeBackend?: string | null; maxConcurrentRuns?: number | null; spendLimitUsd?: number | null; computeSpendLimitUsd?: number | null; timeLimitMs?: number | null; autoPostRuns?: boolean; assignReviewers?: boolean; allowModelSwap?: boolean; kickoffNotes?: string | null; checkinIntervalMs?: number | null };

export type SwarmDetail = { swarm: StoredSwarm; members: SwarmMemberRow[]; posts: StoredSwarmPost[]; questions: StoredSwarmQuestion[]; spentUsd?: number | null; spend: SwarmSpendView; shownRuns: SwarmShownRun[] };

export type SwarmList = { swarms: StoredSwarm[] };

export type SwarmMemberPath = { id: string; member_id: string };

export type SwarmMemberRow = { id: string; swarmId: string; sessionId: string; name: string; shape: string; tone: string; harness: HarnessId; profileId: string | null; model: string; reasoningLevel: string | null; statusLine: string; lastReadPostId: number; lastWokenPostId: number; reviewCount: number; lastReviewedAt: number | null; createdAt: number; busy: boolean; spentUsd: number; activeRuns: number; failing?: MemberFailing | null; pendingAgent?: StoredAgentSelection | null };

export type SwarmPath = { id: string };

export type SwarmPostMeta = { kind: string; runId?: string | null; experimentId?: string | null; slug?: string | null; ownerMemberId?: string | null; ownerName?: string | null; reviewerMemberId?: string | null; reviewerName?: string | null; crossLab?: boolean; summary?: string | null; frontier?: boolean; signal?: string | null; status?: string | null; provider?: SwarmProvider | null; resetsAt?: number | null; questionId?: string | null };

export type SwarmProposedAgent = { harness: HarnessId; profileId?: string | null; model: string; reasoningLevel?: string | null; count: number; role?: string | null };

export type SwarmProvider = { harness: HarnessId; profile?: string | null };

export type SwarmQuestionOption = { label: string; description?: string | null };

export type SwarmQuestionPath = { id: string; question_id: string };

export type SwarmQuestionStatus = "open" | "answered" | "dismissed";

export type SwarmSetupProposal = { title: string; goal: string; kickoffNotes?: string | null; agents?: SwarmProposedAgent[]; computeBackend?: string | null; maxConcurrentRuns?: number | null; spendLimitUsd?: number | null; computeSpendLimitUsd?: number | null; timeLimitMs?: number | null; autoPostRuns?: boolean; assignReviewers?: boolean; revision?: number };

export type SwarmShownRun = { sessionId: string; run: ApiRun; experimentName: string | null; experimentSlug: string; runNo: number; runCount: number };

export type SwarmSpendView = { agentsUsd: number | null; computeUsd: number; agentsBilled: boolean; computeBilled: boolean; computeUnpriced: number; computeRunning: boolean };

export type SwarmStatus = "running" | "paused" | "stopped" | "completed";

export type SwitchMemberAgentBody = { agent: StoredAgentSelection };

export type SyncedSource = "env" | "syncedEnv";

export type TakeOverChatReq = { agent: StoredAgentSelection; text: string; clientTurnId?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null; attachments?: AttachmentRef[]; images?: LegacyImageAttachment[]; annotations?: TextAnnotation[]; mode?: SendMode | null };

export type TaskWorkspace = { tabs: Pane[]; active?: Pane | null; previewKey?: string | null; history: string[]; expanded: Record<string, string[]>; scroll: Record<string, ScrollPosition>; sourceModes: Record<string, boolean>; filesView: FilesView; scope: Scope; panelMax: boolean; treeViewport?: TreeViewport | null; terminalId?: string | null };

export type Team = { id: string; name: string; plan: TeamPlan | null };

export type TeamPlan = "hobby" | "pro" | "enterprise";

export type TelemetrySettings = { enabled: boolean; preferenceEnabled: boolean; locked: boolean; reason?: string | null };

export type TerminalPath = { id: string; terminal_id: string };

export type TestResult = { status: TestStatus; agentInfo?: AcpAgentInfo | null; capabilities?: Record<string, unknown> | null; harnessId?: `acp:${string}` | null };

export type TestStatus = "connected";

export type TextAnnotation = { text: string };

export type TinkerSettings = { validationStatus: KeyStatus; processEnv: boolean; maskedKey: string | null };

export type TpuDevice = { index: number; dutyCycle?: number | null; memoryUsedBytes?: number | null; memoryTotalBytes?: number | null };

export type TpuUsage = { topology: string; devices: TpuDevice[] };

export type TrackioPreflight = { reachable: boolean; version?: string | null; writeAccess?: boolean | null; error?: string | null; spaceStage?: string | null };

export type TrackioRunPath = { id: string; run: string };

export type TrackioTarget = "Local" | { Space: string } | { Server: string };

export type TreeViewport = { x: number; y: number; zoom: number };

export type TurnPath = { id: string; turnId: string };

export type UiEvent = { event: "resync.required"; data: Record<string, unknown> } | { event: "run.updated"; data: { run: ApiRun } } | { event: "run.monitor"; data: unknown } | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string | null } } | { event: "experiment.updated"; data: { experiment: LocalExperiment } } | { event: "project.updated"; data: { project: ProjectView } } | { event: "files.updated"; data: { projectId: string } } | { event: "host.updated"; data: HostView } | { event: "chat.runs"; data: Record<string, unknown> } | { event: "chat.session"; data: { session: ChatSession } } | { event: "chat.session.deleted"; data: { sessionId: string } } | { event: "chat.message"; data: { sessionId: string; message: WireMessage } } | { event: "chat.busy"; data: { sessionId: string; busy: boolean } } | { event: "chat.background"; data: { sessionId: string } } | { event: "chat.usage"; data: { sessionId: string; usage?: ContextUsage | null } } | { event: "chat.queued"; data: { sessionId: string; items: QueuedMessage[] } } | { event: "chat.branch"; data: { sessionId: string; activeLeafId?: string | null } } | { event: "chat.sidebar"; data: { cards: SidebarCard[]; totals: SidebarTotals } } | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string } } | { event: "harness.auth"; data: { harness: string; authState: HarnessAuthState } } | { event: "harness.catalog"; data: Record<string, unknown> } | { event: "usage.changed"; data: Record<string, unknown> } | { event: "datadir.move.progress"; data: MoveProgress } | { event: "datadir.move.done"; data: MoveOutcome } | { event: "datadir.move.error"; data: { error: string } } | { event: "update.status"; data: UpdateStatus } | { event: "overleaf.live"; data: { key: string; status: OverleafLiveStatus } } | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId?: string | null; paths: string[] } };

export type UiEventReq = { name: string; choice?: string | null; step?: string | null; kind?: string | null; experiment?: string | null; slot?: number | null; surface?: string | null; action?: string | null; model?: string | null; harness?: string | null; section?: string | null; new?: boolean | null; free?: boolean | null; pane?: string | null; announcement?: string | null };

export type UiState = { onboardingCompleted: boolean; tourCompleted: boolean; preferredAgent: StoredAgentSelection | null; workspace?: GlobalWorkspaceState | null; nestedDelegation: boolean; opencodeFreeModels: boolean; opencodeReviewModel: string | null; favoriteModels: string[]; hiddenModels: string[]; hiddenAgents: string[]; modelSectionOrder: string[]; collapsedModelSections: string[]; modelSightings?: unknown; runBanner: RunBannerLevel; runWatching: boolean; seenNudges: string[]; createdAt?: number | null; keepResearching: boolean; machineIcon?: AgentIcon | null; machineNames: Record<string, string> };

export type UiStateProject = { id: string };

export type UnlistedCode = "unreachable" | "needsKey" | "noModels";

export type UpdateChatSessionReq = { agent?: StoredAgentSelection | null; harness?: string | null; profile?: string | null; model?: string | null; serviceTier?: string | null; reasoningLevel?: string | null; archived?: boolean | null; title?: string | null; planMode?: boolean | null; permissionMode?: string | null; goal?: string | null; autonomy?: unknown; notifyParent?: boolean | null };

export type UpdateExperimentReq = { description?: string | null; parent?: string | null };

export type UpdateProjectReq = { name?: string | null; runCommand?: string | null; icon?: unknown };

export type UpdateSkillReq = { content: string };

export type UpdateStatus = { current: string; latest?: string | null; latestTag?: string | null; channel: "installer" | "app-bundle" | "appimage" | "portable" | "cargo" | "homebrew" | "nix" | "unknown"; releaseChannel: ReleaseChannel; releaseChannelsAvailable: boolean; waitingForStable: boolean; waitingForCanary: boolean; selfUpdates: boolean; autoUpdate: boolean; envDisabled: boolean; updateAvailable: boolean; changes?: Changes | null; installedVersion?: string | null; installedTag?: string | null; restartRequired: boolean; canRestart: boolean; instance: string; build: string; dashboardProtocol: number };

export type UpdatedExperiment = { experiment: LocalExperiment; previousParentId?: string | null };

export type UploadSkillReq = { filename: string; contentBase64: string };

export type UploadedAttachment = { fileName: string; displayName: string; size: number };

export type UsageLimit = { harness: HarnessId; profile?: string | null; model?: string | null; resetAt: number };

export type UsageMachine = { name: string; tpu?: TpuUsage | null; usage: MachineUsage | null; allocation: Allocation | null; gap: string | null; gpus?: GpuUsage[] | null };

export type UsagePlace = { name: string; target: string | null; gpus: number | null; usage: MachineUsage | null; gap: string | null };

export type UsageQuery = { backend?: string | null };

export type UsageQuery2 = { chat?: string | null };

export type UsageReport = { plans: PlanUsage[] | null; days: string[]; agents: AgentSpend[]; compute: BackendSpend[]; limits: UsageLimit[]; chat?: ChatSpend | null };

export type UsageReset = { outcome: ResetOutcome };

export type UsageRun = { runId: string; backend: string; requested: string | null; spend: Cost | null; places: UsagePlace[]; note: string | null };

export type UsageTarget = { backend: string; target: string; name: string; sampledAt: number | null; gap: string | null; machines: UsageMachine[] };

export type UserSkillList = { skills: UserSkillView[]; discovery: SkillDiscovery[] };

export type UserSkillView = { name: string; origin?: string | null; bytes: number; updatedAt: number };

export type VercelScopes = { teams: Team[]; teamId: string; projects: Project[] };

export type VercelScopesReq = { token?: string | null; teamId?: string | null };

export type VercelSettings = { configured: boolean; processEnv: boolean; oidc: boolean; maskedToken: string | null; projectId: string | null; scopes: VercelScopes | null; error: string | null };

export type WakeOutcome = "cancelled" | "scheduled" | "queued" | "delivered";

export type WireMessage = { id: string; role: string; parts: WirePart[]; createdAt: number; completedAt?: number | null; parentId?: string | null };

export type WirePart = { id: string; type: string; text?: string; phase?: MessagePhase | null; tool?: string; state?: WireToolState | null; prompt?: WirePrompt | null; children?: WirePart[]; orx?: OrxSource | null; sentAt?: number | null };

export type WirePrompt = { nativeChoices?: NativePermissionChoice[]; kind: string; resolved?: boolean; plan?: string; synthesized?: boolean; tool?: string; toolInput?: unknown; question?: string; header?: string; options?: WireQuestionOption[]; multiSelect?: boolean; planExit?: boolean; nativeId?: string; answers?: string[]; approved?: boolean; note?: string; annotations?: TextAnnotation[]; answeredBy?: string; variables?: EnvRequestVar[]; instructions?: string; instructionsVersion?: string; diff?: string; swarmSetup?: SwarmSetupProposal };

export type WireQuestionOption = { label: string; description?: string };

export type WireToolState = { status: string; input?: unknown; output?: string; error?: string; title?: string };

export type Woken = { runId: string; outcome: WakeOutcome };

export type WorkingTree = { branch?: string | null; experimentId?: string | null; diff: string; truncated: boolean };

export type WorkspaceState = { version: number; lastTaskId?: string | null; lastLocation?: string | null; tasks: Record<string, TaskWorkspace> };

export type WorktreeChanges = { exists: true; branch?: string | null; baselineBranch: string; baseSha: string; files: ChangedFile[]; diff: DiffView };

export type WriteArtifactFileReq = { path: string; content: string; expectedVersion?: string | null };

export type WriteProjectFileReq = { path: string; content: string; sessionId?: string | null; expectedVersion?: string | null };

export interface Commands {
  "account.openresearch": {
    params: null;
    input: null;
    output: OpenResearchAccount;
    error: ApiError;
  };
  "account.openresearch.logout": {
    params: null;
    input: null;
    output: Acknowledged;
    error: ApiError;
  };
  "agent.status": {
    params: null;
    input: null;
    output: AgentStatusReply;
    error: ApiError;
  };
  "agentProfiles.create": {
    params: null;
    input: CreateAgentProfileReq;
    output: CreatedId;
    error: ApiError;
  };
  "agentProfiles.delete": {
    params: EntryPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "agentProfiles.setKey": {
    params: EntryPath;
    input: SetAgentProfileKeyReq;
    output: OkReply;
    error: ApiError;
  };
  "agentProfiles.setKeyFromEnv": {
    params: EntryPath;
    input: SavedEnvVar;
    output: OkReply;
    error: ApiError;
  };
  "agents.edit": {
    params: AgentKeyPath;
    input: Edit;
    output: Empty;
    error: ApiError;
  };
  "alphaxiv.folders": {
    params: null;
    input: null;
    output: AlphaXivFolders;
    error: ApiError;
  };
  "alphaxiv.me": {
    params: null;
    input: null;
    output: Me;
    error: ApiError;
  };
  "alphaxiv.papers": {
    params: null;
    input: AlphaXivPapersQuery;
    output: AlphaXivPage;
    error: ApiError;
  };
  "announcement.dismiss": {
    params: null;
    input: DismissReq;
    output: Acknowledged;
    error: ApiError;
  };
  "announcement.get": {
    params: null;
    input: null;
    output: AnnouncementView;
    error: ApiError;
  };
  "appWindow.get": {
    params: null;
    input: null;
    output: AppWindowBusy;
    error: ApiError;
  };
  "appWindow.quit": {
    params: null;
    input: null;
    output: null;
    error: ApiError;
  };
  "artifacts.delete": {
    params: ProjectIdPath;
    input: ArtifactPathQuery;
    output: Done;
    error: ApiError;
  };
  "artifacts.list": {
    params: ProjectIdPath;
    input: null;
    output: ArtifactsListing;
    error: ApiError;
  };
  "artifacts.manage": {
    params: ProjectIdPath;
    input: ManageFileReq;
    output: ManagedFile;
    error: ApiError;
  };
  "artifacts.reveal": {
    params: ProjectIdPath;
    input: ArtifactRevealReq;
    output: Done;
    error: ApiError;
  };
  "artifacts.write": {
    params: ProjectIdPath;
    input: WriteArtifactFileReq;
    output: SavedProjectFile;
    error: SaveFileError;
  };
  "chats.activeRuns": {
    params: null;
    input: null;
    output: ChatActiveRun[];
    error: ApiError;
  };
  "chats.cancelProjectMove": {
    params: SessionPath;
    input: CancelChatProjectMoveQ;
    output: OkReply;
    error: ApiError;
  };
  "chats.citedMessage": {
    params: CitedPath;
    input: null;
    output: CitedMessage;
    error: ApiError;
  };
  "chats.compact": {
    params: SessionPath;
    input: null;
    output: MessageReply;
    error: ApiError;
  };
  "chats.configure": {
    params: SessionPath;
    input: NativeConfigurationInput;
    output: ChatSession;
    error: ApiError;
  };
  "chats.create": {
    params: null;
    input: CreateChatSessionReq;
    output: SessionReply;
    error: ApiError;
  };
  "chats.delete": {
    params: SessionPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "chats.dismissShownRun": {
    params: ShownRunPath;
    input: null;
    output: Dismissed;
    error: ApiError;
  };
  "chats.endResearch": {
    params: SessionPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "chats.experiments": {
    params: SessionPath;
    input: null;
    output: SessionExperiments;
    error: ApiError;
  };
  "chats.fork": {
    params: SessionPath;
    input: ForkChatReq;
    output: OkReply;
    error: ApiError;
  };
  "chats.get": {
    params: SessionPath;
    input: null;
    output: ChatSessionDetail;
    error: ApiError;
  };
  "chats.interrupt": {
    params: SessionPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "chats.list": {
    params: null;
    input: SessionsQuery;
    output: ChatSessionList;
    error: ApiError;
  };
  "chats.litSources.get": {
    params: SessionPath;
    input: null;
    output: ChatLitSources;
    error: ApiError;
  };
  "chats.litSources.set": {
    params: SessionPath;
    input: ChatLitSources;
    output: ChatLitSources;
    error: ApiError;
  };
  "chats.messages": {
    params: SessionPath;
    input: null;
    output: ChatMessages;
    error: ApiError;
  };
  "chats.moveToProject": {
    params: SessionPath;
    input: ChatProjectReq;
    output: ChatProjectMove;
    error: ApiError;
  };
  "chats.native.import": {
    params: null;
    input: ImportNativeChatReq;
    output: SessionReply;
    error: ApiError;
  };
  "chats.native.list": {
    params: null;
    input: null;
    output: NativeChats;
    error: ApiError;
  };
  "chats.openSide": {
    params: SessionPath;
    input: OpenSideChatReq;
    output: SessionReply;
    error: ApiError;
  };
  "chats.queue.cancel": {
    params: QueueItemPath;
    input: null;
    output: QueueRemoved;
    error: ApiError;
  };
  "chats.queue.edit": {
    params: QueueItemPath;
    input: EditQueuedReq;
    output: OkReply;
    error: ApiError;
  };
  "chats.queue.retry": {
    params: QueueItemPath;
    input: null;
    output: QueueRetried;
    error: ApiError;
  };
  "chats.queue.steer": {
    params: QueueItemPath;
    input: null;
    output: QueueSteered;
    error: ApiError;
  };
  "chats.recoverTurn": {
    params: TurnPath;
    input: RecoverChatReq;
    output: Submitted;
    error: ApiError;
  };
  "chats.respond": {
    params: SessionPath;
    input: RespondReq;
    output: OkReply;
    error: ApiError;
  };
  "chats.resume": {
    params: SessionPath;
    input: ResumeChatReq;
    output: Resumed;
    error: ApiError;
  };
  "chats.selectBranch": {
    params: SessionPath;
    input: SelectBranchReq;
    output: OkReply;
    error: ApiError;
  };
  "chats.send": {
    params: SessionPath;
    input: SendChatReq;
    output: Submitted;
    error: ApiError;
  };
  "chats.setLimitTimer": {
    params: SessionPath;
    input: LimitTimerReq;
    output: OkReply;
    error: ApiError;
  };
  "chats.shell": {
    params: SessionPath;
    input: ShellCommandReq;
    output: MessageReply;
    error: ApiError;
  };
  "chats.shownRuns": {
    params: null;
    input: ChatShownRunsQuery;
    output: ShownRuns;
    error: ApiError;
  };
  "chats.startResearch": {
    params: SessionPath;
    input: StartResearchRequest;
    output: OkReply;
    error: ApiError;
  };
  "chats.stopAndArchive": {
    params: SessionPath;
    input: null;
    output: ChatSession;
    error: ApiError;
  };
  "chats.stopBackground": {
    params: BackgroundTaskPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "chats.stopResearch": {
    params: SessionPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "chats.subagent": {
    params: SessionPath;
    input: SubagentQuery;
    output: WirePart | null;
    error: ApiError;
  };
  "chats.submission": {
    params: SubmissionPath;
    input: null;
    output: Submission;
    error: ApiError;
  };
  "chats.swarm": {
    params: SessionPath;
    input: null;
    output: SessionSwarm;
    error: ApiError;
  };
  "chats.takeOver": {
    params: SessionPath;
    input: TakeOverChatReq;
    output: Submitted;
    error: ApiError;
  };
  "chats.update": {
    params: SessionPath;
    input: UpdateChatSessionReq;
    output: SessionReply;
    error: ApiError;
  };
  "chats.worktree": {
    params: SessionPath;
    input: null;
    output: SessionWorktree;
    error: ApiError;
  };
  "compute.check": {
    params: ComputeActionPath;
    input: ComputeArgs;
    output: ComputeCheck;
    error: ApiError;
  };
  "compute.configure": {
    params: BackendPath;
    input: unknown;
    output: ConfiguredBackend;
    error: ApiError;
  };
  "compute.gpus": {
    params: null;
    input: GpusQuery;
    output: GpuReport;
    error: ApiError;
  };
  "compute.hosts": {
    params: null;
    input: null;
    output: HostView[];
    error: ApiError;
  };
  "compute.retryHost": {
    params: HostAliasPath;
    input: null;
    output: HostView;
    error: ApiError;
  };
  "compute.usage": {
    params: null;
    input: UsageQuery;
    output: ComputeUsage;
    error: ApiError;
  };
  "experiments.archive": {
    params: ExperimentPath;
    input: ArchiveExperimentRequest;
    output: ArchivedExperiments;
    error: ApiError;
  };
  "experiments.commitDiff": {
    params: CommitPath;
    input: null;
    output: DiffView;
    error: ApiError;
  };
  "experiments.commits": {
    params: ExperimentPath;
    input: null;
    output: CommitList;
    error: ApiError;
  };
  "experiments.create": {
    params: ProjectIdPath;
    input: CreateExperimentReq;
    output: CreatedExperiment;
    error: ApiError;
  };
  "experiments.delete": {
    params: ExperimentPath;
    input: null;
    output: DeletedExperiment;
    error: ApiError;
  };
  "experiments.diff": {
    params: ExperimentPath;
    input: null;
    output: DiffView;
    error: ApiError;
  };
  "experiments.estimate": {
    params: ExperimentPath;
    input: ExpRunArgs;
    output: Estimated;
    error: ApiError;
  };
  "experiments.get": {
    params: ExperimentPath;
    input: null;
    output: ExperimentDetail;
    error: ApiError;
  };
  "experiments.list": {
    params: ProjectIdPath;
    input: null;
    output: ExperimentList;
    error: ApiError;
  };
  "experiments.status": {
    params: ExperimentPath;
    input: StatusQuery;
    output: StatusView;
    error: ApiError;
  };
  "experiments.update": {
    params: ExperimentPath;
    input: UpdateExperimentReq;
    output: UpdatedExperiment;
    error: ApiError;
  };
  "experiments.wake": {
    params: ExperimentPath;
    input: null;
    output: Woken;
    error: ApiError;
  };
  "fileManager": {
    params: null;
    input: FileManagerInput;
    output: FileManagerOutput;
    error: ApiError;
  };
  "files.absolute": {
    params: null;
    input: AbsoluteFileQuery;
    output: ProjectFileResponse;
    error: ApiError;
  };
  "files.get": {
    params: ProjectIdPath;
    input: ProjectFileQuery;
    output: ProjectFileResponse;
    error: ApiError;
  };
  "files.manage": {
    params: ProjectIdPath;
    input: ManageFileReq;
    output: ManagedFile;
    error: ApiError;
  };
  "files.open": {
    params: ProjectIdPath;
    input: OpenProjectFileReq;
    output: Done;
    error: ApiError;
  };
  "files.reveal": {
    params: ProjectIdPath;
    input: OpenProjectFileReq;
    output: Done;
    error: ApiError;
  };
  "files.write": {
    params: ProjectIdPath;
    input: WriteProjectFileReq;
    output: SavedProjectFile;
    error: SaveFileError;
  };
  "git.install": {
    params: null;
    input: null;
    output: Empty;
    error: ApiError;
  };
  "github.account": {
    params: null;
    input: null;
    output: GithubLogin;
    error: ApiError;
  };
  "github.organizations": {
    params: null;
    input: null;
    output: GithubOrganizationList;
    error: ApiError;
  };
  "github.projectRepoPreview": {
    params: null;
    input: ProjectRepoPreviewQuery;
    output: GithubRepoName;
    error: ApiError;
  };
  "github.repoAccess": {
    params: null;
    input: RepoAccessQuery;
    output: GithubAccess;
    error: ApiError;
  };
  "harnesses.acp.create": {
    params: null;
    input: AcpHarnessInput;
    output: AcpDefinition;
    error: ApiError;
  };
  "harnesses.acp.delete": {
    params: EntryPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "harnesses.acp.list": {
    params: null;
    input: null;
    output: AcpDefinition[];
    error: ApiError;
  };
  "harnesses.acp.presets": {
    params: null;
    input: null;
    output: Preset[];
    error: ApiError;
  };
  "harnesses.acp.saveKey": {
    params: EntryPath;
    input: SaveAcpKeyReq;
    output: OkReply;
    error: ApiError;
  };
  "harnesses.acp.test": {
    params: null;
    input: AcpHarnessInput;
    output: TestResult;
    error: ApiError;
  };
  "harnesses.acp.update": {
    params: EntryPath;
    input: AcpHarnessInput;
    output: AcpDefinition;
    error: ApiError;
  };
  "harnesses.claude.allowRootFullAccess": {
    params: null;
    input: null;
    output: Empty;
    error: ApiError;
  };
  "harnesses.install.remove": {
    params: ProjectIdPath;
    input: null;
    output: null;
    error: ApiError;
  };
  "harnesses.list": {
    params: null;
    input: HarnessQuery;
    output: HarnessList;
    error: ApiError;
  };
  "harnesses.setup.commands": {
    params: null;
    input: null;
    output: Record<string, SetupCommand>;
    error: ApiError;
  };
  "harnesses.snapshot": {
    params: EntryPath;
    input: null;
    output: Harness;
    error: ApiError;
  };
  "headless.stopIfIdle": {
    params: null;
    input: null;
    output: HeadlessStopping;
    error: ApiError;
  };
  "health": {
    params: null;
    input: null;
    output: HealthOutput;
    error: ApiError;
  };
  "instances.list": {
    params: null;
    input: null;
    output: InstanceList;
    error: ApiError;
  };
  "latex.compile": {
    params: ProjectIdPath;
    input: CompileLatexReq;
    output: LatexCompiled;
    error: ApiError;
  };
  "latex.engine": {
    params: null;
    input: null;
    output: LatexEngineOutput;
    error: ApiError;
  };
  "latexTemplates.delete": {
    params: null;
    input: DeleteByNameQ;
    output: Done;
    error: ApiError;
  };
  "latexTemplates.list": {
    params: null;
    input: null;
    output: LatexTemplateList;
    error: ApiError;
  };
  "latexTemplates.upload": {
    params: null;
    input: UploadSkillReq;
    output: SavedLatexTemplate;
    error: ApiError;
  };
  "localModels.check": {
    params: EntryPath;
    input: null;
    output: CheckedModels;
    error: OpenCodeError;
  };
  "localModels.connect": {
    params: null;
    input: Connect;
    output: ConnectedModel;
    error: OpenCodeError;
  };
  "localModels.discover": {
    params: null;
    input: Probe;
    output: DiscoveredModels;
    error: OpenCodeError;
  };
  "localModels.list": {
    params: null;
    input: null;
    output: ConnectionView[];
    error: OpenCodeError;
  };
  "localModels.remove": {
    params: EntryPath;
    input: RemoveLocalModelQuery;
    output: OkReply;
    error: OpenCodeError;
  };
  "modelFeed": {
    params: null;
    input: null;
    output: ModelFeed;
    error: ApiError;
  };
  "onboarding.complete": {
    params: null;
    input: CompleteOnboardingReq;
    output: OnboardingCompletion;
    error: ApiError;
  };
  "opencode.foundProviders.remove": {
    params: EntryPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "opencode.integrations": {
    params: null;
    input: null;
    output: Integration[];
    error: OpenCodeError;
  };
  "opencode.providers.add": {
    params: null;
    input: AddProvider;
    output: CreatedId;
    error: OpenCodeError;
  };
  "opencode.providers.addFromEnv": {
    params: null;
    input: AddProviderFromEnvReq;
    output: CreatedId;
    error: OpenCodeError;
  };
  "opencode.providers.list": {
    params: null;
    input: null;
    output: ProviderView[];
    error: OpenCodeError;
  };
  "opencode.providers.remove": {
    params: EntryPath;
    input: null;
    output: OkReply;
    error: OpenCodeError;
  };
  "opencode.providers.replaceKey": {
    params: EntryPath;
    input: SaveOpenCodeKeyReq;
    output: OkReply;
    error: OpenCodeError;
  };
  "opencode.signIn.cancel": {
    params: SignInPath;
    input: null;
    output: OkReply;
    error: OpenCodeError;
  };
  "opencode.signIn.code": {
    params: SignInPath;
    input: OpenCodeSignInCode;
    output: OkReply;
    error: OpenCodeError;
  };
  "opencode.signIn.start": {
    params: null;
    input: SignIn;
    output: SignInStarted;
    error: OpenCodeError;
  };
  "opencode.signIn.status": {
    params: SignInPath;
    input: null;
    output: SignInStatus;
    error: OpenCodeError;
  };
  "operations.get": {
    params: ProjectIdPath;
    input: null;
    output: Operation;
    error: ApiError;
  };
  "overleaf.deleteSession": {
    params: null;
    input: null;
    output: OverleafSession;
    error: ApiError;
  };
  "overleaf.deleteToken": {
    params: null;
    input: null;
    output: OverleafToken;
    error: ApiError;
  };
  "overleaf.importSession": {
    params: null;
    input: ImportOverleafSessionReq;
    output: ImportedOverleafSession;
    error: ApiError;
  };
  "overleaf.link": {
    params: ProjectIdPath;
    input: OverleafFileQ;
    output: OverleafState;
    error: ApiError;
  };
  "overleaf.linkProject": {
    params: ProjectIdPath;
    input: OverleafFileReq;
    output: OverleafState;
    error: ApiError;
  };
  "overleaf.setSession": {
    params: null;
    input: SetOverleafSessionReq;
    output: OverleafSession;
    error: ApiError;
  };
  "overleaf.setToken": {
    params: null;
    input: SetOverleafTokenReq;
    output: OverleafToken;
    error: ApiError;
  };
  "overleaf.settings": {
    params: null;
    input: null;
    output: OverleafSettings;
    error: ApiError;
  };
  "overleaf.startLive": {
    params: ProjectIdPath;
    input: OverleafFileReq;
    output: OverleafLive;
    error: ApiError;
  };
  "overleaf.status": {
    params: ProjectIdPath;
    input: OverleafFileQ;
    output: OverleafRemote;
    error: ApiError;
  };
  "overleaf.stopLive": {
    params: ProjectIdPath;
    input: OverleafFileQ;
    output: OverleafLive;
    error: ApiError;
  };
  "overleaf.sync": {
    params: ProjectIdPath;
    input: OverleafFileReq;
    output: OverleafSynced;
    error: ApiError;
  };
  "overleaf.unlink": {
    params: ProjectIdPath;
    input: OverleafFileQ;
    output: OverleafState;
    error: ApiError;
  };
  "papers.resolve": {
    params: null;
    input: PaperResolveQ;
    output: ResolvedPaperOutput;
    error: ApiError;
  };
  "papers.search": {
    params: null;
    input: PaperSearchQ;
    output: PaperHits;
    error: ApiError;
  };
  "pendingWork.get": {
    params: null;
    input: null;
    output: PendingWork;
    error: ApiError;
  };
  "projectPath.pick": {
    params: null;
    input: null;
    output: PickedFolder;
    error: ApiError;
  };
  "projectPath.status": {
    params: null;
    input: ProjectPathStatusQ;
    output: PathStatus;
    error: ApiError;
  };
  "projects.activity": {
    params: null;
    input: null;
    output: ProjectActivityList;
    error: ApiError;
  };
  "projects.codeTree": {
    params: ProjectIdPath;
    input: CodeTreeQuery;
    output: CodeTree;
    error: ApiError;
  };
  "projects.create": {
    params: null;
    input: CreateProjectReq;
    output: CreatedProject;
    error: ApiError;
  };
  "projects.createScratch": {
    params: null;
    input: null;
    output: ProjectOutput;
    error: ApiError;
  };
  "projects.delete": {
    params: ProjectIdPath;
    input: DeleteProjectQuery;
    output: ProjectDeleted;
    error: ApiError;
  };
  "projects.get": {
    params: ProjectIdPath;
    input: null;
    output: ProjectOutput;
    error: ApiError;
  };
  "projects.git": {
    params: ProjectIdPath;
    input: null;
    output: ProjectGit;
    error: ApiError;
  };
  "projects.github.disable": {
    params: ProjectIdPath;
    input: null;
    output: ProjectWithGit;
    error: ApiError;
  };
  "projects.github.enable": {
    params: ProjectIdPath;
    input: EnableProjectGithubReq;
    output: ProjectWithGit;
    error: ApiError;
  };
  "projects.github.push": {
    params: ProjectIdPath;
    input: null;
    output: ProjectWithGit;
    error: ApiError;
  };
  "projects.initGit": {
    params: ProjectIdPath;
    input: null;
    output: ProjectGit;
    error: ApiError;
  };
  "projects.link": {
    params: ProjectIdPath;
    input: null;
    output: ProjectLink;
    error: ApiError;
  };
  "projects.list": {
    params: null;
    input: null;
    output: ProjectList;
    error: ApiError;
  };
  "projects.open": {
    params: ProjectIdPath;
    input: null;
    output: ProjectOutput;
    error: ApiError;
  };
  "projects.prewarmStarterPrompts": {
    params: null;
    input: PrewarmStarterPromptsReq;
    output: Done;
    error: ApiError;
  };
  "projects.settings": {
    params: ProjectIdPath;
    input: null;
    output: ProjectSettings;
    error: ApiError;
  };
  "projects.starterPrompts": {
    params: ProjectIdPath;
    input: StarterPromptsQuery;
    output: StarterPrompts;
    error: ApiError;
  };
  "projects.terminals.close": {
    params: TerminalPath;
    input: null;
    output: Acknowledged;
    error: ApiError;
  };
  "projects.uiState.get": {
    params: UiStateProject;
    input: null;
    output: WorkspaceState | null;
    error: ApiError;
  };
  "projects.uiState.set": {
    params: UiStateProject;
    input: WorkspaceState;
    output: WorkspaceState;
    error: ApiError;
  };
  "projects.update": {
    params: ProjectIdPath;
    input: UpdateProjectReq;
    output: ProjectOutput;
    error: ApiError;
  };
  "projects.updateSettings": {
    params: ProjectIdPath;
    input: ProjectSettingsEdit;
    output: ProjectSettings;
    error: ApiError;
  };
  "projects.workingTree": {
    params: ProjectIdPath;
    input: null;
    output: WorkingTree;
    error: ApiError;
  };
  "remote.addHost": {
    params: null;
    input: AddRemoteHostReq;
    output: HostAdded;
    error: ApiError;
  };
  "remote.createSession": {
    params: null;
    input: CreateRemoteSessionReq;
    output: OpenedSession;
    error: ApiError;
  };
  "remote.disconnect": {
    params: RemoteSessionPath;
    input: null;
    output: RemoteSessionInfo;
    error: ApiError;
  };
  "remote.hosts": {
    params: null;
    input: null;
    output: RemoteHosts;
    error: ApiError;
  };
  "remote.reconnect": {
    params: RemoteSessionPath;
    input: null;
    output: RemoteSessionInfo;
    error: ApiError;
  };
  "remote.removeHost": {
    params: HostPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "remote.session": {
    params: RemoteSessionPath;
    input: null;
    output: RemoteSessionInfo;
    error: ApiError;
  };
  "remote.sessions": {
    params: null;
    input: null;
    output: RemoteSessions;
    error: ApiError;
  };
  "remote.updateHost": {
    params: HostPath;
    input: AddSshHostReq;
    output: RemoteHostUpdated;
    error: ApiError;
  };
  "runs.abandon": {
    params: RunPath;
    input: null;
    output: ApiRun;
    error: ApiError;
  };
  "runs.byProject": {
    params: ProjectIdPath;
    input: ProjectRunsQuery;
    output: ProjectRunList;
    error: ApiError;
  };
  "runs.cancel": {
    params: RunPath;
    input: CancelRunReq | null;
    output: CancelledRun;
    error: ApiError;
  };
  "runs.cleanup": {
    params: RunPath;
    input: null;
    output: CleanupAck;
    error: ApiError;
  };
  "runs.create": {
    params: null;
    input: ExpRunArgs;
    output: LaunchedRun;
    error: ApiError;
  };
  "runs.diff": {
    params: RunPath;
    input: null;
    output: DiffView;
    error: ApiError;
  };
  "runs.flag": {
    params: RunPath;
    input: FlagRequest;
    output: FlagChosen;
    error: ApiError;
  };
  "runs.get": {
    params: RunPath;
    input: null;
    output: RunView;
    error: ApiError;
  };
  "runs.list": {
    params: null;
    input: Filter;
    output: RunRows;
    error: ApiError;
  };
  "runs.log": {
    params: RunPath;
    input: LogQuery;
    output: RunLogPage;
    error: RunError;
  };
  "runs.logs": {
    params: RunPath;
    input: LogsQuery;
    output: LogChunk;
    error: ApiError;
  };
  "runs.look": {
    params: RunPath;
    input: null;
    output: LookStarted;
    error: RunError;
  };
  "runs.readLog": {
    params: RunPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "runs.revise": {
    params: RunPath;
    input: ReviseRequest;
    output: Revised;
    error: ApiError;
  };
  "runs.tensorboard": {
    params: RunPath;
    input: null;
    output: RunDir;
    error: ApiError;
  };
  "search": {
    params: null;
    input: SearchRequest;
    output: SearchPage;
    error: ApiError;
  };
  "settings.addOpenresearchSshKey": {
    params: null;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "settings.addSshHost": {
    params: null;
    input: AddSshHostReq;
    output: HostAdded;
    error: ApiError;
  };
  "settings.bugReports.get": {
    params: null;
    input: null;
    output: BugReportSettings;
    error: ApiError;
  };
  "settings.bugReports.set": {
    params: null;
    input: BugReportSettings;
    output: BugReportSettings;
    error: ApiError;
  };
  "settings.compute": {
    params: null;
    input: ComputeSettingsQuery;
    output: ComputeSettings;
    error: ApiError;
  };
  "settings.dataDir.get": {
    params: null;
    input: null;
    output: DataDirSettings;
    error: ApiError;
  };
  "settings.dataDir.move": {
    params: null;
    input: DataDirReq;
    output: MoveStarted;
    error: ApiError;
  };
  "settings.dataDir.set": {
    params: null;
    input: DataDirReq;
    output: DataDirSettings;
    error: ApiError;
  };
  "settings.dataDir.validate": {
    params: null;
    input: DataDirReq;
    output: DataDirValidation;
    error: ApiError;
  };
  "settings.env.delete": {
    params: EnvVarKey;
    input: EnvQuery;
    output: EnvSettings;
    error: ApiError;
  };
  "settings.env.get": {
    params: null;
    input: EnvQuery;
    output: EnvSettings;
    error: ApiError;
  };
  "settings.env.set": {
    params: null;
    input: SetEnvVarReq;
    output: EnvSettings;
    error: ApiError;
  };
  "settings.git.get": {
    params: null;
    input: null;
    output: GitSettings;
    error: ApiError;
  };
  "settings.git.set": {
    params: null;
    input: SetGitSettingsReq;
    output: GitSettings;
    error: ApiError;
  };
  "settings.hf": {
    params: null;
    input: null;
    output: HfSettings;
    error: ApiError;
  };
  "settings.instructions.get": {
    params: null;
    input: null;
    output: Instructions;
    error: ApiError;
  };
  "settings.instructions.save": {
    params: null;
    input: SaveInstructionsReq;
    output: Instructions;
    error: SaveFileError;
  };
  "settings.k8s": {
    params: null;
    input: null;
    output: K8sSettings;
    error: ApiError;
  };
  "settings.kaggle": {
    params: null;
    input: null;
    output: KaggleSettings;
    error: ApiError;
  };
  "settings.litSources.effective": {
    params: null;
    input: null;
    output: DisabledLitSources;
    error: ApiError;
  };
  "settings.litSources.get": {
    params: null;
    input: null;
    output: LitSourcesSettings;
    error: ApiError;
  };
  "settings.litSources.set": {
    params: null;
    input: LitSourcesSettings;
    output: LitSourcesSettings;
    error: ApiError;
  };
  "settings.local": {
    params: null;
    input: null;
    output: LocalHardware;
    error: ApiError;
  };
  "settings.modal": {
    params: null;
    input: null;
    output: ModalSettings;
    error: ApiError;
  };
  "settings.network": {
    params: null;
    input: null;
    output: PublicNetwork;
    error: ApiError;
  };
  "settings.openresearch": {
    params: null;
    input: null;
    output: OpenResearchSettings;
    error: ApiError;
  };
  "settings.profile.get": {
    params: null;
    input: null;
    output: ResearchProfile;
    error: ApiError;
  };
  "settings.profile.set": {
    params: null;
    input: SetProfileReq;
    output: ResearchProfile;
    error: ApiError;
  };
  "settings.projects.get": {
    params: null;
    input: null;
    output: ProjectDefaultsSettings;
    error: ApiError;
  };
  "settings.projects.set": {
    params: null;
    input: SetProjectDefaultsReq;
    output: ProjectDefaultsSettings;
    error: ApiError;
  };
  "settings.ray": {
    params: null;
    input: null;
    output: RaySettings;
    error: ApiError;
  };
  "settings.rayPreflight": {
    params: null;
    input: RayPreflightReq;
    output: RayPreflight;
    error: ApiError;
  };
  "settings.removeSshHost": {
    params: HostPath;
    input: null;
    output: OkReply;
    error: ApiError;
  };
  "settings.runEngine": {
    params: null;
    input: null;
    output: RunEngine;
    error: ApiError;
  };
  "settings.saveSsh": {
    params: null;
    input: SaveSshSettingsReq;
    output: OkReply;
    error: ApiError;
  };
  "settings.saveSshConfig": {
    params: null;
    input: SaveSshConfigReq;
    output: OkReply;
    error: ApiError;
  };
  "settings.setComputeDefault": {
    params: null;
    input: SetComputeDefaultReq;
    output: ComputeSettings;
    error: ApiError;
  };
  "settings.setHf": {
    params: null;
    input: SetHfTokenReq;
    output: HfSettings;
    error: ApiError;
  };
  "settings.setHfNamespace": {
    params: null;
    input: SetHfNamespaceReq;
    output: HfSettings;
    error: ApiError;
  };
  "settings.setK8s": {
    params: null;
    input: SetK8sSettingsReq;
    output: K8sSettings;
    error: ApiError;
  };
  "settings.setKaggle": {
    params: null;
    input: KaggleChange;
    output: KaggleSettings;
    error: ApiError;
  };
  "settings.setModal": {
    params: null;
    input: SetModalTokenReq;
    output: SavedModalToken;
    error: ApiError;
  };
  "settings.setRay": {
    params: null;
    input: SetRaySettingsReq;
    output: RaySettings;
    error: ApiError;
  };
  "settings.setRunEngine": {
    params: null;
    input: null;
    output: RunEngine;
    error: ApiError;
  };
  "settings.setSlurm": {
    params: null;
    input: SetSlurmSettingsReq;
    output: SlurmSettings;
    error: SlurmSaveError;
  };
  "settings.setTinker": {
    params: null;
    input: SetTinkerKeyReq;
    output: TinkerSettings;
    error: ApiError;
  };
  "settings.setVercel": {
    params: null;
    input: SetVercelReq;
    output: VercelSettings;
    error: ApiError;
  };
  "settings.slurm": {
    params: null;
    input: null;
    output: SlurmSettings;
    error: ApiError;
  };
  "settings.slurmPreflight": {
    params: null;
    input: SlurmPreflightReq;
    output: SlurmPreflight;
    error: ApiError;
  };
  "settings.ssh": {
    params: null;
    input: null;
    output: SshSettings;
    error: ApiError;
  };
  "settings.sshConfig": {
    params: null;
    input: null;
    output: SshConfigFile;
    error: ApiError;
  };
  "settings.sshDefault": {
    params: null;
    input: SaveSshDefaultReq;
    output: OkReply;
    error: ApiError;
  };
  "settings.sshMaster": {
    params: null;
    input: SshPreflightReq;
    output: MasterStatus;
    error: ApiError;
  };
  "settings.sshPreflight": {
    params: null;
    input: SshPreflightReq;
    output: SshPreflight;
    error: ApiError;
  };
  "settings.telemetry.get": {
    params: null;
    input: null;
    output: TelemetrySettings;
    error: ApiError;
  };
  "settings.telemetry.set": {
    params: null;
    input: SetTelemetryReq;
    output: TelemetrySettings;
    error: ApiError;
  };
  "settings.tinker": {
    params: null;
    input: null;
    output: TinkerSettings;
    error: ApiError;
  };
  "settings.uiState.get": {
    params: null;
    input: null;
    output: UiState;
    error: ApiError;
  };
  "settings.uiState.set": {
    params: null;
    input: SetUiStateReq;
    output: UiState;
    error: ApiError;
  };
  "settings.vercel": {
    params: null;
    input: null;
    output: VercelSettings;
    error: ApiError;
  };
  "settings.vercelScopes": {
    params: null;
    input: VercelScopesReq;
    output: VercelScopes;
    error: ApiError;
  };
  "sharedProjects.get": {
    params: SlugPath;
    input: null;
    output: PublishedProjectOutput;
    error: ApiError;
  };
  "skills.get": {
    params: SkillNamePath;
    input: SkillsQ;
    output: SkillContent;
    error: ApiError;
  };
  "skills.list": {
    params: null;
    input: SkillsQ;
    output: SkillList;
    error: ApiError;
  };
  "sshService.activeRuns": {
    params: null;
    input: null;
    output: ActiveRuns;
    error: ApiError;
  };
  "swarms.answerQuestion": {
    params: SwarmQuestionPath;
    input: AnswerQuestionBody;
    output: AnsweredQuestion;
    error: ApiError;
  };
  "swarms.checkin": {
    params: SwarmPath;
    input: CheckinControlBody;
    output: SwarmDetail;
    error: ApiError;
  };
  "swarms.control": {
    params: SwarmPath;
    input: ControlSwarmBody;
    output: SwarmDetail;
    error: ApiError;
  };
  "swarms.create": {
    params: SwarmPath;
    input: CreateSwarmBody;
    output: SwarmDetail;
    error: ApiError;
  };
  "swarms.get": {
    params: SwarmPath;
    input: null;
    output: SwarmDetail;
    error: ApiError;
  };
  "swarms.list": {
    params: SwarmPath;
    input: null;
    output: SwarmList;
    error: ApiError;
  };
  "swarms.markRead": {
    params: SwarmPath;
    input: MarkReadBody;
    output: OkReply;
    error: ApiError;
  };
  "swarms.post": {
    params: SwarmPath;
    input: CreatePostBody;
    output: PostReply;
    error: ApiError;
  };
  "swarms.switchMemberAgent": {
    params: SwarmMemberPath;
    input: SwitchMemberAgentBody;
    output: SwarmDetail;
    error: ApiError;
  };
  "system.metrics": {
    params: null;
    input: null;
    output: MachineUsage;
    error: ApiError;
  };
  "telemetry.event": {
    params: null;
    input: UiEventReq;
    output: Acknowledged;
    error: ApiError;
  };
  "telemetry.locale": {
    params: null;
    input: DashboardLocale;
    output: DashboardLocale;
    error: ApiError;
  };
  "trackio.metrics": {
    params: null;
    input: MetricsRequest;
    output: MetricsAnswer;
    error: ApiError;
  };
  "trackio.preflight": {
    params: null;
    input: null;
    output: TrackioPreflight;
    error: ApiError;
  };
  "trackio.projectRuns": {
    params: ProjectIdPath;
    input: null;
    output: ProjectRuns;
    error: ApiError;
  };
  "trackio.runMetrics": {
    params: TrackioRunPath;
    input: null;
    output: RunMetrics;
    error: ApiError;
  };
  "update.apply": {
    params: null;
    input: null;
    output: UpdateStatus;
    error: ApiError;
  };
  "update.auto": {
    params: null;
    input: SetAutoUpdateReq;
    output: UpdateStatus;
    error: ApiError;
  };
  "update.channel": {
    params: null;
    input: SetUpdateChannelReq;
    output: UpdateStatus;
    error: ApiError;
  };
  "update.installCli": {
    params: null;
    input: InstallCliReq;
    output: InstalledCli;
    error: ApiError;
  };
  "update.notes": {
    params: null;
    input: null;
    output: BuildNotes | null;
    error: ApiError;
  };
  "update.restart": {
    params: null;
    input: RestartReq | null;
    output: Restarting;
    error: ApiError;
  };
  "update.status": {
    params: null;
    input: null;
    output: UpdateStatus;
    error: ApiError;
  };
  "usage.antigravityInvocation": {
    params: null;
    input: AntigravityInvocation;
    output: InvocationRecorded;
    error: ApiError;
  };
  "usage.get": {
    params: null;
    input: UsageQuery2;
    output: UsageReport;
    error: ApiError;
  };
  "usage.limit.clear": {
    params: null;
    input: ClearLimitRequest;
    output: Acknowledged;
    error: ApiError;
  };
  "usage.refresh": {
    params: null;
    input: UsageQuery2;
    output: UsageReport;
    error: ApiError;
  };
  "usage.reset": {
    params: null;
    input: ResetRequest;
    output: UsageReset;
    error: ApiError;
  };
  "userSkills.delete": {
    params: null;
    input: DeleteByNameQ;
    output: Done;
    error: ApiError;
  };
  "userSkills.get": {
    params: SkillNamePath;
    input: null;
    output: SkillContent;
    error: ApiError;
  };
  "userSkills.list": {
    params: null;
    input: null;
    output: UserSkillList;
    error: ApiError;
  };
  "userSkills.update": {
    params: SkillNamePath;
    input: UpdateSkillReq;
    output: SavedUserSkill;
    error: ApiError;
  };
  "userSkills.upload": {
    params: null;
    input: UploadSkillReq;
    output: SavedUserSkill;
    error: ApiError;
  };
}

export const dashboardProtocol = 11;

export const restartRefused = "OpenResearch can't restart yet:";

export const commands = {
  "account.openresearch": { method: "GET", path: "/api/account/openresearch" },
  "account.openresearch.logout": { method: "POST", path: "/api/settings/openresearch/logout" },
  "agent.status": { method: "GET", path: "/api/agent/status" },
  "agentProfiles.create": { method: "POST", path: "/api/agent-profiles" },
  "agentProfiles.delete": { method: "DELETE", path: "/api/agent-profiles/{id}" },
  "agentProfiles.setKey": { method: "PUT", path: "/api/agent-profiles/{id}/key" },
  "agentProfiles.setKeyFromEnv": { method: "PUT", path: "/api/agent-profiles/{id}/key/from-env" },
  "agents.edit": { method: "PATCH", path: "/api/agents/{key}" },
  "alphaxiv.folders": { method: "GET", path: "/api/alphaxiv/folders" },
  "alphaxiv.me": { method: "GET", path: "/api/alphaxiv/me" },
  "alphaxiv.papers": { method: "GET", path: "/api/alphaxiv/papers" },
  "announcement.dismiss": { method: "POST", path: "/api/announcement/dismiss" },
  "announcement.get": { method: "GET", path: "/api/announcement" },
  "appWindow.get": { method: "GET", path: "/api/app-window" },
  "appWindow.quit": { method: "POST", path: "/api/app-window/quit" },
  "artifacts.delete": { method: "DELETE", path: "/api/projects/{id}/files" },
  "artifacts.list": { method: "GET", path: "/api/projects/{id}/files" },
  "artifacts.manage": { method: "PATCH", path: "/api/projects/{id}/files" },
  "artifacts.reveal": { method: "POST", path: "/api/projects/{id}/files/reveal" },
  "artifacts.write": { method: "PUT", path: "/api/projects/{id}/files" },
  "chats.activeRuns": { method: "GET", path: "/api/chat/active-runs" },
  "chats.cancelProjectMove": { method: "DELETE", path: "/api/chat/sessions/{id}/project" },
  "chats.citedMessage": { method: "GET", path: "/api/chat/messages/{cited}" },
  "chats.compact": { method: "POST", path: "/api/chat/sessions/{id}/compact" },
  "chats.configure": { method: "POST", path: "/api/chat/sessions/{id}/configuration" },
  "chats.create": { method: "POST", path: "/api/chat/sessions" },
  "chats.delete": { method: "DELETE", path: "/api/chat/sessions/{id}" },
  "chats.dismissShownRun": { method: "POST", path: "/api/chat/sessions/{id}/shown-runs/{run_id}/dismiss" },
  "chats.endResearch": { method: "POST", path: "/api/chat/sessions/{id}/end-research" },
  "chats.experiments": { method: "GET", path: "/api/chat/sessions/{id}/experiments" },
  "chats.fork": { method: "POST", path: "/api/chat/sessions/{id}/fork" },
  "chats.get": { method: "GET", path: "/api/chat/sessions/{id}" },
  "chats.interrupt": { method: "POST", path: "/api/chat/sessions/{id}/interrupt" },
  "chats.list": { method: "GET", path: "/api/chat/sessions" },
  "chats.litSources.get": { method: "GET", path: "/api/chat/sessions/{id}/lit-sources" },
  "chats.litSources.set": { method: "PUT", path: "/api/chat/sessions/{id}/lit-sources" },
  "chats.messages": { method: "GET", path: "/api/chat/sessions/{id}/messages" },
  "chats.moveToProject": { method: "POST", path: "/api/chat/sessions/{id}/project" },
  "chats.native.import": { method: "POST", path: "/api/chat/native-sessions/import" },
  "chats.native.list": { method: "GET", path: "/api/chat/native-sessions" },
  "chats.openSide": { method: "POST", path: "/api/chat/sessions/{id}/side" },
  "chats.queue.cancel": { method: "DELETE", path: "/api/chat/sessions/{id}/queue/{itemId}" },
  "chats.queue.edit": { method: "PATCH", path: "/api/chat/sessions/{id}/queue/{itemId}" },
  "chats.queue.retry": { method: "POST", path: "/api/chat/sessions/{id}/queue/{itemId}" },
  "chats.queue.steer": { method: "POST", path: "/api/chat/sessions/{id}/queue/{itemId}/steer" },
  "chats.recoverTurn": { method: "POST", path: "/api/chat/sessions/{id}/turns/{turnId}/recover" },
  "chats.respond": { method: "POST", path: "/api/chat/sessions/{id}/respond" },
  "chats.resume": { method: "POST", path: "/api/chat/sessions/{id}/resume" },
  "chats.selectBranch": { method: "POST", path: "/api/chat/sessions/{id}/branch" },
  "chats.send": { method: "POST", path: "/api/chat/sessions/{id}/message" },
  "chats.setLimitTimer": { method: "POST", path: "/api/chat/sessions/{id}/limit-timer" },
  "chats.shell": { method: "POST", path: "/api/chat/sessions/{id}/shell" },
  "chats.shownRuns": { method: "GET", path: "/api/chat/shown-runs" },
  "chats.startResearch": { method: "POST", path: "/api/chat/sessions/{id}/start-research" },
  "chats.stopAndArchive": { method: "POST", path: "/api/chat/sessions/{id}/stop-and-archive" },
  "chats.stopBackground": { method: "POST", path: "/api/chat/sessions/{id}/background/{task}/stop" },
  "chats.stopResearch": { method: "POST", path: "/api/chat/sessions/{id}/stop-research" },
  "chats.subagent": { method: "GET", path: "/api/chat/sessions/{id}/subagent" },
  "chats.submission": { method: "GET", path: "/api/chat/sessions/{id}/submissions/{client_id}" },
  "chats.swarm": { method: "GET", path: "/api/chat/sessions/{id}/swarm" },
  "chats.takeOver": { method: "POST", path: "/api/chat/sessions/{id}/takeover" },
  "chats.update": { method: "PATCH", path: "/api/chat/sessions/{id}" },
  "chats.worktree": { method: "GET", path: "/api/chat/sessions/{id}/worktree" },
  "compute.check": { method: "POST", path: "/api/compute/{action}" },
  "compute.configure": { method: "POST", path: "/api/compute/configure/{backend}" },
  "compute.gpus": { method: "GET", path: "/api/compute/gpus" },
  "compute.hosts": { method: "GET", path: "/api/compute/hosts" },
  "compute.retryHost": { method: "POST", path: "/api/compute/hosts/{alias}/retry" },
  "compute.usage": { method: "GET", path: "/api/compute/usage" },
  "experiments.archive": { method: "PATCH", path: "/api/experiments/{id}/archive" },
  "experiments.commitDiff": { method: "GET", path: "/api/experiments/{id}/commits/{sha}/diff" },
  "experiments.commits": { method: "GET", path: "/api/experiments/{id}/commits" },
  "experiments.create": { method: "POST", path: "/api/projects/{id}/experiments" },
  "experiments.delete": { method: "DELETE", path: "/api/experiments/{id}" },
  "experiments.diff": { method: "GET", path: "/api/experiments/{id}/diff" },
  "experiments.estimate": { method: "POST", path: "/api/experiments/{id}/estimate" },
  "experiments.get": { method: "GET", path: "/api/experiments/{id}" },
  "experiments.list": { method: "GET", path: "/api/projects/{id}/experiments" },
  "experiments.status": { method: "GET", path: "/api/experiments/{id}/status" },
  "experiments.update": { method: "PATCH", path: "/api/experiments/{id}" },
  "experiments.wake": { method: "POST", path: "/api/experiments/{id}/wake" },
  "fileManager": { method: "GET", path: "/api/file-manager" },
  "files.absolute": { method: "GET", path: "/api/files/abs" },
  "files.get": { method: "GET", path: "/api/projects/{id}/file" },
  "files.manage": { method: "PATCH", path: "/api/projects/{id}/file" },
  "files.open": { method: "POST", path: "/api/projects/{id}/file/open" },
  "files.reveal": { method: "POST", path: "/api/projects/{id}/file/reveal" },
  "files.write": { method: "PUT", path: "/api/projects/{id}/file" },
  "git.install": { method: "POST", path: "/api/git/install" },
  "github.account": { method: "GET", path: "/api/github/account" },
  "github.organizations": { method: "GET", path: "/api/github/organizations" },
  "github.projectRepoPreview": { method: "GET", path: "/api/github/project-repo-preview" },
  "github.repoAccess": { method: "GET", path: "/api/github/repo-access" },
  "harnesses.acp.create": { method: "POST", path: "/api/harnesses/acp" },
  "harnesses.acp.delete": { method: "DELETE", path: "/api/harnesses/acp/{id}" },
  "harnesses.acp.list": { method: "GET", path: "/api/harnesses/acp" },
  "harnesses.acp.presets": { method: "GET", path: "/api/harnesses/acp/presets" },
  "harnesses.acp.saveKey": { method: "PUT", path: "/api/harnesses/acp/{id}/key" },
  "harnesses.acp.test": { method: "POST", path: "/api/harnesses/acp/test" },
  "harnesses.acp.update": { method: "PUT", path: "/api/harnesses/acp/{id}" },
  "harnesses.claude.allowRootFullAccess": { method: "POST", path: "/api/harnesses/claude-code/root-full-access" },
  "harnesses.install.remove": { method: "DELETE", path: "/api/harnesses/{id}/install" },
  "harnesses.list": { method: "GET", path: "/api/harnesses" },
  "harnesses.setup.commands": { method: "GET", path: "/api/harnesses/setup/commands" },
  "harnesses.snapshot": { method: "GET", path: "/api/harnesses/{id}/snapshot" },
  "headless.stopIfIdle": { method: "POST", path: "/api/headless/stop-if-idle" },
  "health": { method: "GET", path: "/api/health" },
  "instances.list": { method: "GET", path: "/api/instances" },
  "latex.compile": { method: "POST", path: "/api/projects/{id}/file/latex" },
  "latex.engine": { method: "GET", path: "/api/latex/engine" },
  "latexTemplates.delete": { method: "DELETE", path: "/api/latex-templates" },
  "latexTemplates.list": { method: "GET", path: "/api/latex-templates" },
  "latexTemplates.upload": { method: "POST", path: "/api/latex-templates" },
  "localModels.check": { method: "POST", path: "/api/local-models/{id}/check" },
  "localModels.connect": { method: "POST", path: "/api/local-models" },
  "localModels.discover": { method: "POST", path: "/api/local-models/discover" },
  "localModels.list": { method: "GET", path: "/api/local-models" },
  "localModels.remove": { method: "DELETE", path: "/api/local-models/{id}" },
  "modelFeed": { method: "GET", path: "/api/model-feed" },
  "onboarding.complete": { method: "POST", path: "/api/onboarding/complete" },
  "opencode.foundProviders.remove": { method: "DELETE", path: "/api/opencode/found-providers/{id}" },
  "opencode.integrations": { method: "GET", path: "/api/opencode/integrations" },
  "opencode.providers.add": { method: "POST", path: "/api/opencode/providers" },
  "opencode.providers.addFromEnv": { method: "POST", path: "/api/opencode/providers/from-env" },
  "opencode.providers.list": { method: "GET", path: "/api/opencode/providers" },
  "opencode.providers.remove": { method: "DELETE", path: "/api/opencode/providers/{id}" },
  "opencode.providers.replaceKey": { method: "PUT", path: "/api/opencode/providers/{id}/key" },
  "opencode.signIn.cancel": { method: "DELETE", path: "/api/opencode/sign-in/{attempt}" },
  "opencode.signIn.code": { method: "POST", path: "/api/opencode/sign-in/{attempt}/code" },
  "opencode.signIn.start": { method: "POST", path: "/api/opencode/sign-in" },
  "opencode.signIn.status": { method: "GET", path: "/api/opencode/sign-in/{attempt}" },
  "operations.get": { method: "GET", path: "/api/operations/{id}" },
  "overleaf.deleteSession": { method: "DELETE", path: "/api/overleaf/session" },
  "overleaf.deleteToken": { method: "DELETE", path: "/api/overleaf/token" },
  "overleaf.importSession": { method: "POST", path: "/api/overleaf/session/import" },
  "overleaf.link": { method: "GET", path: "/api/projects/{id}/file/overleaf" },
  "overleaf.linkProject": { method: "POST", path: "/api/projects/{id}/file/overleaf" },
  "overleaf.setSession": { method: "POST", path: "/api/overleaf/session" },
  "overleaf.setToken": { method: "POST", path: "/api/overleaf/token" },
  "overleaf.settings": { method: "GET", path: "/api/overleaf/settings" },
  "overleaf.startLive": { method: "POST", path: "/api/projects/{id}/file/overleaf/live" },
  "overleaf.status": { method: "GET", path: "/api/projects/{id}/file/overleaf/status" },
  "overleaf.stopLive": { method: "DELETE", path: "/api/projects/{id}/file/overleaf/live" },
  "overleaf.sync": { method: "POST", path: "/api/projects/{id}/file/overleaf/sync" },
  "overleaf.unlink": { method: "DELETE", path: "/api/projects/{id}/file/overleaf" },
  "papers.resolve": { method: "GET", path: "/api/papers/resolve" },
  "papers.search": { method: "GET", path: "/api/papers/search" },
  "pendingWork.get": { method: "GET", path: "/api/pending-work" },
  "projectPath.pick": { method: "POST", path: "/api/project-path/pick" },
  "projectPath.status": { method: "GET", path: "/api/project-path/status" },
  "projects.activity": { method: "GET", path: "/api/projects/activity" },
  "projects.codeTree": { method: "GET", path: "/api/projects/{id}/code-tree" },
  "projects.create": { method: "POST", path: "/api/projects" },
  "projects.createScratch": { method: "POST", path: "/api/projects/scratch" },
  "projects.delete": { method: "DELETE", path: "/api/projects/{id}" },
  "projects.get": { method: "GET", path: "/api/projects/{id}" },
  "projects.git": { method: "GET", path: "/api/projects/{id}/git" },
  "projects.github.disable": { method: "POST", path: "/api/projects/{id}/github/disable" },
  "projects.github.enable": { method: "POST", path: "/api/projects/{id}/github" },
  "projects.github.push": { method: "POST", path: "/api/projects/{id}/github/push" },
  "projects.initGit": { method: "POST", path: "/api/projects/{id}/git/init" },
  "projects.link": { method: "GET", path: "/api/projects/{id}/publish" },
  "projects.list": { method: "GET", path: "/api/projects" },
  "projects.open": { method: "POST", path: "/api/projects/{id}/open" },
  "projects.prewarmStarterPrompts": { method: "POST", path: "/api/projects/starter-prompts/prewarm" },
  "projects.settings": { method: "GET", path: "/api/projects/{id}/settings" },
  "projects.starterPrompts": { method: "GET", path: "/api/projects/{id}/starter-prompts" },
  "projects.terminals.close": { method: "DELETE", path: "/api/projects/{id}/terminals/{terminal_id}" },
  "projects.uiState.get": { method: "GET", path: "/api/projects/{id}/ui-state" },
  "projects.uiState.set": { method: "POST", path: "/api/projects/{id}/ui-state" },
  "projects.update": { method: "PATCH", path: "/api/projects/{id}" },
  "projects.updateSettings": { method: "PATCH", path: "/api/projects/{id}/settings" },
  "projects.workingTree": { method: "GET", path: "/api/projects/{id}/working-tree" },
  "remote.addHost": { method: "POST", path: "/api/remote/hosts" },
  "remote.createSession": { method: "POST", path: "/api/remote/sessions" },
  "remote.disconnect": { method: "POST", path: "/api/remote/sessions/{id}/disconnect" },
  "remote.hosts": { method: "GET", path: "/api/remote/hosts" },
  "remote.reconnect": { method: "POST", path: "/api/remote/sessions/{id}/reconnect" },
  "remote.removeHost": { method: "DELETE", path: "/api/remote/hosts/{host}" },
  "remote.session": { method: "GET", path: "/api/remote/sessions/{id}" },
  "remote.sessions": { method: "GET", path: "/api/remote/sessions" },
  "remote.updateHost": { method: "PUT", path: "/api/remote/hosts/{host}" },
  "runs.abandon": { method: "POST", path: "/api/runs/{id}/abandon" },
  "runs.byProject": { method: "GET", path: "/api/projects/{id}/runs" },
  "runs.cancel": { method: "POST", path: "/api/runs/{id}/cancel" },
  "runs.cleanup": { method: "POST", path: "/api/runs/{id}/cleanup" },
  "runs.create": { method: "POST", path: "/api/runs" },
  "runs.diff": { method: "GET", path: "/api/runs/{id}/diff" },
  "runs.flag": { method: "POST", path: "/api/runs/{id}/flag" },
  "runs.get": { method: "GET", path: "/api/runs/{id}" },
  "runs.list": { method: "GET", path: "/api/runs" },
  "runs.log": { method: "GET", path: "/api/runs/{id}/log" },
  "runs.logs": { method: "GET", path: "/api/runs/{id}/logs" },
  "runs.look": { method: "POST", path: "/api/runs/{id}/look" },
  "runs.readLog": { method: "POST", path: "/api/runs/{id}/log/read" },
  "runs.revise": { method: "POST", path: "/api/runs/{id}/revise" },
  "runs.tensorboard": { method: "GET", path: "/api/runs/{id}/tensorboard" },
  "search": { method: "GET", path: "/api/search" },
  "settings.addOpenresearchSshKey": { method: "POST", path: "/api/settings/openresearch/ssh-key" },
  "settings.addSshHost": { method: "POST", path: "/api/settings/ssh/hosts" },
  "settings.bugReports.get": { method: "GET", path: "/api/settings/bug-reports" },
  "settings.bugReports.set": { method: "POST", path: "/api/settings/bug-reports" },
  "settings.compute": { method: "GET", path: "/api/settings/compute" },
  "settings.dataDir.get": { method: "GET", path: "/api/settings/data-dir" },
  "settings.dataDir.move": { method: "POST", path: "/api/settings/data-dir/move" },
  "settings.dataDir.set": { method: "POST", path: "/api/settings/data-dir" },
  "settings.dataDir.validate": { method: "POST", path: "/api/settings/data-dir/validate" },
  "settings.env.delete": { method: "DELETE", path: "/api/settings/env/{key}" },
  "settings.env.get": { method: "GET", path: "/api/settings/env" },
  "settings.env.set": { method: "POST", path: "/api/settings/env" },
  "settings.git.get": { method: "GET", path: "/api/settings/git" },
  "settings.git.set": { method: "POST", path: "/api/settings/git" },
  "settings.hf": { method: "GET", path: "/api/settings/hf" },
  "settings.instructions.get": { method: "GET", path: "/api/settings/instructions" },
  "settings.instructions.save": { method: "PUT", path: "/api/settings/instructions" },
  "settings.k8s": { method: "GET", path: "/api/settings/k8s" },
  "settings.kaggle": { method: "GET", path: "/api/settings/kaggle" },
  "settings.litSources.effective": { method: "GET", path: "/api/settings/lit-sources/effective" },
  "settings.litSources.get": { method: "GET", path: "/api/settings/lit-sources" },
  "settings.litSources.set": { method: "POST", path: "/api/settings/lit-sources" },
  "settings.local": { method: "GET", path: "/api/settings/local" },
  "settings.modal": { method: "GET", path: "/api/settings/modal" },
  "settings.network": { method: "GET", path: "/api/settings/network" },
  "settings.openresearch": { method: "GET", path: "/api/settings/openresearch" },
  "settings.profile.get": { method: "GET", path: "/api/settings/profile" },
  "settings.profile.set": { method: "POST", path: "/api/settings/profile" },
  "settings.projects.get": { method: "GET", path: "/api/settings/projects" },
  "settings.projects.set": { method: "POST", path: "/api/settings/projects" },
  "settings.ray": { method: "GET", path: "/api/settings/ray" },
  "settings.rayPreflight": { method: "POST", path: "/api/settings/ray/preflight" },
  "settings.removeSshHost": { method: "DELETE", path: "/api/settings/ssh/hosts/{host}" },
  "settings.runEngine": { method: "GET", path: "/api/settings/run-engine" },
  "settings.saveSsh": { method: "POST", path: "/api/settings/ssh" },
  "settings.saveSshConfig": { method: "PUT", path: "/api/settings/ssh/config" },
  "settings.setComputeDefault": { method: "POST", path: "/api/settings/compute/default" },
  "settings.setHf": { method: "POST", path: "/api/settings/hf" },
  "settings.setHfNamespace": { method: "POST", path: "/api/settings/hf/namespace" },
  "settings.setK8s": { method: "POST", path: "/api/settings/k8s" },
  "settings.setKaggle": { method: "POST", path: "/api/settings/kaggle" },
  "settings.setModal": { method: "POST", path: "/api/settings/modal" },
  "settings.setRay": { method: "POST", path: "/api/settings/ray" },
  "settings.setRunEngine": { method: "POST", path: "/api/settings/run-engine" },
  "settings.setSlurm": { method: "POST", path: "/api/settings/slurm" },
  "settings.setTinker": { method: "POST", path: "/api/settings/tinker" },
  "settings.setVercel": { method: "POST", path: "/api/settings/vercel" },
  "settings.slurm": { method: "GET", path: "/api/settings/slurm" },
  "settings.slurmPreflight": { method: "POST", path: "/api/settings/slurm/preflight" },
  "settings.ssh": { method: "GET", path: "/api/settings/ssh" },
  "settings.sshConfig": { method: "GET", path: "/api/settings/ssh/config" },
  "settings.sshDefault": { method: "POST", path: "/api/settings/ssh/default" },
  "settings.sshMaster": { method: "GET", path: "/api/settings/ssh/master" },
  "settings.sshPreflight": { method: "POST", path: "/api/settings/ssh/preflight" },
  "settings.telemetry.get": { method: "GET", path: "/api/settings/telemetry" },
  "settings.telemetry.set": { method: "POST", path: "/api/settings/telemetry" },
  "settings.tinker": { method: "GET", path: "/api/settings/tinker" },
  "settings.uiState.get": { method: "GET", path: "/api/settings/ui-state" },
  "settings.uiState.set": { method: "POST", path: "/api/settings/ui-state" },
  "settings.vercel": { method: "GET", path: "/api/settings/vercel" },
  "settings.vercelScopes": { method: "POST", path: "/api/settings/vercel/scopes" },
  "sharedProjects.get": { method: "GET", path: "/api/shared-projects/{slug}" },
  "skills.get": { method: "GET", path: "/api/skills/{name}" },
  "skills.list": { method: "GET", path: "/api/skills" },
  "sshService.activeRuns": { method: "GET", path: "/api/ssh-service/active-runs" },
  "swarms.answerQuestion": { method: "POST", path: "/api/swarms/{id}/questions/{question_id}/answer" },
  "swarms.checkin": { method: "POST", path: "/api/swarms/{id}/checkin" },
  "swarms.control": { method: "POST", path: "/api/swarms/{id}/control" },
  "swarms.create": { method: "POST", path: "/api/projects/{id}/swarms" },
  "swarms.get": { method: "GET", path: "/api/swarms/{id}" },
  "swarms.list": { method: "GET", path: "/api/projects/{id}/swarms" },
  "swarms.markRead": { method: "POST", path: "/api/swarms/{id}/read" },
  "swarms.post": { method: "POST", path: "/api/swarms/{id}/posts" },
  "swarms.switchMemberAgent": { method: "POST", path: "/api/swarms/{id}/members/{member_id}/agent" },
  "system.metrics": { method: "GET", path: "/api/system/metrics" },
  "telemetry.event": { method: "POST", path: "/api/telemetry/event" },
  "telemetry.locale": { method: "POST", path: "/api/telemetry/locale" },
  "trackio.metrics": { method: "POST", path: "/api/trackio/metrics" },
  "trackio.preflight": { method: "POST", path: "/api/settings/trackio/preflight" },
  "trackio.projectRuns": { method: "GET", path: "/api/trackio/projects/{id}/runs" },
  "trackio.runMetrics": { method: "GET", path: "/api/trackio/projects/{id}/runs/{run}/metrics" },
  "update.apply": { method: "POST", path: "/api/update/apply" },
  "update.auto": { method: "POST", path: "/api/update/auto" },
  "update.channel": { method: "POST", path: "/api/update/channel" },
  "update.installCli": { method: "POST", path: "/api/update/install-cli" },
  "update.notes": { method: "GET", path: "/api/update/notes" },
  "update.restart": { method: "POST", path: "/api/update/restart" },
  "update.status": { method: "GET", path: "/api/update" },
  "usage.antigravityInvocation": { method: "POST", path: "/api/usage/antigravity-invocations" },
  "usage.get": { method: "GET", path: "/api/usage" },
  "usage.limit.clear": { method: "POST", path: "/api/usage/limit/clear" },
  "usage.refresh": { method: "POST", path: "/api/usage/refresh", query: true },
  "usage.reset": { method: "POST", path: "/api/usage/reset" },
  "userSkills.delete": { method: "DELETE", path: "/api/user-skills" },
  "userSkills.get": { method: "GET", path: "/api/user-skills/{name}" },
  "userSkills.list": { method: "GET", path: "/api/user-skills" },
  "userSkills.update": { method: "PUT", path: "/api/user-skills/{name}" },
  "userSkills.upload": { method: "POST", path: "/api/user-skills" },
} as const;

export const apiPrefix = "/api/";

export interface Routes {
  "chat.attachments": { params: null; output: UploadedAttachment };
  "chat.attachments.name": { params: { name: string }; output: unknown };
  "events": { params: null; output: unknown };
  "events.ws": { params: null; output: unknown };
  "experiments.view": { params: { id: string }; output: unknown };
  "files.abs.raw": { params: null; output: unknown };
  "files.abs.view.path": { params: { path: string }; output: unknown };
  "harnesses.setup": { params: null; output: unknown };
  "headless.hand-off": { params: null; output: unknown };
  "pictures.content": { params: { machine: string; name: string; content: string }; output: unknown };
  "projects.import": { params: null; output: OperationAnswer };
  "projects.file.overleaf.upload": { params: { id: string }; output: unknown };
  "projects.file.raw": { params: { id: string }; output: unknown };
  "projects.files.file": { params: { id: string }; output: unknown };
  "projects.publish": { params: { id: string }; output: OperationAnswer };
  "projects.share": { params: { id: string }; output: unknown };
  "projects.terminal": { params: { id: string }; output: unknown };
  "projects.view.path": { params: { id: string; root: string; path: string }; output: unknown };
  "run-events": { params: null; output: unknown };
  "runs.media": { params: { id: string }; output: unknown };
  "runs.monitor": { params: { id: string }; output: unknown };
  "runs.view.chart": { params: { id: string }; output: unknown };
  "runs.view.check": { params: { id: string }; output: unknown };
  "runs.view.show": { params: { id: string }; output: unknown };
  "settings.alphaxiv.login": { params: null; output: unknown };
  "settings.commands.run": { params: null; output: unknown };
  "settings.openresearch.login": { params: null; output: unknown };
  "settings.ssh.connect": { params: null; output: unknown };
  "uploads.token": { params: { token: string }; output: unknown };
  "_orx.runtime": { params: null; output: RuntimeInfo };
  "_orx.install": { params: null; output: RemoteSessionInfo };
  "_orx.update": { params: null; output: RemoteSessionInfo };
  "_orx.reconnect": { params: null; output: RemoteSessionInfo };
  "_orx.start-host": { params: null; output: RemoteSessionInfo };
  "_orx.disconnect": { params: null; output: RemoteSessionInfo };
  "_orx.stop-host": { params: null; output: StopHostPreview };
}

export const routes = {
  "chat.attachments": "/api/chat/attachments",
  "chat.attachments.name": "/api/chat/attachments/{*name}",
  "events": "/api/events",
  "events.ws": "/api/events/ws",
  "experiments.view": "/api/experiments/{id}/view",
  "files.abs.raw": "/api/files/abs/raw",
  "files.abs.view.path": "/api/files/abs/view/{*path}",
  "harnesses.setup": "/api/harnesses/setup",
  "headless.hand-off": "/api/headless/hand-off",
  "pictures.content": "/api/pictures/{machine}/{name}/{content}",
  "projects.import": "/api/projects/import",
  "projects.file.overleaf.upload": "/api/projects/{id}/file/overleaf/upload",
  "projects.file.raw": "/api/projects/{id}/file/raw",
  "projects.files.file": "/api/projects/{id}/files/file",
  "projects.publish": "/api/projects/{id}/publish",
  "projects.share": "/api/projects/{id}/share",
  "projects.terminal": "/api/projects/{id}/terminal",
  "projects.view.path": "/api/projects/{id}/view/{root}/{*path}",
  "run-events": "/api/run-events",
  "runs.media": "/api/runs/{id}/media",
  "runs.monitor": "/api/runs/{id}/monitor",
  "runs.view.chart": "/api/runs/{id}/view/chart",
  "runs.view.check": "/api/runs/{id}/view/check",
  "runs.view.show": "/api/runs/{id}/view/show",
  "settings.alphaxiv.login": "/api/settings/alphaxiv/login",
  "settings.commands.run": "/api/settings/commands/run",
  "settings.openresearch.login": "/api/settings/openresearch/login",
  "settings.ssh.connect": "/api/settings/ssh/connect",
  "uploads.token": "/api/uploads/{token}",
  "_orx.runtime": "/_orx/runtime",
  "_orx.install": "/_orx/install",
  "_orx.update": "/_orx/update",
  "_orx.reconnect": "/_orx/reconnect",
  "_orx.start-host": "/_orx/start-host",
  "_orx.disconnect": "/_orx/disconnect",
  "_orx.stop-host": "/_orx/stop-host",
} as const;

export interface UiEventMap {
  "resync.required": Record<string, unknown>;
  "run.updated": { run: ApiRun };
  "run.monitor": unknown;
  "run.log": { runId: string; dataBase64: string; offset: number; generation?: string | null };
  "experiment.updated": { experiment: LocalExperiment };
  "project.updated": { project: ProjectView };
  "files.updated": { projectId: string };
  "host.updated": HostView;
  "chat.runs": Record<string, unknown>;
  "chat.session": { session: ChatSession };
  "chat.session.deleted": { sessionId: string };
  "chat.message": { sessionId: string; message: WireMessage };
  "chat.busy": { sessionId: string; busy: boolean };
  "chat.background": { sessionId: string };
  "chat.usage": { sessionId: string; usage?: ContextUsage | null };
  "chat.queued": { sessionId: string; items: QueuedMessage[] };
  "chat.branch": { sessionId: string; activeLeafId?: string | null };
  "chat.sidebar": { cards: SidebarCard[]; totals: SidebarTotals };
  "swarm.updated": { swarmId: string; sessionId: string; projectId: string; status: string };
  "harness.auth": { harness: string; authState: HarnessAuthState };
  "harness.catalog": Record<string, unknown>;
  "usage.changed": Record<string, unknown>;
  "datadir.move.progress": MoveProgress;
  "datadir.move.done": MoveOutcome;
  "datadir.move.error": { error: string };
  "update.status": UpdateStatus;
  "overleaf.live": { key: string; status: OverleafLiveStatus };
  "overleaf.pulled": { key: string; projectId: string; sessionId?: string | null; paths: string[] };
}

export const uiEventNames = ["resync.required","run.updated","run.monitor","run.log","experiment.updated","project.updated","files.updated","host.updated","chat.runs","chat.session","chat.session.deleted","chat.message","chat.busy","chat.background","chat.usage","chat.queued","chat.branch","chat.sidebar","swarm.updated","harness.auth","harness.catalog","usage.changed","datadir.move.progress","datadir.move.done","datadir.move.error","update.status","overleaf.live","overleaf.pulled"] as const;
