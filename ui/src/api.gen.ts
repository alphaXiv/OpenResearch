export type AbsoluteFileQuery = { path: string };

export type AccountFailure = { kind: AccountFailureKind; apiUrl: string; status?: number | null };

export type AccountFailureKind = "offline" | "server";

export type Acknowledged = { ok: boolean };

export type AcpHarnessInput = { name: string; executable: string; arguments?: string[] };

export type AddProvider = { provider: string; apiKey: string; name: string; icon?: unknown };

export type AgentKeyPath = { key: string };

export type AgentSpend = { harness: string; currency: string; dayMicros: number[]; unpriced: number };

export type AgentStatus = { running: boolean; port?: number | null; projectId?: string | null; sessionId?: string | null; model?: string | null };

export type AgentStatusReply = { running: boolean; agents: AgentStatus[] };

export type AlphaXivPapersQuery = { folder?: string | null; cursor?: string | null; search?: string | null };

export type Announcement = { id: string; message: string; link?: Link | null; until?: string | null };

export type AnnouncementView = { announcement?: Announcement | null };

export type AnswerQuestionBody = { answers?: string[]; note?: string | null };

export type AnsweredQuestion = { question: StoredSwarmQuestion };

export type AntigravityInvocation = { payload: unknown; executionId?: string | null };

export type ApiError = { error: string };

export type ArtifactEntry = { name: string; path: string; isDir: boolean; size: number; modifiedAt: number; presentation?: FilePresentation | null; children?: ArtifactEntry[] };

export type ArtifactPathQuery = { path: string };

export type ArtifactRevealReq = { path: string };

export type ArtifactsListing = { dir: string; entries: ArtifactEntry[]; truncated: boolean };

export type BackendSpend = { backend: string; currency: string; dayMicros: number[]; unpriced: number };

export type BackgroundTaskPath = { id: string; task: string };

export type BugReportSettings = { linear: boolean };

export type BuildNotes = { base: string; commits: string[] };

export type CancelChatProjectMoveQ = { requestedAt?: number | null };

export type Changes = { features: number; fixes: number; other: number };

export type ChatActiveRun = { sessionId: string; run: unknown; experimentName?: string | null };

export type ChatCompute = { runs: number; costMicros: number; currency: string; running: boolean; unpriced: number };

export type ChatLitSources = { disabledLitSources?: string[] | null };

export type ChatMessages = { messages: WireMessage[]; queued: unknown[]; activeLeafId?: string | null };

export type ChatProjectMove = { project: unknown; pending: boolean } | { pending: boolean };

export type ChatProjectReq = { name: string; path: string; project?: string | null; scratch?: boolean | null; proposal?: string | null };

export type ChatSessionDetail = { session: unknown; reportedModel?: string | null };

export type ChatSessionList = { sessions: unknown[]; next?: SidebarCursor | null; total: number; totals: SidebarTotals } | { sessions: unknown[] };

export type ChatShownRunsQuery = { includeFailures?: boolean };

export type ChatSpend = { agent: Cost[]; compute?: ChatCompute | null };

export type CheckedModels = { models: string[] };

export type CheckinControlBody = { action: string; intervalMs?: number | null };

export type CitedMessage = { projectId?: string | null; sessionId: string; messageId: string; harness?: string | null; preview: string };

export type CitedPath = { cited: string };

export type ClearLimitRequest = { harness: string; profile?: string | null };

export type CodeTree = { root: string; path?: string | null; branch?: string | null; entries: string[]; truncated: boolean };

export type CodeTreeQuery = { ref?: string | null; sessionId?: string | null };

export type CompileLatexReq = { path: string; sessionId?: string | null };

export type CompleteOnboardingReq = { profile?: string | null; harness: string; model?: string | null; permissionMode?: string | null; reasoningLevel?: string | null; researchAreas?: string[]; otherArea?: string | null; background?: string | null; papers?: ProfilePaper[] };

export type ComputeDefault = { backend: string; flavor?: string | null };

export type Connect = { name: string; icon?: unknown; baseUrl: string; apiKey?: string; model: string; contextWindow: number };

export type ConnectedModel = { model: string; created: boolean };

export type ContextUsage = { usedTokens: number; contextWindow?: number | null; compactAt?: number | null; cacheTtlSecs?: number | null; cacheWarmedAt?: number | null };

export type ControlSwarmBody = { action: string; reason?: string | null; extendMs?: number | null; clearTimeLimit?: boolean; spendLimitUsd?: number | null; clearSpendLimit?: boolean; computeSpendLimitUsd?: number | null; clearComputeSpendLimit?: boolean };

export type Cost = { micros: number; currency: string };

export type CreateAgentProfileReq = { harness: string; name: string; icon?: unknown };

export type CreateChatSessionReq = { profile?: string | null; projectId: string; harness?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean; reasoningLevel?: string | null; disabledLitSources?: string[] | null };

export type CreatePostBody = { body: string; replyTo?: number | null };

export type CreateProjectReq = { creationMode?: ProjectCreationMode | null; name: string; path: string; runCommand?: string | null; paperId?: string | null; cloneUrl?: string | null; createFolder?: boolean; requireNewFolder?: boolean; initializeGit?: boolean; githubSyncEnabled?: boolean | null; locale?: string | null; starterAgent?: StarterAgent | null };

export type CreateSwarmBody = { sessionId?: string | null; sourceSessionId?: string | null; title?: string | null; goal: string; config?: SwarmConfig; launchTurns?: boolean };

export type CreatedId = { id: string };

export type CreatedProject = { project: ProjectView; githubPublicationError?: string | null };

export type CurrentUser = { id: string; email: string; firstName?: string | null; lastName?: string | null; alphaxivUrl?: string | null };

export type DashboardLocale = { locale: string };

export type DataDirReq = { path: string };

export type DataDirSettings = { current: string; defaultPath: string; isDefault: boolean; source: DataDirSource };

export type DataDirSource = "env" | "config" | "xdg" | "default";

export type DataDirValidation = { ok: boolean; treeBytes: number; freeBytes?: number | null; sameFilesystem: boolean } | { ok: boolean; error: string };

export type DeleteByNameQ = { name: string };

export type DeleteProjectQuery = { deleteArtifacts?: boolean };

export type DemoSelection = { profile?: string | null; harness: string; model?: string | null; permissionMode?: string | null; reasoningLevel?: string | null };

export type DiscoveredModels = { models: string[]; ownedBy?: string | null };

export type DismissReq = { id: string };

export type Dismissed = { dismissed: boolean };

export type Done = { ok: boolean };

export type Edit = { name?: string | null; icon?: unknown; logo?: string | null };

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

export type ForkChatReq = { messageId: string; text?: string | null };

export type GitIdentity = { name?: string | null; email?: string | null; nameSource?: string | null; emailSource?: string | null };

export type GitRemote = { name: string; url: string };

export type GitSettings = { gitVersion?: string | null; userName?: string | null; userEmail?: string | null; ghInstalled: boolean; githubAuthenticated: boolean };

export type GithubAccess = { canPush: boolean };

export type GithubLogin = { login?: string | null };

export type GithubOrganizationList = { organizations: string[] };

export type GithubRepoName = { repo: string };

export type GlobalWorkspaceState = { lastLocation?: string | null; railOpen: boolean; panelWidth: number; railWidth?: number | null; experimentsView: ExperimentsView };

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

export type HarnessQuery = { refresh?: number | null; retry?: number | null; harness?: string | null };

export type HealthOutput = { ok: boolean; version: string; dashboardProtocol: number; instanceId?: string | null };

export type HomeView = "experiments" | "files" | "artifacts" | "terminal";

export type ImageAttachment = { mediaType: string; dataBase64: string; name?: string | null };

export type ImportNativeChatReq = { projectId: string; harness: string; nativeId: string; title?: string | null };

export type ImportOverleafSessionReq = { host?: string | null };

export type ImportedOverleafSession = { hasSession: boolean; source: string };

export type InstallCliReq = { force?: boolean };

export type InstalledCli = { link: string; dir: string; target: string; onPath: boolean; alreadyCurrent: boolean };

export type InvocationRecorded = Record<string, unknown>;

export type LatexCompiled = { ok: boolean; pdfPath?: string | null; engine: string; note?: string | null; hadErrors: boolean; log: string };

export type LatexEngineOutput = { engine?: string | null; hint?: string | null; installCommand?: string | null };

export type LatexTemplate = { name: string; entry: string; supportFiles: string[]; bytes: number; updatedAt: number };

export type LatexTemplateList = { templates: LatexTemplate[] };

export type LimitTimerReq = { stopped: boolean };

export type Link = { label: string; url: string };

export type LitSourcesSettings = { alphaxiv: boolean; openalex: boolean; biorxiv: boolean; pubmed: boolean };

export type ManageFileReq = { path: string; action: FileAction; newName?: string | null; sessionId?: string | null };

export type ManagedFile = { ok: boolean; path: string };

export type MarkReadBody = { postId: number };

export type MemberFailing = { cause?: FailureCause | null; resetsAt?: number | null };

export type MessagePhase = "commentary" | "final_answer";

export type MessageReply = { message: WireMessage };

export type MetricPoint = { step: number; value: number };

export type MetricSummary = { name: string; points: number; first: MetricPoint; last: MetricPoint; min: MetricPoint; max: MetricPoint; tailMean: number; series: MetricPoint[] };

export type MetricsAnswer = { runs: MetricsRunReport[] };

export type MetricsRequest = { runs: string[]; metrics: string[]; points: number };

export type MetricsRunReport = { report: RunMetrics; target: TrackioTarget };

export type ModelFeed = { featured: FeaturedModel[]; nudge?: ModelNudge | null; releases?: Record<string, string> };

export type ModelNudge = { id: string; model: string; kind: NudgeKind; until?: string | null; message?: string | null; colors: NudgeColors };

export type MoveOutcome = { path: string; oldPathLeft?: string | null };

export type MovePhase = "preparing" | "copying" | "verifying" | "finalizing";

export type MoveProgress = { phase: MovePhase; copiedBytes: number; totalBytes: number };

export type NativeChatView = { harness: string; nativeId: string; title?: string | null; cwd?: string | null; updatedAt: number };

export type NativeChats = { chats: NativeChatView[] };

export type NativeConfigurationInput = { optionId: string; value: string };

export type NativePermissionChoice = { id: string; label: string; kind: string };

export type NudgeColors = { from: string; to: string; icon?: string | null };

export type NudgeKind = "new" | "trial";

export type OkReply = { ok: boolean };

export type OnboardingCompletion = { project: unknown; selection: DemoSelection };

export type OpenCodeError = { error: string; code: UnlistedCode } | ApiError;

export type OpenCodeSignInCode = { code: string };

export type OpenProjectFileReq = { path: string; sessionId?: string | null };

export type OpenResearchAccount = { loggedIn: boolean; apiUrl?: string | null; user?: CurrentUser | null } | { failure: AccountFailure };

export type OpenSideChatReq = { agent?: StoredAgentSelection | null };

export type Operation = { phase: string; bytes: number; totalBytes?: number | null; result?: unknown; error?: string | null };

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

export type PickedFolder = { path?: string | null };

export type PlanCredits = { balance?: string | null; unlimited: boolean };

export type PlanError = { version: string; kind: "unsupported" } | { message: string; kind: "failed" };

export type PlanExtraUsage = { usedMicros: number; limitMicros?: number | null; currency: string };

export type PlanResets = { available: number; credits?: ResetCredit[] | null };

export type PlanUsage = { harness: string; profile?: string | null; plan?: string | null; account?: string | null; windows: PlanWindow[]; credits?: PlanCredits | null; extraUsage?: PlanExtraUsage | null; resets?: PlanResets | null; readAt?: string | null; error?: PlanError | null };

export type PlanWindow = { minutes?: number | null; model?: string | null; remainingPercent: number; resetsAt?: string | null };

export type PostReply = { post: StoredSwarmPost };

export type PrewarmStarterPromptsReq = { name: string; paperId?: string | null; path?: string | null; locale?: string | null; starterAgent?: StarterAgent | null };

export type Probe = { baseUrl: string; apiKey?: string };

export type ProfilePaper = { paperId: string; title?: string | null };

export type ProjectActivity = { projectId: string; activeAgents: number; totalAgents: number; runningExperiments: number; totalExperiments: number; lastMessageAt?: number | null; lastActivityAt: number };

export type ProjectActivityList = { activity: ProjectActivity[] };

export type ProjectCreationMode = "blank" | "folder" | "paper";

export type ProjectDefaultsSettings = { githubForNewProjects: boolean; githubDefaultPromptSeen: boolean; ghInstalled: boolean; githubAuthenticated: boolean };

export type ProjectDeleted = { ok: boolean; artifactsError?: string | null };

export type ProjectFileQuery = { path: string; sessionId?: string | null; ref?: string | null };

export type ProjectFileResponse = { path: string; content: string; truncated: boolean; binary: boolean; notFound: boolean; root: string; presentation: FilePresentation; version?: string | null };

export type ProjectGit = { path: string; gitVersion?: string | null; initialized: boolean; baselineBranch: string; currentBranch?: string | null; clean?: boolean | null; remotes: GitRemote[]; identity: GitIdentity; github: ProjectGithub };

export type ProjectGithub = { ghInstalled: boolean; authenticated: boolean; enabled: boolean; owner: string; repo: string; url?: string | null; syncStatus?: string | null };

export type ProjectIdPath = { id: string };

export type ProjectLink = { signedIn: boolean; sharedProject?: PublishedProject | null };

export type ProjectList = { projects: ProjectView[] };

export type ProjectOutput = { project: ProjectView };

export type ProjectPathStatusQ = { path?: string | null };

export type ProjectRepoPreviewQuery = { name: string };

export type ProjectRuns = { dashboardUrl?: string | null; project: string; runs: string[]; dashboardSign?: string | null };

export type ProjectSettings = { compute?: ComputeDefault | null; agent?: StoredAgentSelection | null; disabledLitSources?: string[] | null; slurm?: SlurmDefaults; k8sNamespace?: string | null };

export type ProjectSettingsEdit = { compute?: ComputeDefault | null; agent?: StoredAgentSelectionReq | null; disabledLitSources?: string[] | null; slurm?: SlurmDefaults | null; k8sNamespace?: string | null };

export type ProjectView = { id: string; name: string; slug: string; githubOwner: string; githubRepo: string; githubSyncEnabled: boolean; baselineBranch: string; repoPath: string; runCommand?: string | null; paperId?: string | null; icon?: unknown; proposal?: string | null; createdAt: number; updatedAt: number; artifactsDir: string; filesDir: string; path: string; githubEnabled: boolean; scratch: boolean; unnamed: boolean; githubUrl?: string | null };

export type ProjectWithGit = { project: ProjectView; git: ProjectGit };

export type PublicNetwork = { ip: string; isDatacenter?: boolean | null };

export type PublicProject = { slug: string; url: string; name: string; byteSize: number; publisher?: string | null };

export type PublishedProject = { id: string; slug: string; url: string; sourceProjectId: string; name: string; byteSize: number; publishedAt: string };

export type PublishedProjectOutput = { sharedProject: PublicProject };

export type QueueItemPath = { id: string; itemId: string };

export type QueueRemoved = { ok: boolean; removed: boolean };

export type QueueRetried = { ok: boolean; retried: boolean };

export type QueueSteered = { ok: boolean; steered: boolean };

export type RecoverChatReq = { action: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null };

export type ReleaseChannel = "stable" | "canary";

export type RemoveLocalModelQuery = { model?: string | null };

export type RepoAccessQuery = { owner: string; repo: string };

export type ReportEnabledReq = { enabled: boolean };

export type ReportModelReq = { same?: boolean; harness?: string | null; profile?: string | null; model?: string | null };

export type ReportReadReq = { version: number };

export type ReportRoute = { harness: string; profile?: string | null; model: string };

export type ReportRoutes = { models: ReportRoute[] };

export type RepositoryState = "notRepository" | "unborn" | "ready" | "detached" | "invalid";

export type ResearchProfile = { researchAreas?: string[]; otherArea?: string | null; background?: string | null; papers?: ProfilePaper[] };

export type ResetCredit = { id: string; title?: string | null; description?: string | null; expiresAt?: string | null };

export type ResetOutcome = "reset" | "nothingToReset" | "noCredit" | "alreadyRedeemed";

export type ResetRequest = { profile?: string | null; creditId?: string | null; attempt: string };

export type ResolvedPaper = { paperId: string; title?: string | null; authors?: string[]; publishedAt?: number | null; repoUrl?: string | null; repoStars?: number | null };

export type ResolvedPaperOutput = { paper: ResolvedPaper };

export type RespondReq = { promptId: string; approve?: boolean; resumeMode?: string | null; answers?: string[]; note?: string | null; annotations?: TextAnnotation[]; env?: EnvAnswer[] };

export type RestartReq = { stopAgents: boolean };

export type Restarting = { restarting: boolean; version: string };

export type RunBannerLevel = "line" | "strip";

export type RunMetrics = { run: string; project: string; dashboardUrl?: string | null; loggedSteps?: number | null; lastStep?: number | null; group?: string | null; config?: Record<string, unknown> | null; alerts: unknown[]; metrics: MetricSummary[]; otherMetrics: string[]; errors: string[] };

export type SaveFileError = ErrorDetail;

export type SaveOpenCodeKeyReq = { apiKey: string };

export type SavedLatexTemplate = { template: LatexTemplate };

export type SavedProjectFile = { ok: boolean; root: string; bytesWritten: number; version: string };

export type SavedUserSkill = { skill: UserSkillView };

export type Scope = "agent" | "project";

export type ScrollPosition = { top: number; left: number };

export type SearchHit = { sessionId: string; projectId: string; messageId: string; partId?: string | null; spawnPartId?: string | null; role: string; createdAt: number; chatTitle?: string | null; archived: boolean; onActiveBranch: boolean; snippet: string };

export type SearchPage = { hits: SearchHit[]; cursor?: string | null; requiresLongerQuery: boolean };

export type SearchRequest = { q: string; scope: SearchScope; sessionId?: string | null; projectId?: string | null; limit?: number | null; cursor?: string | null };

export type SearchScope = "chat" | "project" | "all";

export type SelectBranchReq = { leafId: string };

export type SendChatReq = { text: string; clientTurnId?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null; images?: ImageAttachment[]; annotations?: TextAnnotation[]; mode?: SendMode | null };

export type SendMessageResult = { turnId: string; queued: boolean; existing: boolean };

export type SendMode = "steer";

export type SessionExperimentRow = { experiment: unknown; projectName: string; currentRun?: unknown };

export type SessionExperiments = { experiments: SessionExperimentRow[] };

export type SessionPath = { id: string };

export type SessionReply = { session: unknown };

export type SessionSwarm = SwarmDetail | { swarm: null };

export type SessionWorktree = WorktreeChanges | { exists: boolean };

export type SessionsQuery = { projectId?: string | null; scope?: string | null; archived?: boolean | null; beforeUpdatedAt?: number | null; beforeId?: string | null };

export type SetAutoUpdateReq = { enabled: boolean };

export type SetEnvVarReq = { key: string; value?: string | null; description?: string | null; projectId?: string | null };

export type SetGitSettingsReq = { userName?: string | null; userEmail?: string | null };

export type SetOverleafSessionReq = { session: string; host?: string | null };

export type SetOverleafTokenReq = { token: string };

export type SetProfileReq = { researchAreas?: string[]; otherArea?: string | null; background?: string | null; papers?: ProfilePaper[] };

export type SetProjectDefaultsReq = { githubForNewProjects: boolean; githubDefaultPromptSeen?: boolean | null };

export type SetTelemetryReq = { enabled: boolean };

export type SetUiStateReq = { tourCompleted?: boolean | null; preferredAgent?: StoredAgentSelectionReq | null; workspace?: GlobalWorkspaceState | null; nestedDelegation?: boolean | null; opencodeFreeModels?: boolean | null; opencodeReviewModel?: string | null; favoriteModels?: string[] | null; hiddenModels?: string[] | null; hiddenAgents?: string[] | null; modelSectionOrder?: string[] | null; collapsedModelSections?: string[] | null; modelSightings?: unknown; runBanner?: string | null; runWatching?: boolean | null; statusForNewChats?: boolean | null; seenNudges?: string[] | null; machineIcon?: unknown; machineNames?: Record<string, string> | null };

export type SetUpdateChannelReq = { channel: ReleaseChannel };

export type ShellCommandReq = { command: string };

export type ShownRunPath = { id: string; run_id: string };

export type SidebarCard = { sessionId: string; session?: unknown; atWork: boolean };

export type SidebarCursor = { updatedAt: number; id: string };

export type SidebarTotals = { active: number; archived: number };

export type SignIn = { integration: string; method: string; name: string; icon?: unknown; answer?: Record<string, unknown> | null };

export type SignInPath = { attempt: string };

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

export type StarterAgent = { profile?: string | null; harness: string; model?: string | null };

export type StarterPrompt = { title: string; prompt: string };

export type StarterPrompts = { prompts?: StarterPrompt[] | null; blank: boolean };

export type StarterPromptsQuery = { profile?: string | null; harness?: string | null; model?: string | null; locale?: string | null };

export type StoredAgentSelection = { profile?: string | null; harness: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; reasoningLevel?: string | null };

export type StoredAgentSelectionReq = { profile?: string | null; harness: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; reasoningLevel?: string | null };

export type StoredSwarm = { id: string; projectId: string; sessionId: string; title: string; goal: string; status: string; config: SwarmConfig; userLastReadPostId: number; startedAt: number; endsAt?: number | null; endedAt?: number | null; stopReason?: string | null; createdAt: number; updatedAt: number; companionSessionId?: string | null; companionLastReadPostId?: number; checkinIntervalMs?: number | null; checkinPaused?: boolean; nextCheckinAt?: number | null; lastCheckinAt?: number | null; openOperatorQuestions?: number };

export type StoredSwarmPost = { id: number; swarmId: string; authorKind: string; authorMemberId?: string | null; replyToPostId?: number | null; body: string; meta?: SwarmPostMeta | null; mentions: string[]; createdAt: number };

export type StoredSwarmQuestion = { id: string; swarmId: string; askerKind: string; askerMemberId?: string | null; audience: string; status: string; title: string; body: string; options?: SwarmQuestionOption[]; multiSelect?: boolean; fallbackAction?: string | null; directorNote?: string | null; boardPostId?: number | null; mergedIntoId?: string | null; subscriberMemberIds?: string[]; answerOptions?: string[]; answerText?: string | null; answeredBy?: string | null; answeredAt?: number | null; answerDeliveredAt?: number | null; createdAt: number; updatedAt: number };

export type StoredUiState = { onboardingCompleted: boolean; tourCompleted: boolean; preferredAgent?: StoredAgentSelection | null; workspace?: unknown; nestedDelegation: boolean; opencodeFreeModels: boolean; opencodeReviewModel?: string | null; favoriteModels: string[]; hiddenModels: string[]; hiddenAgents: string[]; modelSectionOrder: string[]; collapsedModelSections: string[]; modelSightings?: unknown; runBanner: RunBannerLevel; runWatching: boolean; seenNudges: string[]; createdAt?: number | null; statusForNewChats: boolean; machineIcon?: unknown; machineNames: Record<string, string> };

export type SubagentQuery = { partId: string };

export type Submission = { accepted: boolean };

export type SubmissionPath = { id: string; client_id: string };

export type Submitted = { ok: boolean; turn: SendMessageResult } | { ok: boolean; steered: boolean };

export type SwarmAgentConfig = { harness: string; profileId?: string | null; model: string; reasoningLevel?: string | null; count: number };

export type SwarmConfig = { agents?: SwarmAgentConfig[]; computeBackend?: string | null; maxConcurrentRuns?: number | null; spendLimitUsd?: number | null; computeSpendLimitUsd?: number | null; timeLimitMs?: number | null; autoPostRuns?: boolean; assignReviewers?: boolean; allowModelSwap?: boolean; kickoffNotes?: string | null; checkinIntervalMs?: number | null };

export type SwarmDetail = { swarm: StoredSwarm; members: SwarmMemberRow[]; posts: StoredSwarmPost[]; questions: StoredSwarmQuestion[]; spentUsd?: number | null; spend: SwarmSpendView; shownRuns: SwarmShownRun[] };

export type SwarmList = { swarms: StoredSwarm[] };

export type SwarmMemberPath = { id: string; member_id: string };

export type SwarmMemberRow = { id: string; swarmId: string; sessionId: string; name: string; shape: string; tone: string; harness: string; profileId?: string | null; model: string; reasoningLevel?: string | null; statusLine: string; lastReadPostId: number; lastWokenPostId: number; reviewCount: number; lastReviewedAt?: number | null; createdAt: number; busy: boolean; spentUsd: number; activeRuns: number; failing?: MemberFailing | null; pendingAgent?: StoredAgentSelection | null };

export type SwarmPath = { id: string };

export type SwarmPostMeta = { kind: string; runId?: string | null; experimentId?: string | null; slug?: string | null; ownerMemberId?: string | null; ownerName?: string | null; reviewerMemberId?: string | null; reviewerName?: string | null; crossLab?: boolean; summary?: string | null; frontier?: boolean; signal?: string | null; status?: string | null; provider?: SwarmProvider | null; resetsAt?: number | null; questionId?: string | null };

export type SwarmProvider = { harness: string; profile?: string | null };

export type SwarmQuestionOption = { label: string; description?: string | null };

export type SwarmQuestionPath = { id: string; question_id: string };

export type SwarmShownRun = { sessionId: string; run: unknown; experimentName?: string | null; experimentSlug: string; runNo: number; runCount: number };

export type SwarmSpendView = { agentsUsd?: number | null; computeUsd: number; agentsBilled: boolean; computeBilled: boolean };

export type SwitchMemberAgentBody = { agent: StoredAgentSelection };

export type TakeOverChatReq = { agent: StoredAgentSelection; text: string; clientTurnId?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null; images?: ImageAttachment[]; annotations?: TextAnnotation[]; mode?: SendMode | null };

export type TaskWorkspace = { tabs: Pane[]; active?: Pane | null; previewKey?: string | null; history: string[]; expanded: Record<string, string[]>; scroll: Record<string, ScrollPosition>; sourceModes: Record<string, boolean>; filesView: FilesView; scope: Scope; panelMax: boolean; treeViewport?: TreeViewport | null; terminalId?: string | null };

export type TelemetrySettings = { enabled: boolean; preferenceEnabled: boolean; locked: boolean; reason?: string | null };

export type TextAnnotation = { text: string };

export type TrackioPreflight = { reachable: boolean; version?: string | null; writeAccess?: boolean | null; error?: string | null; spaceStage?: string | null };

export type TrackioRunPath = { id: string; run: string };

export type TrackioTarget = "Local" | { Space: string } | { Server: string };

export type TreeViewport = { x: number; y: number; zoom: number };

export type TurnPath = { id: string; turnId: string };

export type UiEvent = { event: "resync.required"; data: Record<string, unknown> } | { event: "run.updated"; data: { run: unknown } } | { event: "run.monitor"; data: unknown } | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string | null } } | { event: "experiment.updated"; data: { experiment: unknown } } | { event: "project.updated"; data: { project: ProjectView } } | { event: "files.updated"; data: { projectId: string } } | { event: "host.updated"; data: unknown } | { event: "chat.runs"; data: Record<string, unknown> } | { event: "chat.session"; data: { session: unknown } } | { event: "chat.session.deleted"; data: { sessionId: string } } | { event: "chat.message"; data: { sessionId: string; message: WireMessage } } | { event: "chat.busy"; data: { sessionId: string; busy: boolean } } | { event: "chat.background"; data: { sessionId: string } } | { event: "chat.usage"; data: { sessionId: string; usage?: ContextUsage | null } } | { event: "chat.queued"; data: { sessionId: string; items: unknown[] } } | { event: "chat.branch"; data: { sessionId: string; activeLeafId?: string | null } } | { event: "chat.report"; data: { sessionId: string; report: unknown } } | { event: "chat.sidebar"; data: { cards: SidebarCard[]; totals: SidebarTotals } } | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string } } | { event: "harness.auth"; data: { harness: string; authState: HarnessAuthState } } | { event: "harness.catalog"; data: Record<string, unknown> } | { event: "usage.changed"; data: Record<string, unknown> } | { event: "datadir.move.progress"; data: MoveProgress } | { event: "datadir.move.done"; data: MoveOutcome } | { event: "datadir.move.error"; data: { error: string } } | { event: "update.status"; data: UpdateStatus } | { event: "overleaf.live"; data: { key: string; status: OverleafLiveStatus } } | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId?: string | null; paths: string[] } };

export type UiEventReq = { name: string; choice?: string | null; step?: string | null; kind?: string | null; experiment?: string | null; slot?: number | null; surface?: string | null; action?: string | null; model?: string | null; harness?: string | null; section?: string | null; new?: boolean | null; free?: boolean | null; pane?: string | null; announcement?: string | null };

export type UiStateProject = { id: string };

export type UnlistedCode = "unreachable" | "needsKey" | "noModels";

export type UpdateChatSessionReq = { agent?: StoredAgentSelection | null; harness?: string | null; profile?: string | null; model?: string | null; serviceTier?: string | null; reasoningLevel?: string | null; archived?: boolean | null; title?: string | null; planMode?: boolean | null; permissionMode?: string | null; goal?: string | null; autonomy?: unknown; notifyParent?: boolean | null };

export type UpdateProjectReq = { name?: string | null; runCommand?: string | null; icon?: unknown };

export type UpdateSkillReq = { content: string };

export type UpdateStatus = { current: string; latest?: string | null; latestTag?: string | null; channel: "installer" | "app-bundle" | "appimage" | "portable" | "cargo" | "homebrew" | "nix" | "unknown"; releaseChannel: ReleaseChannel; releaseChannelsAvailable: boolean; waitingForStable: boolean; waitingForCanary: boolean; selfUpdates: boolean; autoUpdate: boolean; envDisabled: boolean; updateAvailable: boolean; changes?: Changes | null; installedVersion?: string | null; installedTag?: string | null; restartRequired: boolean; canRestart: boolean; instance: string; build: string };

export type UploadSkillReq = { filename: string; contentBase64: string };

export type UsageLimit = { harness: string; profile?: string | null; resetAt: number };

export type UsageQuery = { chat?: string | null };

export type UsageReport = { plans?: PlanUsage[] | null; days: string[]; agents: AgentSpend[]; compute: BackendSpend[]; limits: UsageLimit[]; chat?: ChatSpend | null };

export type UsageReset = { outcome: ResetOutcome };

export type UserSkillList = { skills: UserSkillView[]; discovery: SkillDiscovery[] };

export type UserSkillView = { name: string; origin?: string | null; bytes: number; updatedAt: number };

export type WireMessage = { id: string; role: string; parts: WirePart[]; createdAt: number; completedAt?: number | null; parentId?: string | null };

export type WirePart = { id: string; type: string; text?: string | null; phase?: MessagePhase | null; tool?: string | null; state?: WireToolState | null; prompt?: WirePrompt | null; children?: WirePart[]; orx?: OrxSource | null };

export type WirePrompt = { nativeChoices?: NativePermissionChoice[]; kind: string; resolved?: boolean; plan?: string | null; synthesized?: boolean; tool?: string | null; toolInput?: unknown; question?: string | null; header?: string | null; options?: WireQuestionOption[]; multiSelect?: boolean; planExit?: boolean; nativeId?: string | null; answers?: string[]; approved?: boolean | null; note?: string | null; annotations?: TextAnnotation[]; answeredBy?: string | null; variables?: EnvRequestVar[]; instructions?: string | null; instructionsVersion?: string | null; diff?: string | null; swarmSetup?: unknown };

export type WireQuestionOption = { label: string; description?: string | null };

export type WireToolState = { status: string; input?: unknown; output?: string | null; error?: string | null; title?: string | null };

export type WorkingTree = { branch?: string | null; experimentId?: string | null; diff: string; truncated: boolean };

export type WorkspaceState = { version: number; lastTaskId?: string | null; lastLocation?: string | null; tasks: Record<string, TaskWorkspace> };

export type WorktreeChanges = { exists: boolean; branch?: string | null; baselineBranch: string; baseSha: string; files: unknown; diff: unknown };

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
  "agents.edit": {
    params: AgentKeyPath;
    input: Edit;
    output: Empty;
    error: ApiError;
  };
  "alphaxiv.folders": {
    params: null;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "alphaxiv.me": {
    params: null;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "alphaxiv.papers": {
    params: null;
    input: AlphaXivPapersQuery;
    output: unknown;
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
    output: unknown;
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
  "chats.report": {
    params: SessionPath;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "chats.report.markRead": {
    params: SessionPath;
    input: ReportReadReq;
    output: unknown;
    error: ApiError;
  };
  "chats.report.models": {
    params: SessionPath;
    input: null;
    output: ReportRoutes;
    error: ApiError;
  };
  "chats.report.refresh": {
    params: SessionPath;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "chats.report.setEnabled": {
    params: SessionPath;
    input: ReportEnabledReq;
    output: unknown;
    error: ApiError;
  };
  "chats.report.setModel": {
    params: SessionPath;
    input: ReportModelReq;
    output: unknown;
    error: ApiError;
  };
  "chats.respond": {
    params: SessionPath;
    input: RespondReq;
    output: OkReply;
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
    output: unknown;
    error: ApiError;
  };
  "chats.stopAndArchive": {
    params: SessionPath;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "chats.stopBackground": {
    params: BackgroundTaskPath;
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
    output: unknown;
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
    output: unknown;
    error: ApiError;
  };
  "harnesses.acp.presets": {
    params: null;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "harnesses.acp.test": {
    params: null;
    input: AcpHarnessInput;
    output: unknown;
    error: ApiError;
  };
  "harnesses.acp.update": {
    params: EntryPath;
    input: AcpHarnessInput;
    output: unknown;
    error: ApiError;
  };
  "harnesses.claude.allowRootFullAccess": {
    params: null;
    input: null;
    output: Empty;
    error: ApiError;
  };
  "harnesses.list": {
    params: null;
    input: HarnessQuery;
    output: unknown;
    error: ApiError;
  };
  "harnesses.setup.commands": {
    params: null;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "harnesses.snapshot": {
    params: EntryPath;
    input: null;
    output: unknown;
    error: ApiError;
  };
  "health": {
    params: null;
    input: null;
    output: HealthOutput;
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
    output: unknown;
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
    output: unknown;
    error: OpenCodeError;
  };
  "opencode.providers.add": {
    params: null;
    input: AddProvider;
    output: CreatedId;
    error: OpenCodeError;
  };
  "opencode.providers.list": {
    params: null;
    input: null;
    output: unknown;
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
    output: unknown;
    error: OpenCodeError;
  };
  "opencode.signIn.status": {
    params: SignInPath;
    input: null;
    output: unknown;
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
  "search": {
    params: null;
    input: SearchRequest;
    output: SearchPage;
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
  "settings.dataDir.get": {
    params: null;
    input: null;
    output: DataDirSettings;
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
  "settings.network": {
    params: null;
    input: null;
    output: PublicNetwork;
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
  "settings.uiState.get": {
    params: null;
    input: null;
    output: StoredUiState;
    error: ApiError;
  };
  "settings.uiState.set": {
    params: null;
    input: SetUiStateReq;
    output: StoredUiState;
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
    input: UsageQuery;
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
    input: UsageQuery;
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

export const commands = {
  "account.openresearch": { method: "GET", path: "/api/account/openresearch" },
  "account.openresearch.logout": { method: "POST", path: "/api/settings/openresearch/logout" },
  "agent.status": { method: "GET", path: "/api/agent/status" },
  "agentProfiles.create": { method: "POST", path: "/api/agent-profiles" },
  "agentProfiles.delete": { method: "DELETE", path: "/api/agent-profiles/{id}" },
  "agents.edit": { method: "PATCH", path: "/api/agents/{key}" },
  "alphaxiv.folders": { method: "GET", path: "/api/alphaxiv/folders" },
  "alphaxiv.me": { method: "GET", path: "/api/alphaxiv/me" },
  "alphaxiv.papers": { method: "GET", path: "/api/alphaxiv/papers" },
  "announcement.dismiss": { method: "POST", path: "/api/announcement/dismiss" },
  "announcement.get": { method: "GET", path: "/api/announcement" },
  "artifacts.delete": { method: "DELETE", path: "/api/projects/{id}/files" },
  "artifacts.list": { method: "GET", path: "/api/projects/{id}/files" },
  "artifacts.manage": { method: "PATCH", path: "/api/projects/{id}/files" },
  "artifacts.reveal": { method: "POST", path: "/api/projects/{id}/files/reveal" },
  "chats.activeRuns": { method: "GET", path: "/api/chat/active-runs" },
  "chats.cancelProjectMove": { method: "DELETE", path: "/api/chat/sessions/{id}/project" },
  "chats.citedMessage": { method: "GET", path: "/api/chat/messages/{cited}" },
  "chats.compact": { method: "POST", path: "/api/chat/sessions/{id}/compact" },
  "chats.configure": { method: "POST", path: "/api/chat/sessions/{id}/configuration" },
  "chats.create": { method: "POST", path: "/api/chat/sessions" },
  "chats.delete": { method: "DELETE", path: "/api/chat/sessions/{id}" },
  "chats.dismissShownRun": { method: "POST", path: "/api/chat/sessions/{id}/shown-runs/{run_id}/dismiss" },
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
  "chats.queue.retry": { method: "POST", path: "/api/chat/sessions/{id}/queue/{itemId}" },
  "chats.queue.steer": { method: "POST", path: "/api/chat/sessions/{id}/queue/{itemId}/steer" },
  "chats.recoverTurn": { method: "POST", path: "/api/chat/sessions/{id}/turns/{turnId}/recover" },
  "chats.report": { method: "GET", path: "/api/chat/sessions/{id}/report" },
  "chats.report.markRead": { method: "POST", path: "/api/chat/sessions/{id}/report/read" },
  "chats.report.models": { method: "GET", path: "/api/chat/sessions/{id}/report/models" },
  "chats.report.refresh": { method: "POST", path: "/api/chat/sessions/{id}/report/refresh" },
  "chats.report.setEnabled": { method: "POST", path: "/api/chat/sessions/{id}/report/enabled" },
  "chats.report.setModel": { method: "POST", path: "/api/chat/sessions/{id}/report/model" },
  "chats.respond": { method: "POST", path: "/api/chat/sessions/{id}/respond" },
  "chats.selectBranch": { method: "POST", path: "/api/chat/sessions/{id}/branch" },
  "chats.send": { method: "POST", path: "/api/chat/sessions/{id}/message" },
  "chats.setLimitTimer": { method: "POST", path: "/api/chat/sessions/{id}/limit-timer" },
  "chats.shell": { method: "POST", path: "/api/chat/sessions/{id}/shell" },
  "chats.shownRuns": { method: "GET", path: "/api/chat/shown-runs" },
  "chats.stopAndArchive": { method: "POST", path: "/api/chat/sessions/{id}/stop-and-archive" },
  "chats.stopBackground": { method: "POST", path: "/api/chat/sessions/{id}/background/{task}/stop" },
  "chats.subagent": { method: "GET", path: "/api/chat/sessions/{id}/subagent" },
  "chats.submission": { method: "GET", path: "/api/chat/sessions/{id}/submissions/{client_id}" },
  "chats.swarm": { method: "GET", path: "/api/chat/sessions/{id}/swarm" },
  "chats.takeOver": { method: "POST", path: "/api/chat/sessions/{id}/takeover" },
  "chats.update": { method: "PATCH", path: "/api/chat/sessions/{id}" },
  "chats.worktree": { method: "GET", path: "/api/chat/sessions/{id}/worktree" },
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
  "harnesses.acp.test": { method: "POST", path: "/api/harnesses/acp/test" },
  "harnesses.acp.update": { method: "PUT", path: "/api/harnesses/acp/{id}" },
  "harnesses.claude.allowRootFullAccess": { method: "POST", path: "/api/harnesses/claude-code/root-full-access" },
  "harnesses.list": { method: "GET", path: "/api/harnesses" },
  "harnesses.setup.commands": { method: "GET", path: "/api/harnesses/setup/commands" },
  "harnesses.snapshot": { method: "GET", path: "/api/harnesses/{id}/snapshot" },
  "health": { method: "GET", path: "/api/health" },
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
  "projects.uiState.get": { method: "GET", path: "/api/projects/{id}/ui-state" },
  "projects.uiState.set": { method: "POST", path: "/api/projects/{id}/ui-state" },
  "projects.update": { method: "PATCH", path: "/api/projects/{id}" },
  "projects.updateSettings": { method: "PATCH", path: "/api/projects/{id}/settings" },
  "projects.workingTree": { method: "GET", path: "/api/projects/{id}/working-tree" },
  "search": { method: "GET", path: "/api/search" },
  "settings.bugReports.get": { method: "GET", path: "/api/settings/bug-reports" },
  "settings.bugReports.set": { method: "POST", path: "/api/settings/bug-reports" },
  "settings.dataDir.get": { method: "GET", path: "/api/settings/data-dir" },
  "settings.dataDir.set": { method: "POST", path: "/api/settings/data-dir" },
  "settings.dataDir.validate": { method: "POST", path: "/api/settings/data-dir/validate" },
  "settings.env.delete": { method: "DELETE", path: "/api/settings/env/{key}" },
  "settings.env.get": { method: "GET", path: "/api/settings/env" },
  "settings.env.set": { method: "POST", path: "/api/settings/env" },
  "settings.git.get": { method: "GET", path: "/api/settings/git" },
  "settings.git.set": { method: "POST", path: "/api/settings/git" },
  "settings.litSources.get": { method: "GET", path: "/api/settings/lit-sources" },
  "settings.litSources.set": { method: "POST", path: "/api/settings/lit-sources" },
  "settings.network": { method: "GET", path: "/api/settings/network" },
  "settings.profile.get": { method: "GET", path: "/api/settings/profile" },
  "settings.profile.set": { method: "POST", path: "/api/settings/profile" },
  "settings.projects.get": { method: "GET", path: "/api/settings/projects" },
  "settings.projects.set": { method: "POST", path: "/api/settings/projects" },
  "settings.telemetry.get": { method: "GET", path: "/api/settings/telemetry" },
  "settings.telemetry.set": { method: "POST", path: "/api/settings/telemetry" },
  "settings.uiState.get": { method: "GET", path: "/api/settings/ui-state" },
  "settings.uiState.set": { method: "POST", path: "/api/settings/ui-state" },
  "sharedProjects.get": { method: "GET", path: "/api/shared-projects/{slug}" },
  "skills.get": { method: "GET", path: "/api/skills/{name}" },
  "skills.list": { method: "GET", path: "/api/skills" },
  "swarms.answerQuestion": { method: "POST", path: "/api/swarms/{id}/questions/{question_id}/answer" },
  "swarms.checkin": { method: "POST", path: "/api/swarms/{id}/checkin" },
  "swarms.control": { method: "POST", path: "/api/swarms/{id}/control" },
  "swarms.create": { method: "POST", path: "/api/projects/{id}/swarms" },
  "swarms.get": { method: "GET", path: "/api/swarms/{id}" },
  "swarms.list": { method: "GET", path: "/api/projects/{id}/swarms" },
  "swarms.markRead": { method: "POST", path: "/api/swarms/{id}/read" },
  "swarms.post": { method: "POST", path: "/api/swarms/{id}/posts" },
  "swarms.switchMemberAgent": { method: "POST", path: "/api/swarms/{id}/members/{member_id}/agent" },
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

export interface UiEventMap {
  "resync.required": Record<string, unknown>;
  "run.updated": { run: unknown };
  "run.monitor": unknown;
  "run.log": { runId: string; dataBase64: string; offset: number; generation?: string | null };
  "experiment.updated": { experiment: unknown };
  "project.updated": { project: ProjectView };
  "files.updated": { projectId: string };
  "host.updated": unknown;
  "chat.runs": Record<string, unknown>;
  "chat.session": { session: unknown };
  "chat.session.deleted": { sessionId: string };
  "chat.message": { sessionId: string; message: WireMessage };
  "chat.busy": { sessionId: string; busy: boolean };
  "chat.background": { sessionId: string };
  "chat.usage": { sessionId: string; usage?: ContextUsage | null };
  "chat.queued": { sessionId: string; items: unknown[] };
  "chat.branch": { sessionId: string; activeLeafId?: string | null };
  "chat.report": { sessionId: string; report: unknown };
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
