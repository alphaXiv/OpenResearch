import type { LogSeek } from "@/api/logWindow";
import { useMachines } from "@/hooks/useMachines";
import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
  type Dispatch,
  type SetStateAction,
} from "react";
import { useFollowOpenChat } from "@/hooks/useFollowOpenChat";
import { useTitleReveals } from "@/hooks/useTitleReveals";
import { useWorkspace } from "@/hooks/useWorkspace";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { commandRegion, subscribeCommandRegion } from "@/utils/keyboardRegion";
import { ChatSearch } from "./ChatSearch";
import { PendingProjectMove, showCreateProject } from "@/components/projects/NoProject";
import { useShell } from "@/components/sidebar/Shell";
import { mutPatchChatSession } from "@/mutations/chat";
import { useAgentSignIn } from "@/components/settings/HarnessSetupDialog";
import { RemoteConnectionStrip, usable, useRemoteConnection } from "@/components/layout/RemoteRuntime";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { m } from "@/paraglide/messages.js";
import { matchesKeyboardEvent, useHotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "@/utils/hotkeys";
import { autoDir } from "@/utils/i18n";
import {
  ArrowDown,
  FolderPlus,
  SquarePen,
  MessageSquareQuote,
  MessagesSquare,
  MoreHorizontal,
} from "lucide-react";
import {
  DEMO_PROJECT_ID,
  type FirstActionSurface,
  type RuntimeInfo,
  type Run,
  type NativeChat,
} from "@/api/api";
import type { SearchHit } from "@/api/api.gen";
import { streamTailIsText, streamTailTool } from "@/utils/chat/chatRendering";
import type { OpenTranscriptTarget } from "./ActivityLabel";
import { useChatLitSources } from "./LitSourcesPicker";
import { ChatImageScope } from "@/components/files/Md";
import { UnconfirmedSend } from "./UnconfirmedSend";
import { ChatLinksContext, type ChatLinks } from "./ChatLinks";
import { PlanStrip } from "./PlanStrip";
import { useComposerFocus } from "@/hooks/useComposerFocus";
import { useActiveChat } from "@/hooks/useActiveChat";
import { useAgentFailures } from "@/hooks/useAgentFailures";
import { useAgentSelection } from "@/hooks/useAgentSelection";
import { useAnswerSwarmQuestion, type OperatorQuestions } from "@/hooks/useAnswerSwarmQuestion";
import { useChatLaunch } from "@/hooks/useChatLaunch";
import { useChatSearch } from "@/hooks/useChatSearch";
import { useColdPromptCache } from "@/hooks/useColdPromptCache";
import { useCommandCompletions } from "@/hooks/useCommandCompletions";
import { useComposerAttachments } from "@/hooks/useComposerAttachments";
import { useComposerChips } from "@/hooks/useComposerChips";
import { useComposerCommands } from "@/hooks/useComposerCommands";
import { useComposerDraft } from "@/hooks/useComposerDraft";
import { useComposerPrefill } from "@/hooks/useComposerPrefill";
import { useComposerSkills } from "@/hooks/useComposerSkills";
import { useDelegates } from "@/hooks/useDelegates";
import { useDeleteChat } from "@/hooks/useDeleteChat";
import { useDemoHint } from "@/hooks/useDemoHint";
import { useMentionCompletions } from "@/hooks/useMentionCompletions";
import { useMessageRise } from "@/hooks/useMessageRise";
import { useOpenNewSession } from "@/hooks/useOpenNewSession";
import { useOnChatChange } from "@/hooks/useOnChatChange";
import { usePendingPrompts } from "@/hooks/usePendingPrompts";
import { usePlanMode } from "@/hooks/usePlanMode";
import { useProjectSessions } from "@/hooks/useProjectSessions";
import { useQueuedMessages } from "@/hooks/useQueuedMessages";
import { useRefreshSidebarOnRunExit } from "@/hooks/useRefreshSidebarOnRunExit";
import { useRespond } from "@/hooks/useRespond";
import { useSendMessage } from "@/hooks/useSendMessage";
import { useShellCommand } from "@/hooks/useShellCommand";
import { useStartChat } from "@/hooks/useStartChat";
import { useStarterPrompts } from "@/hooks/useStarterPrompts";
import { useTranscriptLinks } from "@/hooks/useTranscriptLinks";
import { useTranscriptScroll } from "@/hooks/useTranscriptScroll";
import { useTurnControls } from "@/hooks/useTurnControls";
import { useTurnForks } from "@/hooks/useTurnForks";
import { useTurnRecovery } from "@/hooks/useTurnRecovery";
import { useUsageLimits } from "@/hooks/useUsageLimits";
import { RunBanner } from "@/components/runs/RunBanner";
import { BackgroundTaskBanner } from "./BackgroundTaskBanner";
import { LimitBanner } from "./LimitBanner";
import { SettingsHeader, type SettingsTab } from "@/components/settings/SettingsPage";
import type { ComposerEditorHandle } from "./ComposerEditor";
import { SidebarToggle } from "@/components/layout/Header";
import {
  defaultSelection,
  harnessLabel,
  usePopover,
  type ModelSelection,
} from "./ModelPicker";
import { ResumeDialog } from "./ResumeDialog";
import { bashCommand } from "@/utils/chat/bashCommand";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { Button, IconButton, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { QuestionDock, useQuestions } from "./QuestionDock";
import { EnvRequestDock } from "./EnvRequestCard";
import type { SwarmDetail } from "@/api/api";
import type { SwarmLaunchRequest } from "@/components/swarm/SwarmProposalDock";
import { useTranscriptSelection, useAnnotationHighlights, type SelectionAction } from "./Annotations";
import { Transcript, type FocusedMessage } from "./Transcript";
import { AgentNotReady } from "./AgentNotReady";
import { ChatHeader } from "./ChatHeader";
import { ChatLoadingSkeleton } from "./ChatLoadingSkeleton";
import { ComposerBar } from "./ComposerBar";
import { ComposerBox } from "./ComposerBox";
import { ComposerControls } from "./ComposerControls";
import { DemoRunHint } from "./DemoRunHint";
import { NewChatProjectPicker } from "./NewChatProjectPicker";
import { NewChatStarters } from "./NewChatStarters";
import { PendingSentMessages } from "./PendingSentMessages";
import { PendingSwarmProposal } from "./PendingSwarmProposal";
import { QueuedMessages } from "./QueuedMessages";
import { SwarmQuestionDock } from "./SwarmQuestionDock";

const CHAT_ANNOTATION_HIGHLIGHT_NAME = "chat-annotations";
const SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME = "side-chat-annotations";

export function ChatPanel({
  projectId,
  projectName,
  contentLoading = false,
  contentError = null,
  onRetryContent,
  contentInert = false,
  onImportProject,
  mainView,
  onSelectMainView,
  onOpenFile,
  onOpenRun,
  onOpenRunPage,
  runExperimentName,
  chatInfo,
  onOpenMessage,
  onOpenSearchHit,
  onClearSearch,
  focusedMessage,
  onOpenExperiment,
  experimentName,
  onOpenPlan,
  onOpenSubagent,
  runtime,
  composerFocusNonce = 0,
  find,
  activeSessionId,
  onActiveSessionChange,
  preferredAgent,
  onPreferredAgentChange,
  embedded = false,
  lockAgentSettings = false,
  hidePermissions = false,
  hideDelete = false,
  confirmStop = false,
  headerTools,
  composerLeading,
  composerTop,
  swarmQuestions,
  sideParentSessionId,
  onOpenSideChat,
  onLaunchSwarm,
  onSwarmStarted,
  pendingSwarmSourceSessionId,
  onOpenDelegate,
  onRunSetup,
  children,
}: {
  projectId: string;
  projectName: string;
  contentLoading?: boolean;
  contentError?: string | null;
  onRetryContent?: () => void;
  contentInert?: boolean;
  onImportProject?: (draft: string) => void;
  onRunSetup?: (command: string, path: string) => void;
  mainView: "chat" | SettingsTab;
  onSelectMainView: (view: "chat" | SettingsTab) => void;
  onOpenFile?: (
    path: string,
    sessionId: string | undefined,
    line: number | undefined,
    exp: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  onOpenRun?: (runId: string, intent: TabOpenIntent, seek?: LogSeek) => void;
  onOpenRunPage?: (run: Run, intent: TabOpenIntent) => void;
  runExperimentName?: (runId: string) => string;
  chatInfo?: ChatLinks["chat"];
  onOpenMessage?: (cited: string) => void;
  focusedMessage?: FocusedMessage | null;
  onOpenSearchHit: (hit: SearchHit, query: string) => void;
  onClearSearch: () => void;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onOpenPlan?: (
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent,
  ) => void;
  onOpenSubagent?: (
    sessionId: string,
    spawnPartId: string,
    label: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  runtime: RuntimeInfo;
  composerFocusNonce?: number;
  find?: readonly [number | null, Dispatch<SetStateAction<number | null>>];
  activeSessionId: string | null;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void;
  preferredAgent: ModelSelection | null;
  onPreferredAgentChange: (selection: ModelSelection) => Promise<void>;
  embedded?: boolean;
  lockAgentSettings?: boolean;
  hidePermissions?: boolean;
  hideDelete?: boolean;
  confirmStop?: boolean;
  headerTools?: React.ReactNode;
  composerLeading?: React.ReactNode;
  composerTop?: React.ReactNode;
  swarmQuestions?: OperatorQuestions | null;
  sideParentSessionId?: string;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  onLaunchSwarm?: (request: SwarmLaunchRequest) => void;
  onSwarmStarted?: (detail: SwarmDetail) => void;
  pendingSwarmSourceSessionId?: string | null;
  onOpenDelegate?: (sessionId: string, projectId?: string) => void;
  children?: React.ReactNode;
}) {

  const workspace = useWorkspace();
  const { queries, composers } = workspace;
  const machineSelection = useMachines();
  const shell = useShell();
  const router = useRouter();
  const preloadSettingsTab = useCallback((tab: SettingsTab) => {
    void router.preloadRoute({
      to: "/projects/$projectId/settings/$tab",
      params: { projectId, tab },
    }).catch(() => {});
  }, [router, projectId]);

  const { data: sidebarProjects = [] } = useQuery({ ...queries.listProjectsQuery(), enabled: !embedded });
  const { data: projectActivity = [] } = useQuery({ ...queries.listProjectActivityQuery(), enabled: !embedded });
  const pickerMachines = !embedded && !machineSelection.oneMachine && machineSelection.hosts.length > 0 ? machineSelection.machines : [];
  const pickerReachable = pickerMachines.map((machine) => !machine.session || usable(machine.session.status));
  const pickerProjects = useQueries({
    queries: pickerMachines.map((machine, index) => ({ ...machine.workspace.queries.listProjectsQuery(), enabled: pickerReachable[index] })),
  });
  const pickerActivity = useQueries({
    queries: pickerMachines.map((machine, index) => ({ ...machine.workspace.queries.listProjectActivityQuery(), enabled: pickerReachable[index] })),
  });
  const { data: projectSwarms } = useQuery({ ...queries.listProjectSwarmsQuery(projectId), enabled: !embedded });
  const swarmHostId = projectSwarms?.find((swarm) => swarm.companionSessionId === activeSessionId)?.sessionId ?? null;
  const currentProject = sidebarProjects.find((project) => project.id === projectId);
  const projectSessions = useProjectSessions(projectId);
  const { sessions, sessionsOptions, projectVisitRef, reseedSession } = projectSessions;
  const activeId = activeSessionId;
  const delegates = useDelegates(sessions, activeId);
  const onActiveSessionChangeRef = useRef(onActiveSessionChange);
  onActiveSessionChangeRef.current = onActiveSessionChange;
  const composer = useComposerDraft({ projectId, activeId, mainView, embedded, sideParentSessionId });
  const { stashKey, draft, attachments, annotations, newProject, setNewProject, attempts, composerScopeRef } = composer;
  const [settingsError, setSettingsError] = useState<string | null>(null);
  useRefreshSidebarOnRunExit();
  const chat = useActiveChat({ projectId, activeId, mainView, sessions });
  const { openSession, historyQuery, historyLoading, allMessages, messages, queued, unreadSteers, busy, paused } = chat;
  const assistantLabel = openSession ? harnessLabel(openSession.harness, openSession.harnessName) : m.chat_the_agent();
  const standing = attempts.filter((attempt) => attempt.status === "unconfirmed" || attempt.status === "refused");
  const creatingChat = !activeId && attempts.some((attempt) => attempt.status === "sending");

  const { recoveringTurnId, recoverFailedTurn, recoverFailedTurnInBackground, setRecoveryOverrides, clearRecoveryOverrides } =
    useTurnRecovery({ activeId, reseedSession, setSettingsError });
  const limits = useUsageLimits(chat);
  const { limitTimerStopped, limitTurn, waitingTarget } = limits;
  const agent = useAgentSelection({
    chat, composer, sideParentSessionId, defaultSelection, preferredAgent, onPreferredAgentChange, waitingTarget, setSettingsError, setRecoveryOverrides,
  });
  const { activeHarness, selectedModel, switchingAgent } = agent;
  const plan = usePlanMode({ chat, agent, setSettingsError, setRecoveryOverrides });

  const titleReveals = useTitleReveals();
  // Tombstones: a turn finishing in the same instant as a delete can emit its
  // final chat.session upsert *after* chat.session.deleted; ignoring upserts
  // for known-deleted ids keeps the ghost row from coming back.
  const threadRef = useRef<HTMLDivElement>(null);
  const threadInnerRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<ComposerEditorHandle>(null);
  useEffect(() => {
    const focused = document.activeElement;
    if (switchingAgent
      && (focused === document.body || (focused instanceof HTMLButtonElement && focused.disabled))) {
      composerRef.current?.focus();
    }
  }, [switchingAgent]);
  const searchRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  const connection = useRemoteConnection();
  const resumeCancelRef = useRef<(() => void) | null>(null);
  const dataSources = usePopover();
  const [litDraft, setLitDraft] = useState<{ projectId: string; disabled: string[] | null }>({ projectId, disabled: null });
  const draftLitSources = litDraft.projectId === projectId ? litDraft.disabled : null;
  const litSources = useChatLitSources(projectId, activeId, sideParentSessionId ?? null, draftLitSources, (disabled) => setLitDraft({ projectId, disabled }));
  const addTranscriptSelection = useCallback((selection: Pick<SelectionAction, "text" | "range">) => {
    composers.edit(stashKey, {
      annotations: [...composers.stashOf(stashKey).annotations, { id: `annotation-${crypto.randomUUID()}`, ...selection }],
    });
    composerRef.current?.focus();
  }, [composers, stashKey]);
  const transcriptSelection = useTranscriptSelection(threadInnerRef, addTranscriptSelection);
  const { dismiss: dismissTranscriptSelection } = transcriptSelection;
  const cancelResume = useCallback(() => resumeCancelRef.current?.(), []);
  useAnnotationHighlights(annotations, embedded ? SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME : CHAT_ANNOTATION_HIGHLIGHT_NAME);

  useEffect(() => {
    cancelResume();
    dismissTranscriptSelection();
    return cancelResume;
  }, [activeId, projectId, dismissTranscriptSelection, cancelResume]);

  const [skillMenuDismissed, setSkillMenuDismissed] = useState(false);
  const [modelPickerRequest, setModelPickerRequest] = useState(0);
  const [composerCursor, setComposerCursor] = useState(0);

  const { commands, transcriptSkills } = useComposerSkills(projectId, agent);
  const { data: uiState } = useQuery(queries.getUiStateQuery());
  const shellCommand = bashCommand(draft);
  const bashMode = shellCommand !== null;
  const researching = openSession?.researching === true && uiState?.keepResearching !== false;

  useFollowOpenChat(projectId, composerScopeRef, onActiveSessionChangeRef);

  const viewedSessionId = mainView === "chat" ? activeId : null;
  useEffect(() => {
    if (embedded) return undefined;
    workspace.unread.view(viewedSessionId);
    return () => workspace.unread.view(null);
  }, [embedded, viewedSessionId, workspace.unread]);

  const cacheCold = useColdPromptCache(openSession?.contextUsage);
  const [fullContextSessionId, setFullContextSessionId] = useState<string | null>(null);
  const fullContext = fullContextSessionId === activeId;

  const canFork = !busy && !!activeHarness?.agentReady;
  const hasPendingTailTool = busy && streamTailTool(messages) != null;
  const hasStreamingText = busy && streamTailIsText(messages);
  const prompts = usePendingPrompts(chat, pendingSwarmSourceSessionId);
  const { awaitingInput, pendingQuestions, pendingEnv, dockedSwarmProposal, pendingPlan, revisingPlan, setRevising, canSteerTurn } = prompts;
  const bareLitReview = /^\s*\/lit-review\s*$/i.test(draft);
  const activeSession = openSession;
  const savesProject = !embedded && Boolean(activeSession?.pendingProject || currentProject?.scratch);
  const activeTitleReveal = activeSession ? titleReveals.get(activeSession.id) : undefined;

  const { chatLinks, openPlan, openSubagent, openFileInSession, openSpawnedSessionInBackground } = useTranscriptLinks({
    activeId, projectVisitRef, composerScopeRef, chatInfo, onOpenMessage, onOpenDelegate, onOpenPlan, onOpenSubagent, onOpenFile,
  });

  useOnChatChange(activeId, () => setSettingsError(null));

  const { launching, launchMessages, setLaunch } = useChatLaunch({ projectId, activeId, mainView });
  const saveProject = savesProject && activeSession && currentProject && !launching
    ? { project: currentProject, session: activeSession }
    : null;
  const bottomThreshold = saveProject ? 14 : 60;
  const firstTurnStarting = launching !== null || (busy && allMessages.length === 1);
  const statusLine = firstTurnStarting ? (activeSession?.sideParentSessionId || sideParentSessionId ? m.chat_starting() : m.chat_setting_up_worktree())
    : busy && !awaitingInput && !hasPendingTailTool && !hasStreamingText ? m.chat_thinking() : null;
  const rise = useMessageRise(threadRef, threadInnerRef);

  const threadMounted = launching !== null || (mainView === "chat" && (messages.length > 0 || busy));

  const historyError = !historyQuery.data ? historyQuery.error : null;
  const starterVisible = mainView === "chat" && !embedded && !threadMounted && !contentLoading && !contentError && !historyLoading && !historyError && !currentProject?.scratch && newProject === null;
  const { starters, starterLoading } = useStarterPrompts(projectId, agent, starterVisible);
  const telemetrySurface: FirstActionSurface =
    projectId === DEMO_PROJECT_ID ? "demo" : "project";
  const applyStarterPrompt = (prompt: string) => {
    setSkillMenuDismissed(false);
    composerRef.current?.setText(prompt, prompt.length, { resetHeight: true });
  };
  useComposerPrefill({ projectId, activeId, embedded, stashKey, projectSessions, setSkillMenuDismissed, setComposerCursor });
  useEffect(() => () => composers.leave(stashKey), [composers, stashKey]);
  const requestNewChatFocus = useComposerFocus(
    composerRef,
    composerFocusNonce,
    mainView === "chat" && !contentLoading && !contentError && !historyLoading,
    projectId,
    activeId,
  );
  const { startNewProject, startChatIn } = useStartChat({ projectId, embedded, composer, sidebarProjects, requestNewChatFocus, onActiveSessionChange });
  const demoHintId = useId();
  const { demoHintVisible, dismissDemoHint } = useDemoHint(projectId, draft);
  const {
    scrollToEndRef, stickToBottom, programmaticScroll, transcriptAtBottom,
    updateTranscriptBottom, pinTranscriptToBottom, scrollToTranscriptBottom,
  } = useTranscriptScroll({ threadRef, threadInnerRef, threadMounted, bottomThreshold });
  const leaveTranscriptFeed = useCallback((forward: boolean) => {
    (forward ? composerRef.current : threadRef.current)?.focus();
  }, []);

  const openNewSession = useOpenNewSession({
    projectId, embedded, sideParentSessionId, composer, projectSessions, draftLitSources, setLitDraft, setLaunch, onActiveSessionChangeRef,
  });
  const openModelPicker = () => setModelPickerRequest((request) => request + 1);
  const showResumeDialog = (onImport: (chat: NativeChat) => void) => {
    workspace.dialogs.showCustomDialog({
      component: ResumeDialog,
      props: {
        activeSessionId: activeId,
        cancelRef: resumeCancelRef,
        onResume: (session) => {
          onActiveSessionChange(session.id, { projectId: session.projectId });
        },
        onImport,
      },
      onConfirm: () => {},
      onCancel: "close",
    });
  };
  const commandActions = useComposerCommands({
    projectId, embedded, sideParentSessionId, chat, composer, composerRef, agent, plan, projectSessions, assistantLabel, openNewSession,
    startChatIn, onOpenSideChat, showResumeDialog, onActiveSessionChange, openModelPicker, setSkillMenuDismissed, setSettingsError,
  });
  const commandCompletions = useCommandCompletions({
    draft, edit: composer.edit, composerCursor, setComposerCursor, bashMode, commands, skillMenuDismissed, setSkillMenuDismissed, composerRef,
    activateComposerCommand: commandActions.activateComposerCommand,
  });
  const mentionCompletions = useMentionCompletions({
    draft, composerCursor, bashMode, skillMenuDismissed, setSkillMenuDismissed, projectId, activeId, sessions, chatInfo, composerRef,
  });
  const chipSource = useComposerChips({ draft, bashMode, commands, mentionPaths: mentionCompletions.mentionPaths, attachments, chatInfo });

  const respond = useRespond(projectId, chat, agent);
  const questions = useQuestions(activeId, pendingQuestions, respond, composers);
  const askingNative = questions.part !== null;
  const swarm = useAnswerSwarmQuestion(swarmQuestions, askingNative);
  const askingSwarm = swarm.activeSwarmPart !== null;
  const asking = askingNative || askingSwarm;
  const autoCompactOffered = cacheCold && !busy && !asking && !bashMode && !!activeHarness?.supportsCompaction;
  const attachmentState = useComposerAttachments({
    composer, composerRef, selectedModel, embedded, blocked: asking || connection !== null || contentInert,
  });

  const signIn = useAgentSignIn();
  const failures = useAgentFailures({
    chat, agent, limits, signIn, recoverFailedTurn, compactSession: commandActions.compactSession, openModelPicker, setSettingsError,
  });
  const { agentName, usageLimit, limitName, limitRetry, limitPlan, clearLimit, composerSignIn, failureActions } = failures;
  const send = useSendMessage({
    projectId, mainView, embedded, sideParentSessionId, chat, composer, attachmentState, agent, plan, commands: commandActions, projectSessions,
    openNewSession, setLaunch, rise, pinTranscriptToBottom, canSteerTurn, compactsFirst: autoCompactOffered && !fullContext, usageLimited: !!usageLimit,
    telemetrySurface, openModelPicker, setSkillMenuDismissed, setSettingsError,
    onSent: () => {
      clearRecoveryOverrides();
      setFullContextSessionId(null);
    },
  });
  const runShell = useShellCommand({
    shellCommand, embedded, chat, composer, agent, plan, openNewSession, pinTranscriptToBottom, setSkillMenuDismissed, setSettingsError,
  });
  const turn = useTurnControls({ chat, agent, plan, confirmStop, reseedSession, setSettingsError });

  const { forkTurn, selectBranch } = useTurnForks({ projectId, chat, agent, pinTranscriptToBottom });
  const { searchedPart, findRequest, openFind, closeFind, branchReturn, restoreSearchBranch } = useChatSearch({
    find, onClearSearch, threadRef, embedded, chat, contentLoading, focusedMessage,
    questionPart: questions.part, showQuestion: questions.show, selectBranch, openPlan, openSubagent,
  });

  const compaction = messages.at(-1)?.parts.find((part) => part.tool === "compacted")?.state?.status;
  const compacting = compaction === "running" || (compaction === "completed" && !usageLimit && !limitTimerStopped);
  const sentBehindCompaction = compacting && queued[0]?.dispatchState === "queued" ? queued[0] : null;
  const parked = sentBehindCompaction ? queued.slice(1) : queued;
  const queue = useQueuedMessages({ chat, parked, draft, composerRef, setSettingsError });

  useHotkey("Escape", () => {
    if (commandRegion() !== (embedded ? "right" : "left")) return;
    turn.stop();
    composerRef.current?.focus();
  }, { enabled: busy && mainView === "chat", preventDefault: true, stopPropagation: false, conflictBehavior: "allow" });

  const removeSession = useDeleteChat({ activeSessionId, sidebarProjects, onActiveSessionChangeRef });

  const newTask = () => {
    if (commandRegion() === "right" && document.querySelector(".right-pane [data-side-chat]")) return;
    startChatIn(projectId);
  };
  useHotkey(appHotkeys["task.new"], newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });
  useHotkey(appHotkeys["chat.find"], openFind, { enabled: mainView === "chat" && !contentInert && (embedded ? searchRegion === "right" : searchRegion !== "right"), requireReset: true, ignoreInputs: false, capture: true, conflictBehavior: "allow" });
  useHotkey("Mod+Shift+Enter", newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });
  const questionHotkeys = !contentInert && !contentLoading && !contentError && !historyLoading && connection === null
    && (embedded ? searchRegion === "right" : searchRegion !== "right");

  const railReopen = !shell.railDocked && !embedded && (
    <SidebarToggle open={false} onClick={shell.showRail} className="ms-2.5 max-md:ms-1 mac-titlebar:invisible mac-titlebar:ms-titlebar-inset" />
  );
  const railClosedControls = railReopen && (
    <div className="flex items-center gap-1">
      {railReopen}
      <Tooltip interactive content={m.chat_panel_new_chat()} className="rounded-md">
        <IconButton aria-label={m.chat_panel_new_chat()} onClick={shell.newChat}><SquarePen size={16} /></IconButton>
      </Tooltip>
    </div>
  );

  if (mainView !== "chat") {
    return (
      <>
        <section inert={contentInert} className="chat-pane flex-1 min-w-0 flex flex-col bg-background min-h-0">
          {mainView === "project" && !shell.railDocked && <div className="mac-titlebar-spacer flex h-12 mac-titlebar:h-titlebar shrink-0 items-center">{railClosedControls}</div>}
          {mainView !== "project" && <SettingsHeader active={mainView} onSelect={onSelectMainView} onPreload={preloadSettingsTab} leading={railReopen} />}
          {/* Keyed per view so no tab inherits the chat thread's or another tab's scroll offset. */}
          <div key={mainView} className="settings-view-scroll flex-1 min-h-0 overflow-y-auto [scrollbar-gutter:stable_both-edges] max-md:[scrollbar-gutter:auto]">
            {contentError ? <div role="alert" className="p-6 text-subtext">{contentError}<Button onClick={onRetryContent}>{m.app_retry()}</Button></div>
              : contentLoading ? <LoadingRow className="p-6"><Spinner />{m.chat_panel_loading_conversation()}</LoadingRow> : children}
          </div>
        </section>
      </>
    );
  }

  return (
    <>
      <section inert={contentInert} data-side-chat={embedded || undefined} className="chat-pane relative flex-1 min-w-0 flex flex-col bg-background min-h-0 has-[>.workspace-tools]:[--toolbar-space:3.5rem] has-[>.workspace-tools[data-paired]]:[--toolbar-space:6.5rem]">
        {/* Header — session title on the left, end-pane view switchers on the
          right, fading into the chat below (sessions live in the rail). */}
        <ChatHeader
          railClosedControls={railClosedControls}
          activeSession={activeSession}
          sessions={sessions}
          activeTitleReveal={activeTitleReveal}
          busy={busy}
          projectName={projectName}
          savesProject={savesProject}
          embedded={embedded}
          hideDelete={hideDelete}
          confirmStop={confirmStop}
          findOpen={findRequest !== null}
          onOpenDelegate={onOpenDelegate}
          onRename={(session, title) => mutPatchChatSession.run(workspace, session, { title })}
          onTitleDone={() => composerRef.current?.focus()}
          onRemove={removeSession}
          onStop={turn.confirmThenStop}
          onFind={openFind}
        />

        {headerTools}
        <span role="status" className="sr-only">{firstTurnStarting ? statusLine : null}</span>
        {findRequest !== null && <div className="relative z-30 shrink-0 px-4">
          <ChatSearch key={sessionsOptions.queryKey[1]} projectId={projectId} sessionId={activeId} projects={sidebarProjects} assistantLabel={assistantLabel} focusRequest={findRequest} embedded={embedded}
            onOpen={onOpenSearchHit} onClose={closeFind} branchReturn={branchReturn?.sessionId === activeId && !busy ? restoreSearchBranch : undefined}
            pendingMessageId={busy && focusedMessage?.sessionId === activeId && !messages.some((message) => message.id === focusedMessage.messageId) ? focusedMessage.messageId : undefined} />
        </div>}
        {contentError ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-5 text-subtext" role="alert">
            <p>{contentError}</p><Button onClick={onRetryContent}>{m.app_retry()}</Button>
          </div>
        ) : historyError ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-5 text-subtext" role="alert">
            <p>{historyError.message}</p>
            <Button onClick={() => void historyQuery.refetch()}>{m.app_retry()}</Button>
          </div>
        ) : (historyLoading || (contentLoading && activeId)) && !launching ? (
          <ChatLoadingSkeleton />
        ) : !threadMounted && (activeSession?.sideParentSessionId || sideParentSessionId) ? (
          <div className="chat-empty min-h-0 flex flex-1 flex-col items-center justify-center-safe gap-3 overflow-y-auto px-8 max-md:px-4 max-md:py-5 before:h-5 before:shrink-0 after:h-5 after:shrink-0 text-center text-subtext">
            <MessagesSquare size={22} />
            <p className="m-0 text-balance">{m.side_chat_empty()}</p>
          </div>
        ) : !threadMounted ? (
          <NewChatStarters
            starters={starters}
            loading={starterLoading}
            inert={connection !== null}
            onPick={(prompt, index, edit) => {
              workspace.api.captureUiEvent({ name: "project_starter_clicked", slot: index + 1 });
              workspace.api.captureUiEvent({
                name: "first_action",
                surface: telemetrySurface,
                action: "starter_click",
              });
              const composerEmpty = !draft.trim() && annotations.length === 0;
              if (edit || !activeHarness?.agentReady || !composerEmpty) applyStarterPrompt(prompt);
              else void send({ starter: prompt });
            }}
          />
        ) : (
          <div
            className="chat-thread flex-1 min-h-0 overflow-y-auto [overflow-anchor:none] [scrollbar-gutter:stable_both-edges] max-md:[scrollbar-gutter:auto]"
            ref={threadRef}
            tabIndex={0}
            role="region"
            aria-label={activeSession?.title?.trim() || m.chat_untitled()}
            onScroll={(event) => {
              updateTranscriptBottom(event.currentTarget);
              transcriptSelection.dismiss();
            }}
          >
            {/* Clips the rows' bleed, and the launch rise at the composer, since a transform still extends the scroll range. */}
            <div className="min-h-full overflow-hidden supports-[overflow:clip]:overflow-clip">
            <div className={`chat-thread-inner max-w-readable my-0 mx-auto pt-4 px-4 ${saveProject ? "pb-14" : "pb-8"} flex flex-col gap-4`} ref={threadInnerRef}>
              <ChatImageScope projectId={projectId} sessionId={activeId}>
                <ChatLinksContext value={chatLinks}>
                <Transcript
                  key={`${sessionsOptions.queryKey[1]}:${activeId}`}
                  scrollRef={threadRef}
                  scrollToEndRef={scrollToEndRef}
                  stickToBottom={stickToBottom}
                  onPinToBottom={pinTranscriptToBottom}
                  messages={launchMessages ?? messages}
                  allMessages={launchMessages ?? allMessages}
                  canFork={canFork && !launching}
                  onFork={forkTurn}
                  onSelectFork={selectBranch}
                  busy={busy}
                  onOpenFile={openFileInSession}
                  onOpenRun={onOpenRun}
                  onOpenSpawnedSession={openSpawnedSessionInBackground}
                  runExperimentName={runExperimentName}
                  onOpenExperiment={onOpenExperiment}
                  experimentName={experimentName}
                  onRespond={respond}
                  onOpenPlan={openPlan}
                  onOpenSubagent={openSubagent}
                  recoveringTurnId={recoveringTurnId}
                  onRecover={limitRetry ? undefined : recoverFailedTurnInBackground}
                  failure={failureActions}
                  skills={transcriptSkills}
                  delegates={delegates}
                  onOpenDelegate={onOpenDelegate}
                  focusedMessageId={focusedMessage?.sessionId === activeId ? focusedMessage.messageId : null}
                  focusedPartId={focusedMessage?.spawnPartId ?? focusedMessage?.partId}
                  focusNonce={focusedMessage?.nonce}
                  searchQuery={!focusedMessage?.spawnPartId && searchedPart?.prompt?.kind !== "plan" ? focusedMessage?.query : undefined}
                  programmaticScroll={programmaticScroll}
                  highlightName={embedded ? "side-chat-search" : "chat-search"}
                  assistantLabel={assistantLabel}
                  checkinFrom={swarmHostId}
                  onLeaveFeed={leaveTranscriptFeed}
                />
                </ChatLinksContext>
              {busy && awaitingInput && (
                <div className="flex items-center gap-2 text-subtext text-sm pt-0.5 px-0 pb-2 italic">{m.chat_panel_waiting_for_your_input()}</div>
              )}
              {statusLine && (
                <div ref={rise.statusLineRef} className="text-base pt-0.5 px-1 pb-2">
                  <span className="tool-running-shimmer">{statusLine}</span>
                </div>
              )}
              {/* Below everything the turn shows until its agent reads them; each then moves to where it did. */}
              <PendingSentMessages
                unreadSteers={unreadSteers}
                sentBehindCompaction={sentBehindCompaction}
                chatLinks={chatLinks}
                runExperimentName={runExperimentName}
                onOpenFile={openFileInSession}
                onOpenRun={onOpenRun}
                onRemove={queue.cancelQueued}
              />
              </ChatImageScope>
            </div>
            </div>
          </div>
        )}

        {transcriptSelection.action && (
          <Button
            type="button"
            size="small"
            className="chat-selection-action fixed z-50 shadow-control"
            style={{
              left: transcriptSelection.action.x,
              top: transcriptSelection.action.top,
              transform: "translateX(-50%)",
            }}
            onMouseDown={(event) => event.preventDefault()}
            onClick={transcriptSelection.add}
          >
            <MessageSquareQuote size={14} />
            {m.chat_panel_ask_about_this()}
          </Button>
        )}

        {/* Docked while a plan awaits a decision, so the approval controls never
          scroll away. Actions mirror the (now compact) inline card's wire. */}
        <div inert={contentLoading || Boolean(contentError) || historyLoading} className={`composer flex flex-col px-3 pb-3 ${questions.part ? "min-h-0" : "shrink-0"} relative z-4 bg-background w-full max-w-readable my-0 mx-auto`}>
          {threadMounted && (
            <Tooltip interactive content={m.chat_scroll_to_bottom()} className={`absolute bottom-full left-1/2 z-5 ${saveProject ? "mb-14" : "mb-6"} -translate-x-1/2 transition-opacity duration-150 ease-standard ${transcriptAtBottom ? "pointer-events-none opacity-0" : "opacity-100"}`}>
              <IconButton
                className="h-9 w-9 rounded-full border border-border bg-background shadow-control"
                aria-label={m.chat_scroll_to_bottom()}
                inert={transcriptAtBottom}
                onClick={scrollToTranscriptBottom}
              >
                {busy && !awaitingInput ? (
                  <MoreHorizontal size={18} className="tool-running-shimmer-icon" />
                ) : (
                  <ArrowDown size={16} />
                )}
              </IconButton>
            </Tooltip>
          )}
          {saveProject && (
            <div className="pointer-events-none absolute inset-x-3 bottom-full z-5 mb-2.5 flex items-center">
              <div className="pointer-events-auto flex w-fit max-w-full items-center rounded-md shadow-control">
                {saveProject.session.pendingProject ? <PendingProjectMove session={saveProject.session} /> : (
                  <Button className="gap-2 font-normal" onClick={() => showCreateProject(workspace, saveProject.project, saveProject.session)}>
                    <FolderPlus size={14} aria-hidden="true" />{m.create_project_save()}
                  </Button>
                )}
              </div>
            </div>
          )}
          {activeId && (
            <RunBanner
              key={activeId}
              sessionId={activeId}
              agent={assistantLabel}
              members={swarmQuestions?.members}
              onOpenRun={onOpenRun}
              onOpenRunPage={onOpenRunPage}
            />
          )}
          {!busy && activeId && <BackgroundTaskBanner sessionId={activeId} background={activeSession?.background} />}
          {/* Inside the composer so the composer's popovers (mode/model pickers,
            z 50 within this stacking context) layer above the strip — as a
            sibling, the composer's own z-index: 4 capped them below it. */}
          {/* Hidden while a submitted revision is in flight so the outgoing
            card never sits there looking actionable; the revised card swaps
            in when it arrives (effect above). The transcript status covers
            the interim ("Waiting for your input…" for a beat until the old
            card's resolve broadcast lands, then Working…). */}
          {pendingPlan && !(revisingPlan && pendingPlan.promptId === revisingPlan.promptId) && (
            <PlanStrip
              synthesized={pendingPlan.synthesized}
              agentLabel={assistantLabel}
              showResumeModes={activeSession?.harness === "claude-code"}
              onView={(intent) => openPlan?.(pendingPlan.plan, pendingPlan.promptId, intent)}
              onApprove={(resumeMode) => {
                void respond({
                  promptId: pendingPlan.promptId,
                  approve: true,
                  ...(resumeMode ? { resumeMode } : {}),
                });
              }}
              onReject={() => { void respond({ promptId: pendingPlan.promptId, approve: false }); }}
              onRevise={(note) => {
                if (activeId) setRevising({ sessionId: activeId, promptId: pendingPlan.promptId });
                void respond({ promptId: pendingPlan.promptId, approve: false, note });
              }}
            />
          )}
          <QueuedMessages
            activeId={activeId}
            parked={parked}
            queue={queue}
            paused={paused}
            canSteerTurn={canSteerTurn}
            usageLimit={usageLimit}
            limitTimerStopped={limitTimerStopped}
            limitReached={Boolean(limitTurn)}
          />
          {standing.length > 0 && (
            <div className="max-h-[30vh] overflow-y-auto">
              {standing.map((attempt) => (
                <UnconfirmedSend
                  key={attempt.id}
                  attempt={attempt}
                  onPutBack={!creatingChat && !askingNative ? () => {
                    if (askingSwarm) swarmQuestions?.onHide?.();
                    setSettingsError(composers.putBack(attempt.id, stashKey) ? null : m.chat_put_back_blocked());
                    composerRef.current?.focus("end");
                  } : undefined}
                  onDiscard={() => {
                    composers.settle(attempt.id);
                    composerRef.current?.focus();
                  }}
                />
              ))}
            </div>
          )}
          {demoHintVisible && (
            <DemoRunHint
              id={demoHintId}
              onDismiss={() => {
                dismissDemoHint();
                composerRef.current?.focus();
              }}
            />
          )}
          {!embedded && !activeId && !launching && onImportProject && (
            <NewChatProjectPicker
              runtime={runtime}
              projects={sidebarProjects}
              activity={projectActivity}
              projectId={projectId}
              projectName={projectName}
              draftName={newProject ?? undefined}
              pickerMachines={pickerMachines}
              pickerProjects={pickerProjects}
              pickerActivity={pickerActivity}
              onDraftNameChange={setNewProject}
              onNewProject={startNewProject}
              onImport={() => onImportProject(draft)}
              onSelect={startChatIn}
            />
          )}
          <RemoteConnectionStrip />
          {limitName && (
            <LimitBanner
              agent={autoDir(limitName)}
              resetAt={usageLimit?.resetAt ?? null}
              sessionId={activeId ?? undefined}
              stopped={limitTimerStopped && (!limitTurn || !!usageLimit)}
              queued={queued.length}
              plan={limitPlan}
              retry={limitRetry && {
                run: () => void recoverFailedTurn(limitRetry.turnId, limitRetry.action),
                busy: busy || recoveringTurnId !== null,
                recovering: recoveringTurnId === limitRetry.turnId,
              }}
              clear={clearLimit}
            />
          )}
          <PendingSwarmProposal
            prompts={prompts}
            projectId={projectId}
            activeId={activeId}
            respond={respond}
            onOpenAgentSettings={() => onSelectMainView("agents")}
            onLaunchSwarm={onLaunchSwarm}
            onSwarmStarted={onSwarmStarted}
            onActiveSessionChange={onActiveSessionChange}
            onOpenSideChat={onOpenSideChat}
          />
          {pendingEnv && <EnvRequestDock key={pendingEnv.id} part={pendingEnv} projectId={projectId} onRespond={respond} />}
          {composerTop}
          <div inert={connection !== null} className={`composer-frame flex flex-col min-h-0 rounded-xl bg-surface${connection ? " opacity-60" : ""}`} data-onboarding="composer">
            <ComposerBox
              projectId={projectId}
              embedded={embedded}
              chat={chat}
              composer={composer}
              composerRef={composerRef}
              agent={agent}
              failures={failures}
              attachmentState={attachmentState}
              commandCompletions={commandCompletions}
              mentionCompletions={mentionCompletions}
              chipSource={chipSource}
              questions={questions}
              swarm={swarm}
              bashMode={bashMode}
              swarmProposed={Boolean(dockedSwarmProposal)}
              settingsError={settingsError}
              demoHintId={demoHintVisible ? demoHintId : undefined}
              notice={activeHarness && (composerSignIn || !activeHarness.agentReady) && (
                <AgentNotReady
                  activeHarness={activeHarness}
                  agentName={agentName}
                  composerSignIn={composerSignIn}
                  signInDisabled={busy || recoveringTurnId !== null}
                  onRunSetup={onRunSetup}
                />
              )}
              questionDock={questions.part ? (
                <QuestionDock
                  key={questions.part.id}
                  part={questions.part}
                  index={questions.index}
                  total={questions.total}
                  picked={questions.answer.picked}
                  disabled={questions.busy}
                  hotkeys={questionHotkeys}
                  searchTarget={focusedMessage?.partId === questions.part.id}
                  onPick={questions.pick}
                />
              ) : (
                <SwarmQuestionDock swarm={swarm} hotkeys={questionHotkeys} onInspectMember={swarmQuestions?.onInspectMember} />
              )}
              controls={(
                <ComposerControls
                  chat={chat}
                  composer={composer}
                  agent={agent}
                  questions={questions}
                  swarm={swarm}
                  turn={turn}
                  shellCommand={shellCommand}
                  bareLitReview={bareLitReview}
                  researching={researching}
                  demoHintVisible={demoHintVisible}
                  autoCompactOffered={autoCompactOffered}
                  fullContext={fullContext}
                  onToggleFullContext={() => setFullContextSessionId(fullContext ? null : activeId)}
                  onAttach={attachmentState.addFiles}
                  send={send}
                  runShell={runShell}
                />
              )}
              onSubmit={(e) => {
                if (askingNative) questions.next();
                else if (askingSwarm) void swarm.askDirectorFromSwarmQuestion(send);
                else if (bashMode) void runShell();
                else void send({ queue: matchesKeyboardEvent(e, "Mod+Enter") });
              }}
            />
            <ComposerBar
              embedded={embedded}
              chat={chat}
              composer={composer}
              composerRef={composerRef}
              agent={agent}
              plan={plan}
              commandActions={commandActions}
              dataSources={dataSources}
              litSources={litSources}
              composerLeading={composerLeading}
              bashMode={bashMode}
              bareLitReview={bareLitReview}
              swarmProposed={Boolean(dockedSwarmProposal)}
              researching={researching}
              remote={runtime.kind === "ssh"}
              hidePermissions={hidePermissions}
              lockAgentSettings={lockAgentSettings}
              contentInert={contentInert}
              modelPickerRequest={modelPickerRequest}
              onOpenAgentSettings={() => onSelectMainView("agents")}
            />
          </div>
        </div>
      </section>
      <EscapeScope enabled={dataSources.open} onEscape={() => dataSources.setOpen(false)} />
      <EscapeScope enabled={swarm.activeSwarmQuestion !== null && Boolean(swarmQuestions?.onHide)} onEscape={() => swarmQuestions?.onHide?.()} />
      <EscapeScope enabled={!asking && (commandCompletions.skillMenuOpen || mentionCompletions.mentionMenuOpen)} onEscape={() => setSkillMenuDismissed(true)} />
    </>
  );
}
