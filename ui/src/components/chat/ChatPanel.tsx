import type { LogSeek } from "@/api/logWindow";
import { useMachines } from "@/hooks/useMachines";
import { useCallback, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type Dispatch, type SetStateAction } from "react";
import { useTitleReveals } from "@/hooks/useTitleReveals";
import { useWorkspace } from "@/hooks/useWorkspace";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { commandRegion, subscribeCommandRegion } from "@/utils/keyboardRegion";
import { ChatSearch } from "./ChatSearch";
import { PendingProjectMove, showCreateProject } from "@/components/projects/NoProject";
import { mutClearUsageLimit } from "@/mutations/settings";
import { useShell } from "@/components/sidebar/Shell";
import { mutRespondChat } from "@/mutations/chat";
import { useMutate } from "@clo/react-mutation";
import { harnessDisplayName, harnessLabel, knownHarness, sameAgent, type ModelSelection } from "@/utils/chat/modelSelection";
import { useAgentSignIn } from "@/components/settings/HarnessSetupDialog";
import { RemoteConnectionStrip, usable, useRemoteConnection } from "@/components/layout/RemoteRuntime";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { m } from "@/paraglide/messages.js";
import { matchesKeyboardEvent, useHotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "@/utils/hotkeys";
import { autoDir, ltr } from "@/utils/i18n";
import { ArrowDown, FlaskConical, FolderPlus, Plus, SquarePen, MessageSquareQuote, MessagesSquare, MoreHorizontal, X } from "lucide-react";
import { DEMO_PROJECT_ID, DEMO_RUN_EXPERIMENT_PROMPT, harnessModelLabel, type RuntimeInfo, type Run } from "@/api/api";
import type { SearchHit, RespondReq } from "@/api/api.gen";
import { getLocale } from "@/paraglide/runtime.js";
import { streamTailIsText, streamTailTool } from "@/utils/chat/chatRendering";
import type { OpenTranscriptTarget } from "./ActivityLabel";
import { showAlert } from "@/utils/showAlert";
import { useChatLitSources } from "./LitSourcesPicker";
import { ChatImageScope } from "@/components/files/Md";
import { UnconfirmedSend } from "./UnconfirmedSend";
import { ChatLinksContext, type ChatLinks } from "./ChatLinks";
import { PlanStrip } from "./PlanStrip";
import { RunBanner } from "@/components/runs/RunBanner";
import { BackgroundTaskBanner } from "./BackgroundTaskBanner";
import { LimitBanner } from "./LimitBanner";
import { SettingsHeader, type SettingsTab } from "@/components/settings/SettingsPage";
import { harnessSetupPath } from "@/utils/harnesses";
import { SkillMenu } from "./SkillMenu";
import { MentionMenu } from "./MentionMenu";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { ComposerEditor } from "./ComposerEditor";
import { SidebarToggle } from "@/components/layout/Header";
import { usePopover } from "@/hooks/usePopover";
import { renderNote } from "./agentNote";
import { ResumeDialog } from "./ResumeDialog";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { Button, IconButton, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { TooltipIconButton } from "@/components/ui/TooltipIconButton";
import { QuestionDock, useQuestions } from "./QuestionDock";
import { EnvRequestDock } from "./EnvRequestCard";
import type { SwarmDetail } from "@/api/api";
import { SwarmProposalDock, type SwarmLaunchRequest } from "@/components/swarm/SwarmProposalDock";
import { useTranscriptSelection, useAnnotationHighlights, ComposerAnnotations, type SelectionAction } from "./Annotations";
import { findPartById } from "./ToolRows";
import { Transcript, type FocusedMessage } from "./Transcript";
import { useChat } from "./useChat";
import { useComposer } from "./useComposer";
import { useAgentSelection } from "./useAgentSelection";
import { usePlanMode } from "./usePlanMode";
import { useNewChat } from "./useNewChat";
import { useComposerCommands } from "./useComposerCommands";
import { useComposerCompletion } from "./useComposerCompletion";
import { useComposerAttachments } from "./useComposerAttachments";
import { useSwarmQuestions, type SwarmQuestionList } from "./useSwarmQuestions";
import { useAutoCompact } from "./useAutoCompact";
import { useTranscriptScroll } from "./useTranscriptScroll";
import { useTurnControls } from "./useTurnControls";
import { useQueuedMessages } from "./useQueuedMessages";
import { useSendMessage } from "./useSendMessage";
import { useShellCommand } from "./useShellCommand";
import { useChatSearch } from "./useChatSearch";
import { agentFailures } from "@/utils/chat/agentFailures";
import { errorText } from "@/utils/errorText";
import { ChatHeader } from "./ChatHeader";
import { ComposerActions } from "./ComposerActions";
import { ComposerBar } from "./ComposerBar";
import { NewChatProjectPicker } from "./NewChatProjectPicker";
import { NewChatStarters } from "./NewChatStarters";
import { PendingSentMessages } from "./PendingSentMessages";
import { QueuedMessages } from "./QueuedMessages";
import { SwarmQuestionDock } from "./SwarmQuestionDock";

const SkeletonLines = ({ widths }: { widths: string[] }) => (
  <div className="flex shrink-0 flex-col gap-3">
    {widths.map((width, index) => <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />)}
  </div>
);

const DismissButton = ({ onClick }: { onClick: () => void }) => (
  <TooltipIconButton label={m.chat_panel_dismiss_demo_hint()} size="small" onClick={onClick}><X size={14} /></TooltipIconButton>
);

export function ChatPanel({
  projectId, projectName, contentLoading = false, contentError = null, onRetryContent, contentInert = false, onImportProject, mainView,
  onSelectMainView, onOpenFile, onOpenRun, onOpenRunPage, runExperimentName, chatInfo, onOpenMessage, onOpenSearchHit, onClearSearch, focusedMessage,
  onOpenExperiment, experimentName, onOpenPlan, onOpenSubagent, runtime, composerFocusNonce = 0, find, activeSessionId: activeId,
  onActiveSessionChange, preferredAgent, onPreferredAgentChange, embedded = false, region = embedded ? "right" : "left", lockAgentSettings = false, hidePermissions = false,
  hideDelete = false, confirmStop = false, headerTools, composerLeading, composerTop, swarmQuestions, sideParentSessionId, sharedDraftKey, onOpenSideChat,
  onLaunchSwarm, onSwarmStarted, pendingSwarmSourceSessionId, onOpenDelegate, onRunSetup, children,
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
  onOpenFile?: (path: string, sessionId: string | undefined, line: number | undefined, exp: string | undefined, ref: string | undefined, intent: TabOpenIntent) => void;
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
  onOpenPlan?: (plan: string, sessionId: string, promptId: string, intent: TabOpenIntent) => void;
  onOpenSubagent?: (sessionId: string, spawnPartId: string, label: string | undefined, intent: TabOpenIntent) => void;
  runtime: RuntimeInfo;
  composerFocusNonce?: number;
  find?: readonly [number | null, Dispatch<SetStateAction<number | null>>];
  activeSessionId: string | null;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void;
  preferredAgent: ModelSelection | null;
  onPreferredAgentChange: (selection: ModelSelection) => Promise<void>;
  embedded?: boolean;
  region?: "left" | "right";
  lockAgentSettings?: boolean;
  hidePermissions?: boolean;
  hideDelete?: boolean;
  confirmStop?: boolean;
  headerTools?: React.ReactNode;
  composerLeading?: React.ReactNode;
  composerTop?: React.ReactNode;
  swarmQuestions?: SwarmQuestionList | null;
  sideParentSessionId?: string;
  sharedDraftKey?: string;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  onLaunchSwarm?: (request: SwarmLaunchRequest) => void;
  onSwarmStarted?: (detail: SwarmDetail) => void;
  pendingSwarmSourceSessionId?: string | null;
  onOpenDelegate?: (sessionId: string, projectId?: string) => void;
  children?: React.ReactNode;
}) {
  const workspace = useWorkspace();
  const {
    dialogs, composers, call,
    api: { captureUiEvent },
    queries: { listProjectsQuery, listProjectActivityQuery, listProjectSwarmsQuery, getUiStateQuery, getHarnessSetupCommandsQuery, getProjectStarterPromptsQuery },
  } = workspace;
  const machineSelection = useMachines();
  const shell = useShell();
  const router = useRouter();
  const preloadSettingsTab = useCallback((tab: SettingsTab) => {
    void router.preloadRoute({
      to: "/projects/$projectId/settings/$tab",
      params: { projectId, tab },
    }).catch(() => {});
  }, [router, projectId]);
  const { data: sidebarProjects = [] } = useQuery({ ...listProjectsQuery(), enabled: !embedded });
  const { data: projectActivity = [] } = useQuery({ ...listProjectActivityQuery(), enabled: !embedded });
  const pickerMachines = !embedded && !machineSelection.oneMachine && machineSelection.hosts.length > 0 ? machineSelection.machines : [];
  const pickerReachable = pickerMachines.map((machine) => !machine.session || usable(machine.session.status));
  const pickerProjects = useQueries({
    queries: pickerMachines.map((machine, index) => ({ ...machine.workspace.queries.listProjectsQuery(), enabled: pickerReachable[index] })),
  });
  const pickerActivity = useQueries({
    queries: pickerMachines.map((machine, index) => ({ ...machine.workspace.queries.listProjectActivityQuery(), enabled: pickerReachable[index] })),
  });
  const { data: projectSwarms } = useQuery({ ...listProjectSwarmsQuery(projectId), enabled: !embedded });
  const swarmHostId = projectSwarms?.find((swarm) => swarm.companionSessionId === activeId)?.sessionId ?? null;
  const currentProject = sidebarProjects.find((project) => project.id === projectId);
  const { data: uiState } = useQuery(getUiStateQuery());
  const titleReveals = useTitleReveals();
  const connection = useRemoteConnection();
  const searchRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  const ownsSearchRegion = region === "right" ? searchRegion === "right" : searchRegion !== "right";
  const chatLinks = useMemo<ChatLinks | null>(
    () => (chatInfo && onOpenDelegate && onOpenMessage ? { chat: chatInfo, onOpenChat: onOpenDelegate, onOpenMessage } : null),
    [chatInfo, onOpenDelegate, onOpenMessage],
  );

  const chat = useChat({ projectId, activeId, mainView, embedded, sideParentSessionId, onActiveSessionChange });
  const { openSession, messages, allMessages, prompts, selectBranch, busy, historyQuery, historyLoading, projectVisitRef, scopeRef } = chat;
  const historyError = !historyQuery.data ? historyQuery.error : null;
  const contentReady = !contentLoading && !contentError && !historyLoading;
  const assistantLabel = openSession ? harnessLabel(openSession.harness, openSession.harnessName) : m.chat_the_agent();
  const composer = useComposer(chat, sharedDraftKey);
  const { draft, annotations, missing, newProject, attempts, stashKey, edit, composerRef, bashMode, setMenuDismissed, setSettingsError } = composer;
  const agent = useAgentSelection(chat, composer, { preferredAgent, onPreferredAgentChange });
  const { activeHarness, composerSelection, selectedModel, limitTurn, limitTimerStopped, usageLimit, usage, withFullAccess } = agent;
  const plan = usePlanMode(chat, composer, agent);
  const newChat = useNewChat(chat, composer, { focusNonce: composerFocusNonce, focusable: mainView === "chat" && contentReady });
  const { launchMessages, startChatIn } = newChat;
  const launching = launchMessages !== null;
  const cancelResumeRef = useRef<(() => void) | null>(null);
  const commands = useComposerCommands({
    chat, composer, agent, plan, newChat, assistantLabel, onOpenSideChat,
    showResumeDialog: (onImport) => dialogs.showCustomDialog({
      component: ResumeDialog,
      props: {
        activeSessionId: activeId,
        cancelRef: cancelResumeRef,
        onResume: (session) => onActiveSessionChange(session.id, { projectId: session.projectId }),
        onImport,
      },
      onConfirm: () => {},
      onCancel: "close",
    }),
  });
  const paperSearch = useDebouncedValue(composer.mentionQuery ?? "", 200);
  const completion = useComposerCompletion(chat, composer, agent, commands, { paperSearch, chatInfo });
  const { awaitingInput, plan: pendingPlan } = prompts;
  const [revising, setRevising] = useState<{ sessionId: string; promptId: string } | null>(null);
  const revisingPlan = revising?.sessionId === activeId && revising.promptId === pendingPlan?.promptId;
  const { busySessions } = chat.state;
  useEffect(() => {
    if (!revising) return;
    const stillBusy = busySessions.has(revising.sessionId);
    const replaced = revising.sessionId === activeId && pendingPlan && pendingPlan.promptId !== revising.promptId;
    if (!stillBusy || replaced) setRevising(null);
  }, [revising, pendingPlan, busySessions, activeId]);

  const allMessagesRef = useRef(allMessages);
  allMessagesRef.current = allMessages;
  const withFullAccessRef = useRef(withFullAccess);
  withFullAccessRef.current = withFullAccess;
  const respond = useCallback(
    (answer: RespondReq): Promise<boolean> => {
      if (!activeId) return Promise.resolve(false);
      const deliver = () => mutRespondChat.runAsHeadlessPromise(workspace, { id: activeId, projectId }, answer, {}).then(() => true, (error: unknown) => {
        showAlert(errorText(error), "error");
        return false;
      });
      const endTurnApproval = () => {
        const prompt = allMessagesRef.current
          .map((message) => findPartById(message.parts, answer.promptId))
          .find(Boolean)?.prompt;
        return prompt?.kind === "permission" && !prompt.nativeId;
      };
      const bypass = answer.approve === true
        && (answer.resumeMode === "bypassPermissions" || (!answer.resumeMode && endTurnApproval()));
      return new Promise((resolve) =>
        withFullAccessRef.current(bypass, () => void deliver().then(resolve), () => resolve(false)));
    },
    [workspace, activeId, projectId],
  );

  const questions = useQuestions(activeId, prompts.questions, respond, composers);
  const swarm = useSwarmQuestions(swarmQuestions, questions.part !== null);
  const asking = questions.part !== null || swarm.part !== null;
  const composerKey = questions.key ?? swarm.key ?? stashKey;
  const composerText = questions.part ? questions.answer.draft : swarm.part ? swarm.answer.draft : draft;
  const autoCompact = useAutoCompact(chat, !asking && !bashMode && !!activeHarness?.supportsCompaction);
  const attachments = useComposerAttachments(chat, composer, agent, !asking && connection === null && !contentInert);

  const savesProject = !embedded && Boolean(openSession?.pendingProject || currentProject?.scratch);
  const saveProject = savesProject && openSession && currentProject && !launching
    ? { project: currentProject, session: openSession }
    : null;
  const threadMounted = launching || (mainView === "chat" && (messages.length > 0 || busy));
  const scroll = useTranscriptScroll(threadMounted, saveProject ? 14 : 60);
  const { threadRef, threadInnerRef, pinToBottom } = scroll;
  const firstTurnStarting = launching || (busy && allMessages.length === 1);
  const sideChat = Boolean(openSession?.sideParentSessionId || sideParentSessionId);
  const statusLine = firstTurnStarting ? (sideChat ? m.chat_starting() : m.chat_setting_up_worktree())
    : busy && !awaitingInput && streamTailTool(messages) == null && !streamTailIsText(messages) ? m.chat_thinking() : null;
  const turn = useTurnControls({ chat, agent, setSettingsError, planOverride: plan.planOverride, pinToBottom });
  const { recoverTurn, recoveringTurnId } = turn;
  const { composerSignIn, failure } = agentFailures(messages, agent, { signIn: useAgentSignIn(), recoverTurn, compactSession: commands.compactSession });
  const queue = useQueuedMessages(chat, composer, agent);
  const send = useSendMessage({ chat, composer, attachments, agent, plan, newChat, scroll, autoCompact });
  const sendDraft = (options?: { queue: boolean }) => {
    if (!agent.switchingAgent && !commands.runDraftCommand()) void send(options);
  };
  const runShell = useShellCommand({ chat, composer, agent, plan, newChat, pinToBottom });

  const openPlan = useMemo(() => onOpenPlan && activeId
    ? (plan: string, promptId: string, intent: TabOpenIntent) => onOpenPlan(plan, activeId, promptId, intent)
    : undefined, [onOpenPlan, activeId]);
  const openSubagent = useMemo(() => onOpenSubagent && activeId
    ? (spawnPartId: string, label: string | undefined, intent: TabOpenIntent) => onOpenSubagent(activeId, spawnPartId, label, intent)
    : undefined, [onOpenSubagent, activeId]);
  const openFileInSession = useMemo(() => onOpenFile && ((path: string, line: number | undefined, exp: string | undefined, ref: string | undefined, intent: TabOpenIntent) =>
    onOpenFile(path, activeId ?? undefined, line, exp, ref, intent)), [onOpenFile, activeId]);

  const focusedHere = focusedMessage?.sessionId === activeId ? focusedMessage : null;
  const searchedPart = useMemo(() => {
    if (!focusedHere?.partId) return undefined;
    const message = allMessages.find((message) => message.id === focusedHere.messageId);
    return message && findPartById(message.parts, focusedHere.partId);
  }, [focusedHere, allMessages]);
  const { findRequest, openFind, closeFind, returnToBranch } = useChatSearch(chat, {
    find, onClearSearch, threadRef, focusedMessage: focusedHere, searchedPart, contentLoading, question: questions.part, openPlan, openSubagent,
  });
  const showQuestion = questions.show;
  const searchedPartId = focusedHere?.partId;
  useEffect(() => {
    if (searchedPartId) showQuestion(searchedPartId);
  }, [searchedPartId, showQuestion]);

  const addTranscriptSelection = useCallback((selection: Pick<SelectionAction, "text" | "range">) => {
    edit({ annotations: [...composers.stashOf(stashKey).annotations, { id: `annotation-${crypto.randomUUID()}`, ...selection }] });
    composerRef.current?.focus();
  }, [composers, stashKey, edit, composerRef]);
  const transcriptSelection = useTranscriptSelection(threadInnerRef, addTranscriptSelection);
  const { dismiss: dismissTranscriptSelection } = transcriptSelection;
  useAnnotationHighlights(annotations, embedded ? "side-chat-annotations" : "chat-annotations");
  useEffect(() => {
    const cancelResume = () => cancelResumeRef.current?.();
    cancelResume();
    dismissTranscriptSelection();
    return cancelResume;
  }, [activeId, projectId, dismissTranscriptSelection]);
  const leaveTranscriptFeed = useCallback((forward: boolean) => {
    (forward ? composerRef.current : threadRef.current)?.focus();
  }, [composerRef, threadRef]);
  const openSpawnedSession = useCallback((sessionId: string) => {
    const visit = projectVisitRef.current;
    const scope = scopeRef.current;
    const stillHere = () => projectVisitRef.current === visit && scopeRef.current === scope;
    call("chats.get", { id: sessionId }, null)
      .then(({ session }) => { if (stillHere()) onOpenDelegate?.(sessionId, session.projectId); })
      .catch((error: unknown) => { if (stillHere()) showAlert(errorText(error), "error"); });
  }, [onOpenDelegate, call, projectVisitRef, scopeRef]);

  const dataSources = usePopover();
  const litSources = useChatLitSources(projectId, activeId, sideParentSessionId ?? null, newChat.draftLitSources, newChat.setDraftLitSources);
  const researching = openSession?.researching === true && uiState?.keepResearching !== false;
  const { data: setupCommands } = useQuery({ ...getHarnessSetupCommandsQuery(), enabled: !!onRunSetup });
  const setupPath = (command: string) => {
    if (!activeHarness) return undefined;
    const setup = setupCommands?.[activeHarness.id];
    if (activeHarness.id === "claude-code" && command === setup?.login && !activeHarness.loginEligible) return undefined;
    return harnessSetupPath(activeHarness, setup, command);
  };
  const agentName = activeHarness?.profile?.name ?? (activeHarness && harnessDisplayName(activeHarness));
  const isActiveAgent = (entry: { harness: string; profile?: string | null }) =>
    activeHarness !== undefined && sameAgent(entry, { harness: activeHarness.id, profile: activeHarness.profile?.id });
  const limitName = usageLimit?.model && selectedModel ? harnessModelLabel(selectedModel) : usageLimit?.model ?? agentName;
  const unknownReset = limitTurn?.resetAt == null && limitTurn?.cause === "usage_limit";
  const limitRetry = activeHarness && limitTurn?.turnId && limitTurn.recoveryAction && (usageLimit || unknownReset)
    && (!limitTurn.harness || isActiveAgent({ harness: limitTurn.harness, profile: limitTurn.profile }))
    ? { turnId: limitTurn.turnId, action: limitTurn.recoveryAction }
    : undefined;
  const clearLimit = useMutate(mutClearUsageLimit);
  const swarmProposal = !(pendingSwarmSourceSessionId && pendingSwarmSourceSessionId === activeId) && prompts.swarmProposals.at(-1);
  const swarmSetup = swarmProposal ? swarmProposal.prompt?.swarmSetup : undefined;
  const standing = attempts.filter((attempt) => attempt.status === "unconfirmed" || attempt.status === "refused");
  const creatingChat = !activeId && attempts.some((attempt) => attempt.status === "sending");

  const starterVisible = mainView === "chat" && !embedded && !threadMounted && contentReady && !historyError && !currentProject?.scratch && newProject === null;
  const starterHarness = composerSelection?.harness ?? null;
  const starterQuery = useQuery({
    ...getProjectStarterPromptsQuery(projectId, starterHarness ?? "claude-code", composerSelection?.model ?? null, getLocale(), composerSelection?.profile ?? null),
    enabled: starterVisible && starterHarness !== null,
    subscribed: starterVisible && starterHarness !== null,
  });
  const pickStarter = (prompt: string, index: number, editFirst: boolean) => {
    captureUiEvent({ name: "project_starter_clicked", slot: index + 1 });
    captureUiEvent({ name: "first_action", surface: projectId === DEMO_PROJECT_ID ? "demo" : "project", action: "starter_click" });
    if (!editFirst && activeHarness?.agentReady && !draft.trim() && annotations.length === 0) {
      void send({ starter: prompt });
      return;
    }
    setMenuDismissed(false);
    composerRef.current?.setText(prompt, prompt.length, { resetHeight: true });
  };
  const [demoHintDismissed, setDemoHintDismissed] = useState(false);
  useEffect(() => setDemoHintDismissed(false), [projectId, workspace]);
  const demoHintId = useId();
  const demoHintVisible =
    projectId === DEMO_PROJECT_ID && draft === DEMO_RUN_EXPERIMENT_PROMPT && !demoHintDismissed;

  useHotkey("Escape", () => {
    if (commandRegion() !== region) return;
    turn.stop();
    composerRef.current?.focus();
  }, { enabled: busy && mainView === "chat", preventDefault: true, stopPropagation: false, conflictBehavior: "allow" });
  const dockHotkeys = !contentInert && contentReady && connection === null && ownsSearchRegion;
  const newTask = () => {
    if (commandRegion() === "right" && document.querySelector(".right-pane [data-side-chat]")) return;
    startChatIn(projectId);
  };
  useHotkey(appHotkeys["task.new"], newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });
  useHotkey(appHotkeys["chat.find"], openFind, { enabled: mainView === "chat" && !contentInert && ownsSearchRegion, requireReset: true, ignoreInputs: false, capture: true, conflictBehavior: "allow" });
  useHotkey("Mod+Shift+Enter", newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });

  const railReopen = !shell.railDocked && !embedded && (
    <SidebarToggle open={false} onClick={shell.showRail} className="ms-2.5 max-md:ms-1 mac-titlebar:invisible mac-titlebar:ms-titlebar-inset" />
  );
  const railClosedControls = railReopen && (
    <div className="flex items-center gap-1">
      {railReopen}
      <TooltipIconButton label={m.chat_panel_new_chat()} tooltipClassName="rounded-md" onClick={shell.newChat}><SquarePen size={16} /></TooltipIconButton>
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
          chat={chat} turn={turn} projects={sidebarProjects} projectName={projectName} savesProject={savesProject}
          titleReveal={openSession && titleReveals.get(openSession.id)} leading={railClosedControls} hideDelete={hideDelete} confirmStop={confirmStop}
          findOpen={findRequest !== null} onFind={openFind} onOpenDelegate={onOpenDelegate} onTitleDone={() => composerRef.current?.focus()}
        />

        {headerTools}
        <span role="status" className="sr-only">{firstTurnStarting ? statusLine : null}</span>
        {findRequest !== null && <div className="relative z-30 shrink-0 px-4">
          <ChatSearch
            key={chat.sessionsOptions.queryKey[1]} projectId={projectId} sessionId={activeId} projects={sidebarProjects} assistantLabel={assistantLabel}
            focusRequest={findRequest} embedded={embedded} region={region} onOpen={onOpenSearchHit} onClose={closeFind} branchReturn={returnToBranch}
            pendingMessageId={busy && focusedHere && !messages.some((message) => message.id === focusedHere.messageId) ? focusedHere.messageId : undefined} />
        </div>}
        {contentError || historyError ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-5 text-subtext" role="alert">
            <p>{contentError || historyError?.message}</p>
            <Button onClick={contentError ? onRetryContent : () => void historyQuery.refetch()}>{m.app_retry()}</Button>
          </div>
        ) : (historyLoading || (contentLoading && activeId)) && !launching ? (
          <div className="chat-loading flex-1 min-h-0 overflow-hidden [scrollbar-gutter:stable_both-edges]" role="status" aria-label={m.chat_panel_loading_conversation()} aria-busy="true">
            <div aria-hidden="true" className="mx-auto flex h-full w-full max-w-readable flex-col gap-6 px-4 pb-8 pt-4 motion-safe:animate-pulse">
              <div className="ms-auto h-14 w-3/5 shrink-0 rounded-lg bg-panel" />
              <SkeletonLines widths={["w-5/6", "w-full", "w-11/12", "w-2/3", "w-full", "w-3/4", "w-1/2"]} />
              <div className="ms-auto h-10 w-2/5 shrink-0 rounded-lg bg-panel" />
              <SkeletonLines widths={["w-full", "w-11/12", "w-3/4", "w-5/6", "w-1/2", "w-full", "w-5/6", "w-11/12", "w-2/3", "w-3/4", "w-1/3"]} />
              <div className="ms-auto h-16 w-1/2 shrink-0 rounded-lg bg-panel" />
            </div>
          </div>
        ) : !threadMounted && sideChat ? (
          <div className="chat-empty min-h-0 flex flex-1 flex-col items-center justify-center-safe gap-3 overflow-y-auto px-8 max-md:px-4 max-md:py-5 before:h-5 before:shrink-0 after:h-5 after:shrink-0 text-center text-subtext">
            <MessagesSquare size={22} />
            <p className="m-0 text-balance">{m.side_chat_empty()}</p>
          </div>
        ) : !threadMounted ? (
          <NewChatStarters
            starters={starterVisible ? starterQuery.data : undefined}
            loading={starterVisible && starterHarness !== null && starterQuery.isPending}
            inert={connection !== null}
            onPick={pickStarter}
          />
        ) : (
          <div
            className="chat-thread flex-1 min-h-0 overflow-y-auto [overflow-anchor:none] [scrollbar-gutter:stable_both-edges] max-md:[scrollbar-gutter:auto]"
            ref={threadRef}
            tabIndex={0}
            role="region"
            aria-label={openSession?.title?.trim() || m.chat_untitled()}
            onScroll={(event) => {
              scroll.onScroll(event.currentTarget);
              dismissTranscriptSelection();
            }}
          >
            {/* Clips the rows' bleed, and the launch rise at the composer, since a transform still extends the scroll range. */}
            <div className="min-h-full overflow-hidden supports-[overflow:clip]:overflow-clip">
            <div className={`chat-thread-inner max-w-readable my-0 mx-auto pt-4 px-4 ${saveProject ? "pb-14" : "pb-8"} flex flex-col gap-4`} ref={threadInnerRef}>
              <ChatImageScope projectId={projectId} sessionId={activeId}>
                <ChatLinksContext value={chatLinks}>
                <Transcript
                  key={`${chat.sessionsOptions.queryKey[1]}:${activeId}`}
                  scrollRef={threadRef}
                  scrollToEndRef={scroll.scrollToEndRef}
                  stickToBottom={scroll.stickToBottom}
                  onPinToBottom={pinToBottom}
                  messages={launchMessages ?? messages}
                  allMessages={launchMessages ?? allMessages}
                  canFork={!busy && !!activeHarness?.agentReady && !launching}
                  onFork={turn.forkTurn}
                  onSelectFork={selectBranch}
                  busy={busy}
                  onOpenFile={openFileInSession}
                  onOpenRun={onOpenRun}
                  onOpenSpawnedSession={openSpawnedSession}
                  runExperimentName={runExperimentName}
                  onOpenExperiment={onOpenExperiment}
                  experimentName={experimentName}
                  onRespond={respond}
                  onOpenPlan={openPlan}
                  onOpenSubagent={openSubagent}
                  recoveringTurnId={recoveringTurnId}
                  onRecover={limitRetry ? undefined : recoverTurn}
                  failure={failure}
                  skills={completion.skills}
                  delegates={chat.delegates}
                  onOpenDelegate={onOpenDelegate}
                  focusedMessageId={focusedHere?.messageId ?? null}
                  focusedPartId={focusedMessage?.spawnPartId ?? focusedMessage?.partId}
                  focusNonce={focusedMessage?.nonce}
                  searchQuery={!focusedMessage?.spawnPartId && searchedPart?.prompt?.kind !== "plan" ? focusedMessage?.query : undefined}
                  programmaticScroll={scroll.programmaticScroll}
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
                <div ref={scroll.statusLineRef} className="text-base pt-0.5 px-1 pb-2">
                  <span className="tool-running-shimmer">{statusLine}</span>
                </div>
              )}
              {/* Below everything the turn shows until its agent reads them; each then moves to where it did. */}
              <PendingSentMessages
                chat={chat} queue={queue} chatLinks={chatLinks} runExperimentName={runExperimentName} onOpenFile={openFileInSession} onOpenRun={onOpenRun}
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
        <div inert={!contentReady} className={`composer flex flex-col px-3 pb-3 ${questions.part ? "min-h-0" : "shrink-0"} relative z-4 bg-background w-full max-w-readable my-0 mx-auto`}>
          {threadMounted && (
            <Tooltip interactive content={m.chat_scroll_to_bottom()} className={`absolute bottom-full left-1/2 z-5 ${saveProject ? "mb-14" : "mb-6"} -translate-x-1/2 transition-opacity duration-150 ease-standard ${scroll.atBottom ? "pointer-events-none opacity-0" : "opacity-100"}`}>
              <IconButton
                className="h-9 w-9 rounded-full border border-border bg-background shadow-control"
                aria-label={m.chat_scroll_to_bottom()}
                inert={scroll.atBottom}
                onClick={(event) => {
                  event.currentTarget.blur();
                  pinToBottom();
                }}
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
          {!busy && activeId && <BackgroundTaskBanner sessionId={activeId} background={openSession?.background} />}
          {/* Inside the composer so the composer's popovers (mode/model pickers,
            z 50 within this stacking context) layer above the strip — as a
            sibling, the composer's own z-index: 4 capped them below it. */}
          {/* Hidden while a submitted revision is in flight so the outgoing
            card never sits there looking actionable; the revised card swaps
            in when it arrives (effect above). The transcript status covers
            the interim ("Waiting for your input…" for a beat until the old
            card's resolve broadcast lands, then Working…). */}
          {pendingPlan && !revisingPlan && (
            <PlanStrip
              synthesized={pendingPlan.synthesized}
              agentLabel={assistantLabel}
              showResumeModes={openSession?.harness === "claude-code"}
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
          <QueuedMessages chat={chat} queue={queue} agent={agent} />
          {standing.length > 0 && (
            <div className="max-h-[30vh] overflow-y-auto">
              {standing.map((attempt) => (
                <UnconfirmedSend
                  key={attempt.id}
                  attempt={attempt}
                  onPutBack={!creatingChat && !questions.part ? () => {
                    if (swarm.part) swarm.onHide?.();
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
            <div
              id={demoHintId}
              role="note"
              className="composer-demo-hint flex items-center gap-2.5 mb-2.5 py-2 ps-3.5 pe-2 rounded-lg border border-border bg-surface text-text text-sm leading-normal"
            >
              <span className="flex-1" dir="auto">
                <FlaskConical size={16} className="inline-block align-text-bottom me-2 text-subtext" />
                {m.chat_panel_demo_hint_body()}
              </span>
              <DismissButton
                onClick={() => {
                  setDemoHintDismissed(true);
                  composerRef.current?.focus();
                }}
              />
            </div>
          )}
          {!embedded && !activeId && !launching && onImportProject && (
            <NewChatProjectPicker
              runtime={runtime} projects={sidebarProjects} activity={projectActivity} chat={chat} composer={composer} newChat={newChat} projectName={projectName}
              machines={pickerMachines.map((machine, index) => ({ ...machine, projects: pickerProjects[index]?.data, activity: pickerActivity[index]?.data }))}
              onImport={onImportProject}
            />
          )}
          <RemoteConnectionStrip />
          {limitName && (
            <LimitBanner
              agent={autoDir(limitName)}
              resetAt={usageLimit?.resetAt ?? null}
              sessionId={activeId ?? undefined}
              stopped={limitTimerStopped && (!limitTurn || !!usageLimit)}
              queued={chat.queued.length}
              plan={usageLimit?.model ? undefined : usage?.plans?.find(isActiveAgent)}
              retry={limitRetry && {
                run: () => recoverTurn(limitRetry.turnId, limitRetry.action),
                busy: busy || recoveringTurnId !== null,
                recovering: recoveringTurnId === limitRetry.turnId,
              }}
              clear={!limitRetry && usageLimit ? {
                run: () => clearLimit.runWithOptions(workspace, usageLimit, {
                  onError: (error) => setSettingsError(m.chat_recover_failed({ error: ltr(errorText(error)) })),
                }),
                busy: clearLimit.isPending || agent.agentSwitch.isPending,
              } : undefined}
            />
          )}
          {swarmProposal && swarmSetup && (
            <SwarmProposalDock
              key={swarmProposal.id}
              proposalKey={`${swarmProposal.id}:${swarmSetup.revision ?? 0}:${JSON.stringify(swarmSetup)}`}
              proposal={swarmSetup}
              projectId={projectId}
              sourceSessionId={activeId}
              onOpenAgentSettings={() => onSelectMainView("agents")}
              onCancel={() => {
                for (const pending of prompts.swarmProposals) {
                  void respond({ promptId: pending.id, approve: false });
                }
              }}
              onLaunch={onLaunchSwarm ? (req) => {
                const promptIds = prompts.swarmProposals.map((pending) => pending.id);
                onLaunchSwarm({
                  ...req,
                  onCreated: () => {
                    for (const promptId of promptIds) {
                      void respond({ promptId, approve: promptId === swarmProposal.id });
                    }
                  },
                });
              } : undefined}
              onStarted={async (detail) => {
                for (const pending of prompts.swarmProposals) {
                  await respond({ promptId: pending.id, approve: pending.id === swarmProposal.id });
                }
                if (onSwarmStarted) {
                  onSwarmStarted(detail);
                } else {
                  onActiveSessionChange(detail.swarm.sessionId);
                  onOpenSideChat?.(detail.swarm.sessionId, "");
                }
              }}
            />
          )}
          {prompts.env && <EnvRequestDock key={prompts.env.id} part={prompts.env} projectId={projectId} onRespond={respond} />}
          {composerTop}
          <div inert={connection !== null} className={`composer-frame flex flex-col min-h-0 rounded-xl bg-surface${connection ? " opacity-60" : ""}`} data-onboarding="composer">
            <div className={`composer-box relative flex flex-col min-h-0 rounded-xl border ${bashMode && !asking ? "border-accent-amber" : "border-border"} bg-background shadow-control-subtle`}>
              {attachments.dragging && !asking && (
                <div aria-hidden="true" className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center gap-2 rounded-xl border-2 border-dashed border-accent-blue-border bg-background/85 text-accent-blue-strong">
                  <Plus size={18} />
                  <span className="text-sm font-medium">{m.chat_drop_to_attach()}</span>
                </div>
              )}
              {activeHarness && (composerSignIn || !activeHarness.agentReady) && (
                <div className={`composer-harness-warning text-subtext text-sm leading-normal border-b border-b-border-variant [&_strong]:text-accent-amber [&_strong]:font-medium [&_code]:font-mono [&_code]:text-text ${composerSignIn ? "p-1.5 ps-3" : "py-2 px-3"}`}>
                  {composerSignIn ? (
                    <div className="flex items-center gap-3">
                      <span className="flex-1" role="status">{(activeHarness.id === "codex" && activeHarness.authEnvKey ? m.chat_codex_own_sign_in : m.chat_failure_signed_out)({ name: autoDir(agentName ?? activeHarness.name) })}</span>
                      <Button type="button" size="small" variant="primary" className="shrink-0" onClick={composerSignIn} disabled={busy || recoveringTurnId !== null} aria-haspopup="dialog">
                        {m.harness_setup_login()}
                      </Button>
                    </div>
                  ) : activeHarness.catalogPending ? (
                    <span>{activeHarness.name} — {m.onboarding_checking()}</span>
                  ) : (
                    <>
                      <strong>{activeHarness.name} {m.chat_panel_is_unavailable()}</strong>{" "}
                      {activeHarness.agentNote
                        ? renderNote(activeHarness.agentNote, onRunSetup && {
                          canRun: (command) => setupPath(command) !== undefined,
                          onRun: (command) => {
                            const path = setupPath(command);
                            if (path) onRunSetup(command, path);
                          },
                        })
                        : m.chat_recheck_setup()}
                    </>
                  )}
                </div>
              )}
              {completion.skillMatches.length > 0 && !asking && (
                <SkillMenu
                  skills={completion.skillMatches}
                  activeIndex={completion.activeSkillIdx}
                  onPick={completion.pickSkill}
                  onHover={completion.setSkillIdx}
                />
              )}
              {completion.mentionMatches.length > 0 && !asking && (
                <MentionMenu
                  matches={completion.mentionMatches}
                  activeIndex={completion.activeMentionIdx}
                  onPick={completion.pickMention}
                  onHover={completion.setMentionIdx}
                />
              )}
              {annotations.length > 0 && !asking && (
                <ComposerAnnotations
                  annotations={annotations}
                  onClear={() => {
                    edit({ annotations: [] });
                    window.requestAnimationFrame(() => composerRef.current?.focus());
                  }}
                  onRemove={(id) => {
                    const remaining = annotations.filter((annotation) => annotation.id !== id);
                    edit({ annotations: remaining });
                    if (remaining.length === 0) {
                      window.requestAnimationFrame(() => composerRef.current?.focus());
                    }
                  }}
                />
              )}
              {attachments.error && (
                <div className="composer-attach-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {attachments.error}
                </div>
              )}
              {missing.length > 0 && !asking && (
                <div className="flex items-center gap-2 pt-1.5 ps-3 pe-1.5 text-sm text-accent-red">
                  <span role="alert" className="min-w-0 flex-1 wrap-anywhere">
                    {m.chat_attach_again({ names: new Intl.ListFormat(getLocale()).format(missing.map(ltr)) })}
                  </span>
                  <DismissButton
                    onClick={() => {
                      edit({ missing: [] });
                      composerRef.current?.focus();
                    }}
                  />
                </div>
              )}
              {composer.settingsError && (
                <div className="composer-settings-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {composer.settingsError}
                </div>
              )}
              {questions.part ? (
                <QuestionDock
                  key={questions.part.id}
                  part={questions.part}
                  index={questions.index}
                  total={questions.total}
                  picked={questions.answer.picked}
                  disabled={questions.busy}
                  hotkeys={dockHotkeys}
                  searchTarget={focusedMessage?.partId === questions.part.id}
                  onPick={questions.pick}
                />
              ) : <SwarmQuestionDock swarm={swarm} hotkeys={dockHotkeys} />}
              {/* The answer lines up with the question's text above it. */}
              <div className={`composer-input flex min-w-0 items-end ${asking ? "relative [--composer-pad-x:1rem]" : ""}`}>
                <ComposerEditor
                  ref={composerRef}
                  value={composerText}
                  describedBy={demoHintVisible ? demoHintId : undefined}
                  placeholder={
                    questions.part
                      ? questions.answer.picked.length > 0
                        ? m.chat_question_add_note()
                        : questions.part.prompt?.options?.length
                          ? m.chat_question_custom_response()
                          : m.chat_question_your_answer()
                      : swarm.part
                        ? m.swarm_question_composer_placeholder()
                      : swarmSetup
                        ? m.swarm_proposal_composer_placeholder()
                      : composerSelection && !knownHarness(composerSelection.harness)
                        ? m.chat_harness_needs_update({ harness: ltr(harnessLabel(composerSelection.harness, activeHarness?.name)) })
                      : composerSelection && !activeHarness?.agentReady && !activeHarness?.catalogPending
                        ? composerSignIn
                          ? m.add_agent_sign_in_title({ name: autoDir(agentName ?? activeHarness?.name ?? "") })
                          : m.chat_harness_unavailable({ harness: ltr(harnessLabel(composerSelection.harness, activeHarness?.name)) })
                        : newProject !== null
                          ? m.chat_new_project_placeholder()
                          : activeId
                            ? m.chat_followup_placeholder()
                            : m.chat_new_chat_placeholder()
                  }
                  inlinePlaceholder={
                    asking || bashMode
                      ? undefined
                      : /^\s*\/swarm\s+$/i.test(draft)
                        ? m.swarm_composer_placeholder()
                        : /^\s*\/lit-review\s+$/i.test(draft)
                          ? m.lit_review_composer_placeholder()
                          : undefined
                  }
                  plain={bashMode && !asking}
                  readOnly={questions.busy || swarm.busy}
                  chipSource={completion.chipSource}
                  projectId={projectId}
                  draftKey={composerKey}
                  resizeKey={embedded ? "orx:composer-height:side" : "orx:composer-height"}
                  onFiles={asking ? () => {} : attachments.addDropped}
                  onPaste={asking ? () => {} : attachments.onPaste}
                  onChange={(text, cursor, typed) => {
                    if (!asking) completion.onDraftChange(text, cursor, typed);
                    else if (text !== composerText) composers.edit(composerKey, { draft: text });
                  }}
                  onKeyDown={(event) => { if (!asking) completion.onMenuKeyDown(event); }}
                  onSubmit={(event) => {
                    if (questions.part) questions.next();
                    else if (swarm.part) void swarm.askDirector(send);
                    else if (bashMode) void runShell();
                    else sendDraft({ queue: matchesKeyboardEvent(event, "Mod+Enter") });
                  }}
                />
                <ComposerActions
                  chat={chat} composer={composer} agent={agent} turn={turn} questions={questions} swarm={swarm} autoCompact={autoCompact}
                  researching={researching} confirmStop={confirmStop} highlightSend={demoHintVisible && Boolean(activeHarness?.agentReady)} onFiles={attachments.addFiles}
                  onSend={() => sendDraft()} onRunShell={() => void runShell()} onAskDirector={() => void swarm.askDirector(send)}
                />
              </div>
            </div>
            <ComposerBar
              chat={chat} composer={composer} agent={agent} plan={plan} commands={commands} dataSources={dataSources} litSources={litSources}
              leading={composerLeading} swarmProposed={Boolean(swarmSetup)} researching={researching} remote={runtime.kind === "ssh"} hidePermissions={hidePermissions}
              lockAgentSettings={lockAgentSettings} contentInert={contentInert} onOpenAgentSettings={() => onSelectMainView("agents")}
            />
          </div>
        </div>
      </section>
      <EscapeScope enabled={dataSources.open} onEscape={() => dataSources.setOpen(false)} />
      <EscapeScope enabled={swarm.question !== null && Boolean(swarm.onHide)} onEscape={() => swarm.onHide?.()} />
      <EscapeScope enabled={!asking && completion.open} onEscape={() => setMenuDismissed(true)} />
    </>
  );
}
