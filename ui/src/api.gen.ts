export type AcpHarnessInput = { name: string; executable: string; arguments?: string[] };

export type AddProvider = { provider: string; apiKey: string; name: string; icon?: unknown };

export type AgentKeyPath = { key: string };

export type AgentStatus = { running: boolean; port?: number | null; projectId?: string | null; sessionId?: string | null; model?: string | null };

export type AgentStatusReply = { running: boolean; agents: AgentStatus[] };

export type AnswerQuestionBody = { answers?: string[]; note?: string | null };

export type AnsweredQuestion = { question: StoredSwarmQuestion };

export type ApiError = { error: string };

export type BackgroundTaskPath = { id: string; task: string };

export type CancelChatProjectMoveQ = { requestedAt?: number | null };

export type ChatActiveRun = { sessionId: string; run: unknown; experimentName?: string | null };

export type ChatLitSources = { disabledLitSources?: string[] | null };

export type ChatMessages = { messages: WireMessage[]; queued: unknown[]; activeLeafId?: string | null };

export type ChatProjectMove = { project: unknown; pending: boolean } | { pending: boolean };

export type ChatProjectReq = { name: string; path: string; project?: string | null; scratch?: boolean | null; proposal?: string | null };

export type ChatSessionDetail = { session: unknown; reportedModel?: string | null };

export type ChatSessionList = { sessions: unknown[]; next?: SidebarCursor | null; total: number; totals: SidebarTotals } | { sessions: unknown[] };

export type ChatShownRunsQuery = { includeFailures?: boolean };

export type CheckedModels = { models: string[] };

export type CheckinControlBody = { action: string; intervalMs?: number | null };

export type CitedMessage = { projectId?: string | null; sessionId: string; messageId: string; harness?: string | null; preview: string };

export type CitedPath = { cited: string };

export type Connect = { name: string; icon?: unknown; baseUrl: string; apiKey?: string; model: string; contextWindow: number };

export type ConnectedModel = { model: string; created: boolean };

export type ContextUsage = { usedTokens: number; contextWindow?: number | null; compactAt?: number | null; cacheTtlSecs?: number | null; cacheWarmedAt?: number | null };

export type ControlSwarmBody = { action: string; reason?: string | null; extendMs?: number | null; clearTimeLimit?: boolean; spendLimitUsd?: number | null; clearSpendLimit?: boolean; computeSpendLimitUsd?: number | null; clearComputeSpendLimit?: boolean };

export type CreateAgentProfileReq = { harness: string; name: string; icon?: unknown };

export type CreateChatSessionReq = { profile?: string | null; projectId: string; harness?: string | null; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean; reasoningLevel?: string | null; disabledLitSources?: string[] | null };

export type CreatePostBody = { body: string; replyTo?: number | null };

export type CreateSwarmBody = { sessionId?: string | null; sourceSessionId?: string | null; title?: string | null; goal: string; config?: SwarmConfig; launchTurns?: boolean };

export type CreatedId = { id: string };

export type DiscoveredModels = { models: string[]; ownedBy?: string | null };

export type Dismissed = { dismissed: boolean };

export type Edit = { name?: string | null; icon?: unknown; logo?: string | null };

export type Empty = Record<string, unknown>;

export type EntryPath = { id: string };

export type EnvAnswer = { name: string; value: string; scope: EnvScope; mismatched?: boolean };

export type EnvRequestVar = { name: string; description?: string | null; secret?: boolean; pattern?: string | null; example?: string | null; savedTo?: EnvScope | null };

export type EnvScope = "global" | "project";

export type ErrorDetail = { error: string; code: FileChangedCode; currentVersion?: string | null; exists: boolean } | { error: string; code: UnlistedCode } | { error: string; host?: string | null; since: number; contact: string } | { error: string; fields: Record<string, string[]> } | { error: string; notBefore: number } | { error: string };

export type FailureCause = "sign_in" | "usage_limit" | "credits" | "model_unavailable" | "context_full" | "overloaded" | "network";

export type FeaturedModel = { model: string };

export type FileChangedCode = "fileChanged";

export type ForkChatReq = { messageId: string; text?: string | null };

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

export type HarnessQuery = { refresh?: number | null; retry?: number | null; harness?: string | null };

export type HealthOutput = { ok: boolean; version: string; dashboardProtocol: number; instanceId?: string | null };

export type ImageAttachment = { mediaType: string; dataBase64: string; name?: string | null };

export type ImportNativeChatReq = { projectId: string; harness: string; nativeId: string; title?: string | null };

export type LimitTimerReq = { stopped: boolean };

export type MarkReadBody = { postId: number };

export type MemberFailing = { cause?: FailureCause | null; resetsAt?: number | null };

export type MessagePhase = "commentary" | "final_answer";

export type MessageReply = { message: WireMessage };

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

export type OpenCodeError = { error: string; code: UnlistedCode } | ApiError;

export type OpenCodeSignInCode = { code: string };

export type OpenSideChatReq = { agent?: StoredAgentSelection | null };

export type OrxKind = "task" | "message" | "answer" | "question" | "run" | "other";

export type OrxSource = { kind: OrxKind; from?: string | null; status?: string | null; postIds?: number[] };

export type PostReply = { post: StoredSwarmPost };

export type Probe = { baseUrl: string; apiKey?: string };

export type ProjectList = { projects: ProjectView[] };

export type ProjectView = { id: string; name: string; slug: string; githubOwner: string; githubRepo: string; githubSyncEnabled: boolean; baselineBranch: string; repoPath: string; runCommand?: string | null; paperId?: string | null; icon?: unknown; proposal?: string | null; createdAt: number; updatedAt: number; artifactsDir: string; filesDir: string; path: string; githubEnabled: boolean; scratch: boolean; unnamed: boolean; githubUrl?: string | null };

export type QueueItemPath = { id: string; itemId: string };

export type QueueRemoved = { ok: boolean; removed: boolean };

export type QueueRetried = { ok: boolean; retried: boolean };

export type QueueSteered = { ok: boolean; steered: boolean };

export type RecoverChatReq = { action: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; planMode?: boolean | null; reasoningLevel?: string | null };

export type RemoveLocalModelQuery = { model?: string | null };

export type ReportEnabledReq = { enabled: boolean };

export type ReportModelReq = { same?: boolean; harness?: string | null; profile?: string | null; model?: string | null };

export type ReportReadReq = { version: number };

export type ReportRoute = { harness: string; profile?: string | null; model: string };

export type ReportRoutes = { models: ReportRoute[] };

export type RespondReq = { promptId: string; approve?: boolean; resumeMode?: string | null; answers?: string[]; note?: string | null; annotations?: TextAnnotation[]; env?: EnvAnswer[] };

export type SaveOpenCodeKeyReq = { apiKey: string };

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

export type ShellCommandReq = { command: string };

export type ShownRunPath = { id: string; run_id: string };

export type SidebarCard = { sessionId: string; session?: unknown; atWork: boolean };

export type SidebarCursor = { updatedAt: number; id: string };

export type SidebarTotals = { active: number; archived: number };

export type SignIn = { integration: string; method: string; name: string; icon?: unknown; answer?: Record<string, unknown> | null };

export type SignInPath = { attempt: string };

export type StoredAgentSelection = { profile?: string | null; harness: string; model?: string | null; serviceTier?: string | null; permissionMode?: string | null; reasoningLevel?: string | null };

export type StoredSwarm = { id: string; projectId: string; sessionId: string; title: string; goal: string; status: string; config: SwarmConfig; userLastReadPostId: number; startedAt: number; endsAt?: number | null; endedAt?: number | null; stopReason?: string | null; createdAt: number; updatedAt: number; companionSessionId?: string | null; companionLastReadPostId?: number; checkinIntervalMs?: number | null; checkinPaused?: boolean; nextCheckinAt?: number | null; lastCheckinAt?: number | null; openOperatorQuestions?: number };

export type StoredSwarmPost = { id: number; swarmId: string; authorKind: string; authorMemberId?: string | null; replyToPostId?: number | null; body: string; meta?: SwarmPostMeta | null; mentions: string[]; createdAt: number };

export type StoredSwarmQuestion = { id: string; swarmId: string; askerKind: string; askerMemberId?: string | null; audience: string; status: string; title: string; body: string; options?: SwarmQuestionOption[]; multiSelect?: boolean; fallbackAction?: string | null; directorNote?: string | null; boardPostId?: number | null; mergedIntoId?: string | null; subscriberMemberIds?: string[]; answerOptions?: string[]; answerText?: string | null; answeredBy?: string | null; answeredAt?: number | null; answerDeliveredAt?: number | null; createdAt: number; updatedAt: number };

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

export type TextAnnotation = { text: string };

export type TurnPath = { id: string; turnId: string };

export type UiEvent = { event: "resync.required"; data: Record<string, unknown> } | { event: "run.updated"; data: { run: unknown } } | { event: "run.monitor"; data: unknown } | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string | null } } | { event: "experiment.updated"; data: { experiment: unknown } } | { event: "project.updated"; data: { project: unknown } } | { event: "files.updated"; data: { projectId: string } } | { event: "host.updated"; data: unknown } | { event: "chat.runs"; data: Record<string, unknown> } | { event: "chat.session"; data: { session: unknown } } | { event: "chat.session.deleted"; data: { sessionId: string } } | { event: "chat.message"; data: { sessionId: string; message: WireMessage } } | { event: "chat.busy"; data: { sessionId: string; busy: boolean } } | { event: "chat.background"; data: { sessionId: string } } | { event: "chat.usage"; data: { sessionId: string; usage?: ContextUsage | null } } | { event: "chat.queued"; data: { sessionId: string; items: unknown[] } } | { event: "chat.branch"; data: { sessionId: string; activeLeafId?: string | null } } | { event: "chat.report"; data: { sessionId: string; report: unknown } } | { event: "chat.sidebar"; data: { cards: SidebarCard[]; totals: SidebarTotals } } | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string } } | { event: "harness.auth"; data: { harness: string; authState: HarnessAuthState } } | { event: "harness.catalog"; data: Record<string, unknown> } | { event: "usage.changed"; data: Record<string, unknown> } | { event: "datadir.move.progress"; data: MoveProgress } | { event: "datadir.move.done"; data: MoveOutcome } | { event: "datadir.move.error"; data: { error: string } } | { event: "update.status"; data: unknown } | { event: "overleaf.live"; data: { key: string; status: unknown } } | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId?: string | null; paths: string[] } };

export type UnlistedCode = "unreachable" | "needsKey" | "noModels";

export type UpdateChatSessionReq = { agent?: StoredAgentSelection | null; harness?: string | null; profile?: string | null; model?: string | null; serviceTier?: string | null; reasoningLevel?: string | null; archived?: boolean | null; title?: string | null; planMode?: boolean | null; permissionMode?: string | null; goal?: string | null; autonomy?: unknown; notifyParent?: boolean | null };

export type WireMessage = { id: string; role: string; parts: WirePart[]; createdAt: number; completedAt?: number | null; parentId?: string | null };

export type WirePart = { id: string; type: string; text?: string | null; phase?: MessagePhase | null; tool?: string | null; state?: WireToolState | null; prompt?: WirePrompt | null; children?: WirePart[]; orx?: OrxSource | null };

export type WirePrompt = { nativeChoices?: NativePermissionChoice[]; kind: string; resolved?: boolean; plan?: string | null; synthesized?: boolean; tool?: string | null; toolInput?: unknown; question?: string | null; header?: string | null; options?: WireQuestionOption[]; multiSelect?: boolean; planExit?: boolean; nativeId?: string | null; answers?: string[]; approved?: boolean | null; note?: string | null; annotations?: TextAnnotation[]; answeredBy?: string | null; variables?: EnvRequestVar[]; instructions?: string | null; instructionsVersion?: string | null; diff?: string | null; swarmSetup?: unknown };

export type WireQuestionOption = { label: string; description?: string | null };

export type WireToolState = { status: string; input?: unknown; output?: string | null; error?: string | null; title?: string | null };

export type WorktreeChanges = { exists: boolean; branch?: string | null; baselineBranch: string; baseSha: string; files: unknown; diff: unknown };

export interface Commands {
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
  "projects.list": {
    params: null;
    input: null;
    output: ProjectList;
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
}

export const commands = {
  "agent.status": { method: "GET", path: "/api/agent/status" },
  "agentProfiles.create": { method: "POST", path: "/api/agent-profiles" },
  "agentProfiles.delete": { method: "DELETE", path: "/api/agent-profiles/{id}" },
  "agents.edit": { method: "PATCH", path: "/api/agents/{key}" },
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
  "localModels.check": { method: "POST", path: "/api/local-models/{id}/check" },
  "localModels.connect": { method: "POST", path: "/api/local-models" },
  "localModels.discover": { method: "POST", path: "/api/local-models/discover" },
  "localModels.list": { method: "GET", path: "/api/local-models" },
  "localModels.remove": { method: "DELETE", path: "/api/local-models/{id}" },
  "modelFeed": { method: "GET", path: "/api/model-feed" },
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
  "projects.list": { method: "GET", path: "/api/projects" },
  "swarms.answerQuestion": { method: "POST", path: "/api/swarms/{id}/questions/{question_id}/answer" },
  "swarms.checkin": { method: "POST", path: "/api/swarms/{id}/checkin" },
  "swarms.control": { method: "POST", path: "/api/swarms/{id}/control" },
  "swarms.create": { method: "POST", path: "/api/projects/{id}/swarms" },
  "swarms.get": { method: "GET", path: "/api/swarms/{id}" },
  "swarms.list": { method: "GET", path: "/api/projects/{id}/swarms" },
  "swarms.markRead": { method: "POST", path: "/api/swarms/{id}/read" },
  "swarms.post": { method: "POST", path: "/api/swarms/{id}/posts" },
  "swarms.switchMemberAgent": { method: "POST", path: "/api/swarms/{id}/members/{member_id}/agent" },
} as const;

export interface UiEventMap {
  "resync.required": Record<string, unknown>;
  "run.updated": { run: unknown };
  "run.monitor": unknown;
  "run.log": { runId: string; dataBase64: string; offset: number; generation?: string | null };
  "experiment.updated": { experiment: unknown };
  "project.updated": { project: unknown };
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
  "update.status": unknown;
  "overleaf.live": { key: string; status: unknown };
  "overleaf.pulled": { key: string; projectId: string; sessionId?: string | null; paths: string[] };
}
