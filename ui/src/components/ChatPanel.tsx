import type { LogSeek } from "../logWindow";
import { useMachines } from "../machineSelection";
import { downloadFile } from "../download";
import { flushSync } from "react-dom";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type Dispatch,
  type MouseEvent as ReactMouseEvent,
  type RefObject,
  type SetStateAction,
} from "react";
import { useTitleReveals } from "../titleReveals";
import { useWorkspace } from "../workspace";
import { EscapeScope } from "./EscapeScope";
import { commandRegion, subscribeCommandRegion } from "../keyboardRegion";
import { ChatSearch } from "./ChatSearch";
import { chatSearchRanges } from "../chatSearch";
import { ComposerProjectPicker, type MachineProjectGroup } from "./ComposerProjectPicker";
import { LibraryPicker } from "./LibraryPicker";
import { PendingProjectMove, showCreateProject } from "./NoProject";
import { mutCreateScratchProject, mutUpdateProject } from "../queries/projects";
import { mutSetChatLitSources, mutClearUsageLimit } from "../queries/settings";
import { machineStatus } from "./MachineStatus";
import { showRemoteHostDialog } from "./RemoteHostDialog";
import { AgentMessageCard } from "./AgentMessageCard";
import { delegateStatus, delegatesOf, parentChat, type DelegateRow } from "../delegates";
import { taskLocation } from "../workspaceState";
import { useShell } from "./Shell";
import { markLiveUpdate } from "../queries/live";
import {
  mutCancelQueuedMessage,
  mutCompactChatSession,
  mutCreateChatSession,
  mutDeleteChatSession,
  mutForkChatTurn,
  mutImportNativeChat,
  mutInterruptChat,
  mutOpenSideChat,
  mutPatchChatSession,
  mutRecoverChatTurn,
  mutRespondChat,
  mutResumeChat,
  mutRetryQueuedMessage,
  mutRunShellCommand,
  mutSelectChatBranch,
  mutSetChatConfiguration,
  mutSteerQueuedMessage,
  mutStopResearch,
  mutEditQueuedMessage,
} from "../queries/chat";
import { useMutate } from "@clo/react-mutation";
import { nativeOptions, sessionAcpHarness } from "../acp";
import { deriveComposerSelection, harnessDisplayName, harnessKey, keepsUnlistedModel, selectionHarness, withAutoReviewer } from "../modelSelection";
import { useAgentSignIn } from "./HarnessSetupDialog";
import { RemoteConnectionStrip, usable, useRemoteConnection } from "../RemoteRuntime";
import { LOCAL_PREFIX, LOCAL_UPLOAD_PREFIX, optimisticUserMessage } from "../queries/chatState";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useNavigate, useRouter } from "@tanstack/react-router";
import {
  fileMentionContext,
  insertFileMention,
  insertMentionToken,
  matchFileMentions,
  mentionCandidates,
  paperToken,
} from "../fileMentions";
import { m } from "../paraglide/messages.js";
import { matchesKeyboardEvent, useHotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "../hotkeys";
import { isImeKey } from "../imeKey";
import { copyToClipboard } from "../clipboard";
import { readClipboardImage } from "../clipboardImage";
import { autoDir, fmtClock, ltr } from "../i18n";
import {
  ArrowDown,
  ArrowLeft,
  Bell,
  BookOpen,
  ChevronLeft,
  Clock,
  CornerDownLeft,
  FlaskConical,
  FolderPlus,
  Plus,
  SquarePen,
  Goal,
  LibraryBig,
  Lightbulb,
  MessageSquareQuote,
  MessagesSquare,
  Minimize2,
  MoreHorizontal,
  Paperclip,
  Pencil,
  Play,
  Search,
  Square,
  SquareTerminal,
  TriangleAlert,
  Trash2,
  X,
} from "lucide-react";
import { BrandMark } from "./Wordmark";
import {
  type ChatSessionPatch,
  DEMO_FIGURE_SESSION_ID,
  DEMO_LITERATURE_SESSION_ID,
  DEMO_PROJECT_ID,
  DEMO_RUN_EXPERIMENT_PROMPT,
  DEMO_SEEDED_LEAF_IDS,
  harnessModelLabel,
  reasoningFor,
  RejectedResponseError,
  UnconfirmedSendError,
  type FirstActionSurface,
  type ChatMessage,
  type ChatPart,
  type ChatSession,
  type CitedMessage,
  type Project,
  type RuntimeInfo,
  type Run,
  type NativeChat,
  type SkillInfo,
} from "../api";
import type { AttachmentRef, RemoteSessionInfo, SearchHit, StarterPrompt, RespondReq } from "../api.gen";
import { getLocale } from "../paraglide/runtime.js";
import { activePath } from "../transcriptTree";
import {
  isUsageLimitPart,
  isTurnStatusPart,
  streamTailIsText,
  streamTailTool,
  lastResponseText,
  transcriptFileName,
  transcriptMarkdown,
} from "../chatRendering";
import { queuedRetryLabel, recoveryAction as parseRecoveryAction, recoveryTurnOptions } from "../chatRecovery";
import {
  attachmentToken,
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  citedAttachments,
  EMPTY_COMPOSER_STASH,
  PendingSendCancelled,
  type ComposerSettings,
  type ComposerStash,
  type ComposerState,
} from "../composerStash";
import type { OpenTranscriptTarget } from "../worklog/ActivityLabel";
import { pluralMessage } from "./ResearchCards";
import { ChatLitSources, useChatLitSources } from "./LitSourcesPicker";
import { ChatImageScope } from "./Md";
import { SteerUserBubble } from "./chat/MessageAttachments";
import { UnconfirmedSend } from "./chat/UnconfirmedSend";
import { ChatLinksContext, type ChatLinks } from "./ChatLinks";
import { CITED_ID } from "../agentMessages";
import { PlanStrip } from "./PlanStrip";
import { useComposerFocus } from "./useComposerFocus";
import { RunBanner } from "./run/RunBanner";
import { BackgroundTaskBanner } from "./BackgroundTaskBanner";
import { LimitBanner } from "./LimitBanner";
import type { ShownRun } from "../runMonitor/types";
import { PerTokenWarning } from "./PerTokenWarning";
import { SettingsHeader, harnessSetupPath, type SettingsTab } from "./SettingsPage";
import { SkillMenu } from "./SkillMenu";
import { MentionMenu, type MentionMatch } from "./MentionMenu";
import { useDebouncedValue } from "./NewProjectForm";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "./ComposerEditor";
import { SidebarToggle } from "./Header";
import {
  defaultSelection,
  harnessLabel,
  knownHarness,
  ModelPicker,
  usePopover,
  type ModelSelection,
} from "./ModelPicker";
import { UsageMenu } from "./UsageMenu";
import { renderNote } from "./agentNote";
import {
  canonicalSkillName,
  commandMatchesQuery,
  commandsForHarness,
  effectiveCommandPlanMode,
  insertSlashCommand,
  isComposerCommand,
  parseComposerCommand,
  removeSlashCommand,
  resolveComposerCommand,
  slashCommandContext,
  takesArgument,
  type ComposerCommandName,
  type SlashCommandContext,
} from "../composerCommands";
import { ResumeDialog } from "./ResumeDialog";
import { bashCommand, withoutBashPrefix } from "../bashCommand";
import { loadReadDemoSessions } from "../demoSessionState";
import type { TabOpenIntent } from "../tabPreview";
import { Button, IconButton, LoadingRow, showAlert, Spinner, Tooltip } from "./ui";
import { QuestionDock, useQuestions } from "./QuestionDock";
import { EnvRequestDock } from "./EnvRequestCard";
import { PaperTitle } from "./PaperTitle";
import type { SwarmDetail, SwarmMember, SwarmQuestion } from "../api";
import { AgentShapeMark } from "./swarm/AgentShapeMark";
import { SwarmIcon } from "./swarm/SwarmIcon";
import { SwarmProposalDock, type SwarmLaunchRequest } from "./swarm/SwarmProposalDock";
import { asAgentShape, memberToneClasses } from "./swarm/swarmConfig";
import {
  useTranscriptSelection,
  useAnnotationHighlights,
  ComposerAnnotations,
  type SelectionAction,
} from "./chat/Annotations";
import { isSignInFailure, findPartById, type FailureInput, type FailureActions } from "./chat/ToolRows";
import { USER_MESSAGE_BUBBLE_CLASS_NAME } from "./chat/AssistantTurn";
import { latestTurnIndex, shellExchangePart } from "./chat/Message";
import { Transcript, type FocusedMessage } from "./chat/Transcript";
import {
  TitleReveal,
  EMPTY_HARNESSES,
} from "./chat/SidebarRows";

const COLD_COMPACT_MIN_TOKENS = 200_000;

const CHAT_ANNOTATION_HIGHLIGHT_NAME = "chat-annotations";
const SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME = "side-chat-annotations";

const secureClipboard = (): Pick<Clipboard, "read"> | undefined => navigator.clipboard;

function riseIntoPlace(
  threadRef: React.RefObject<HTMLElement | null>,
  innerRef: React.RefObject<HTMLElement | null>,
  arrived: (started: boolean) => { rising: HTMLElement[]; fading?: Element | null } | null,
  waitMs: number,
) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;

  const userScroll = ["wheel", "touchmove", "pointerdown", "keydown"] as const;
  const giveUpAt = performance.now() + waitMs;
  const raised = new Map<HTMLElement, number>();
  let tail: { rising: HTMLElement[] } | null = null;
  let from = innerRef.current?.getBoundingClientRect().top;
  let listening: HTMLElement | null = null;
  let start: number | null = null;
  let pushed = 0;
  let frame = 0;

  const stop = () => {
    cancelAnimationFrame(frame);
    innerRef.current?.style.removeProperty("transform");
    for (const element of raised.keys()) element.style.removeProperty("transform");
    for (const type of userScroll) listening?.removeEventListener(type, stop);
  };
  const step = (now: number) => {
    const thread = threadRef.current;
    const inner = innerRef.current;
    if (thread && listening !== thread) {
      for (const type of userScroll) listening?.removeEventListener(type, stop);
      for (const type of userScroll) thread.addEventListener(type, stop, { passive: true });
      listening = thread;
    }

    const settled = inner ? inner.getBoundingClientRect().top - pushed : undefined;
    const found = thread && inner ? arrived(start !== null) : null;
    if (start === null) {
      if (!found) {
        from = settled;
        if (now < giveUpAt) frame = requestAnimationFrame(step);
        else stop();
        return;
      }
      start = now;
      found.fading?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 250, delay: 350, easing: "ease", fill: "backwards" });
    }
    if (found) tail = found;
    const risen = tail?.rising ?? [];
    const lead = risen.at(0);
    const others = risen.slice(1);
    if (!thread || !inner || !lead?.isConnected || settled === undefined) { stop(); return; }
    const rising = [lead, ...others.filter((element) => element.isConnected)];

    const progress = Math.min(1, (now - start) / 600);
    const remaining = 2 ** (-10 * progress);
    const leadSettled = lead.getBoundingClientRect().top - pushed - (raised.get(lead) ?? 0);
    const glide = Math.min(300, Math.max(0, (from ?? settled) - settled));
    const rise = Math.min(300, Math.max(glide, thread.getBoundingClientRect().bottom - leadSettled));

    pushed = glide * remaining;
    inner.style.transform = `translateY(${pushed}px)`;
    for (const element of raised.keys()) {
      if (!rising.includes(element)) element.style.removeProperty("transform");
    }
    raised.clear();
    const lift = (rise - glide) * remaining;
    for (const element of rising) {
      raised.set(element, lift);
      element.style.transform = `translateY(${lift}px)`;
    }

    if (progress < 1) frame = requestAnimationFrame(step);
    else stop();
  };

  frame = requestAnimationFrame(step);
}

const NO_MESSAGES: ChatMessage[] = [];
const EMPTY_SESSIONS: ChatSession[] = [];
const EMPTY_RUNS: ShownRun[] = [];
const EMPTY_PROJECTS: Project[] = [];

const EMPTY_DELEGATES: DelegateRow[] = [];
const EMPTY_RECOVERY_OVERRIDES = {};

let openedSearchNonce: number | undefined;
let handedOffSearchNonce: number | undefined;

const projectSettingsLocation = (projectId: string) => `/projects/${encodeURIComponent(projectId)}/settings/project`;

const STARTER_ICONS = [BookOpen, Search, SquareTerminal, FlaskConical];
const blankStarterPrompts = (): StarterPrompt[] => [
  { title: m.chat_panel_starter_blank_1_title(), prompt: m.chat_panel_starter_blank_1_prompt() },
  { title: m.chat_panel_starter_blank_2_title(), prompt: m.chat_panel_starter_blank_2_prompt() },
  { title: m.chat_panel_starter_blank_3_title(), prompt: m.chat_panel_starter_blank_3_prompt() },
  { title: m.chat_panel_starter_blank_4_title(), prompt: m.chat_panel_starter_blank_4_prompt() },
];
const STARTER_TONES = [
  { box: "border-accent-blue/45", icon: "text-accent-blue" },
  { box: "border-accent-green/45", icon: "text-accent-green" },
  { box: "border-accent-amber/45", icon: "text-accent-amber" },
  { box: "border-accent-purple/45", icon: "text-accent-purple" },
];
const STARTER_GRID_CLASS =
  "mt-7 grid w-full max-w-readable grid-cols-1 gap-3 sm:grid-cols-2";

function ChatTitleField({ title, label, revealing, onRename, onDone }: {
  title: string;
  label: string;
  revealing: boolean;
  onRename: (title: string) => void;
  onDone: () => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? title;

  return (
    <span className="-ms-1.5 grid min-w-0 grid-cols-1 text-ellipsis text-base font-semibold text-text">
      <span aria-hidden="true" className="invisible col-start-1 row-start-1 overflow-hidden whitespace-pre border border-transparent ps-1.5 pe-2">
        {shown || m.chat_untitled()}
      </span>
      <input
        dir="auto"
        size={1}
        aria-label={label}
        title={title || undefined}
        placeholder={m.chat_untitled()}
        value={shown}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={() => {
          const next = draft?.trim();
          setDraft(null);
          if (next && next !== title) onRename(next);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") event.stopPropagation();
          if (isImeKey(event.nativeEvent)) return;
          if (event.key === "Escape") flushSync(() => setDraft(null));
          else if (event.key !== "Enter") return;
          event.preventDefault();
          event.currentTarget.blur();
          onDone();
        }}
        className={`col-start-1 row-start-1 h-7 w-full min-w-0 rounded-sm border border-transparent bg-transparent px-1.5 text-ellipsis text-text outline-none [font:inherit] transition-colors duration-120 ease-standard placeholder:text-muted hover:border-border focus:border-focus-border focus:bg-background ${revealing ? "title-reveal" : ""}`}
      />
    </span>
  );
}

const isEmptyMedia = (file: File) =>
  file.size === 0 && (isPictureType(file.type) || isVideoType(file.type, file.name) || isAudioType(file.type, file.name) || isPdfType(file.type, file.name));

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
  swarmQuestions?: {
    swarmId: string;
    paused?: boolean;
    questions: SwarmQuestion[];
    members: SwarmMember[];
    hidden: boolean;
    focusId?: string | null;
    focusNonce?: number;
    onHide?: () => void;
    onInspectMember?: (member: SwarmMember) => void;
  } | null;
  sideParentSessionId?: string;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  onLaunchSwarm?: (request: SwarmLaunchRequest) => void;
  onSwarmStarted?: (detail: SwarmDetail) => void;
  pendingSwarmSourceSessionId?: string | null;
  onOpenDelegate?: (sessionId: string, projectId?: string) => void;
  children?: React.ReactNode;
}) {

  const { showCustomDialog, showConfirmDialog } = useWorkspace().dialogs;

  const { captureUiEvent, sendChatMessage, uploadChatAttachment, awaitChatSubmission, getChatSession, patchChatSession } = useWorkspace().api;
  const {
    listProjectsQuery,
    listProjectActivityQuery,
    listChatSessionsQuery,
    listSidebarChatSessionsQuery,
    listChatShownRunsQuery,
    listProjectSwarmsQuery,
    getHarnessesQuery,
    getUiStateQuery,
    getSkillsQuery,
    getHarnessSetupCommandsQuery,
    getChatMessagesQuery,
    loadChatMessages,
    getProjectStarterPromptsQuery,
    getUsageQuery,
  } = useWorkspace().queries;
  const machineSelection = useMachines();
  const shell = useShell();
  const showOn = (machine: string, href: string) => {
    machineSelection.open(machine, href).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  };
  const { setScopedQueryData, queryClient, isCurrentScope, deletedSessionIds } = useWorkspace();
  const workspace = useWorkspace();
  const router = useRouter();
  const preloadSettingsTab = useCallback((tab: SettingsTab) => {
    void router.preloadRoute({
      to: "/projects/$projectId/settings/$tab",
      params: { projectId, tab },
    }).catch(() => {});
  }, [router, projectId]);
  const { useChatState, serialize: queueSessionMutation } = workspace.chat;
  const patchSession = (session: Pick<ChatSession, "id" | "projectId">, changes: ChatSessionPatch) =>
    mutPatchChatSession.runAsHeadlessPromise(workspace, session, changes, {});
  const agentSwitch = useMutate(mutPatchChatSession);
  const switchingAgent = agentSwitch.isOptimisticData;
  const { composers } = useWorkspace();
  const { onChatEvent } = useWorkspace().events;
  const { removeSession: removeCachedSession } = useWorkspace().invalidation;

  const navigate = useNavigate();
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
  const swarmHostId = projectSwarms?.find((swarm) => swarm.companionSessionId === activeSessionId)?.sessionId ?? null;
  const currentProject = sidebarProjects.find((project) => project.id === projectId);
  const sessionsOptions = useMemo(() => listChatSessionsQuery(projectId), [listChatSessionsQuery, projectId]);
  const { data: sessions = EMPTY_SESSIONS, isSuccess: sessionsLoaded } = useQuery(sessionsOptions);
  const setSessions = useCallback((value: React.SetStateAction<ChatSession[]>) => {
    setScopedQueryData(sessionsOptions.queryKey, (current) => {
      if (!current) return undefined;
      const next = typeof value === "function" ? value(current) : value;
      const previous = new Map(current.map((row) => [row.id, row]));
      for (const row of next) {
        if (previous.get(row.id) !== row) markLiveUpdate(queryClient, sessionsOptions.queryKey, row.id);
        previous.delete(row.id);
      }
      for (const id of previous.keys()) markLiveUpdate(queryClient, sessionsOptions.queryKey, id);
      return next;
    });
  }, [setScopedQueryData, queryClient, sessionsOptions]);
  const activeId = activeSessionId;
  const delegatesRef = useRef<DelegateRow[]>(EMPTY_DELEGATES);
  const chatLinks = useMemo<ChatLinks | null>(
    () => (chatInfo && onOpenDelegate && onOpenMessage ? { chat: chatInfo, onOpenChat: onOpenDelegate, onOpenMessage } : null),
    [chatInfo, onOpenDelegate, onOpenMessage],
  );
  const delegates = useMemo(() => {
    const next = activeId
      ? delegatesOf(sessions, activeId).map((session) => ({ session, status: delegateStatus(session, sessions) }))
      : EMPTY_DELEGATES;
    const previous = delegatesRef.current;
    const changed = next.length !== previous.length
      || next.some((row, index) => row.session !== previous[index].session || row.status !== previous[index].status);
    if (changed) delegatesRef.current = next;
    return delegatesRef.current;
  }, [sessions, activeId]);
  const onActiveSessionChangeRef = useRef(onActiveSessionChange);
  onActiveSessionChangeRef.current = onActiveSessionChange;
  const projectVisitRef = useRef({ projectId });
  if (projectVisitRef.current.projectId !== projectId) projectVisitRef.current = { projectId };
  const stashKey = embedded
    ? activeId ? `side:${activeId}` : `${projectId}:side:${sideParentSessionId ?? "new"}`
    : activeId ?? `${projectId}:new`;
  const settings = useSyncExternalStore(composers.subscribe, () => composers.stashOf(stashKey).settings);
  const newProject = useSyncExternalStore(composers.subscribe, () => composers.stashOf(stashKey).newProject);
  const edit = useCallback((change: Partial<ComposerStash>) => composers.edit(stashKey, change), [composers, stashKey]);
  const allAttempts = useSyncExternalStore(composers.subscribe, composers.attempts);
  const attempts = allAttempts.filter((attempt) => attempt.key === stashKey || (activeId !== null && attempt.sessionId === activeId));
  const [demoHintDismissed, setDemoHintDismissed] = useState(false);
  const composerScopeRef = useRef({ projectId, activeId, mainView });
  const composerMountedRef = useRef(false);
  useLayoutEffect(() => {
    composerMountedRef.current = true;
    return () => { composerMountedRef.current = false; };
  }, []);
  if (composerScopeRef.current.projectId !== projectId
    || composerScopeRef.current.activeId !== activeId
    || composerScopeRef.current.mainView !== mainView) {
    composerScopeRef.current = { projectId, activeId, mainView };
  }
  const [attachError, setAttachError] = useState<string | null>(null);
  const [imageRefusedFor, setImageRefusedFor] = useState<string | null>(null);
  const seededPrompt = !embedded && sessionsLoaded && sessions.length === 0 ? composers.composerSeed(projectId) : null;
  const composerPrefillOffer =
    projectId === DEMO_PROJECT_ID && !embedded &&
      sessions.length > 0 &&
      sessions.every((session) => session.sideParentSessionId || DEMO_SEEDED_LEAF_IDS[session.id] === session.activeLeafId)
      ? DEMO_RUN_EXPERIMENT_PROMPT
      : seededPrompt;
  const prefillScopesRef = useRef(new Map<string, string>());
  const canAnchorPrefill = activeId !== null || seededPrompt !== null;
  if (composerPrefillOffer !== null && !prefillScopesRef.current.has(projectId) && canAnchorPrefill) {
    prefillScopesRef.current.set(projectId, stashKey);
  }
  useEffect(() => {
    if (sessions.length > 0) composers.forgetComposerSeed(projectId);
  }, [composers, projectId, sessions.length]);
  const composerPrefill = stashKey === prefillScopesRef.current.get(projectId) ? composerPrefillOffer : null;
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const settingsMutationSeq = useRef(0);
  const planMutationSeq = useRef(0);
  const [permissionOverride, setPermissionOverride] = useState<string | null>(null);
  const [planModeOverride, setPlanModeOverride] = useState<boolean | null>(null);
  const planModeOverrideRef = useRef<boolean | null>(null);
  const queuedPlanOverrideSeen = useRef(false);
  const shownRuns = useQuery(listChatShownRunsQuery()).data?.runs ?? EMPTY_RUNS;
  const shownRunIds = useRef(new Set<string>());
  useEffect(() => {
    const ids = new Set(shownRuns.map((item) => `${item.sessionId} ${item.run.id}`));
    const left = [...shownRunIds.current].some((id) => !ids.has(id));
    shownRunIds.current = ids;
    if (left) void queryClient.invalidateQueries({ queryKey: listSidebarChatSessionsQuery("active").queryKey });
  }, [shownRuns, queryClient, listSidebarChatSessionsQuery]);
  const [state, dispatch, historyQuery] = useChatState(projectId, mainView === "chat" ? activeId : null);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(getHarnessesQuery());
  const [selection, setSelection] = useState<ModelSelection | null>(preferredAgent);
  useEffect(() => setSelection(preferredAgent), [preferredAgent]);
  const preferredAgentRef = useRef(preferredAgent);
  preferredAgentRef.current = preferredAgent;
  useEffect(() => { if (activeId === null) setSelection(preferredAgentRef.current); }, [activeId]);
  const [recoveryOverrides, setRecoveryOverrides] = useState<ComposerSettings>(EMPTY_RECOVERY_OVERRIDES);
  const [recoveringTurnId, setRecoveringTurnId] = useState<string | null>(null);
  const recoveringTurnRef = useRef(false);
  const activeLeafRef = useRef<string | null>(null);
  const preparingSend = useRef(false);
  const [launch, setLaunch] = useState<{ projectId: string; sessionId: string | null; reached?: boolean; left?: boolean; message: ChatMessage } | null>(null);
  const titleReveals = useTitleReveals(onChatEvent);
  // Tombstones: a turn finishing in the same instant as a delete can emit its
  // final chat.session upsert *after* chat.session.deleted; ignoring upserts
  // for known-deleted ids keeps the ghost row from coming back.
  // Render-fresh mirror of `sessions` for callbacks memoized on projectId
  // alone (syncSessionList snapshots it before fetching).
  const threadRef = useRef<HTMLDivElement>(null);
  const localFind = useState<number | null>(null);
  const [findRequest, setFindRequest] = find ?? localFind;
  const [editingQueued, setEditingQueued] = useState<{ sessionId: string; id: string; original: string; text: string } | null>(null);
  const [branchReturn, setBranchReturn] = useState<{ sessionId: string; leafId: string } | null>(null);
  const searchRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  const openFind = useCallback(() => setFindRequest(Date.now()), [setFindRequest]);
  const closeFind = useCallback(() => {
    const anchor = threadRef.current?.querySelector<HTMLElement>("[data-search-target=true]");
    const top = anchor?.getBoundingClientRect().top;
    setFindRequest(null);
    setBranchReturn(null);
    requestAnimationFrame(() => {
      const scroll = threadRef.current;
      if (scroll && anchor?.isConnected && top !== undefined) scroll.scrollTop += anchor.getBoundingClientRect().top - top;
      const pane = threadRef.current?.closest(".chat-pane");
      const target = pane?.querySelector<HTMLElement>("[data-search-target=true][data-part-id]") ?? pane?.querySelector<HTMLElement>("[data-search-target=true]");
      target?.focus({ preventScroll: true });
    });
  }, [setFindRequest]);
  const findOpen = findRequest !== null;
  const unmounting = useRef(false);
  useLayoutEffect(() => {
    unmounting.current = false;
    return () => { unmounting.current = true; };
  }, []);
  useLayoutEffect(() => {
    if (!findOpen) return undefined;
    return () => { if (!unmounting.current || handedOffSearchNonce !== openedSearchNonce) onClearSearch(); };
  }, [findOpen, onClearSearch]);
  const threadInnerRef = useRef<HTMLDivElement>(null);
  const scrollToEndRef = useRef<(() => void) | null>(null);
  const stickToBottom = useRef(true);
  const programmaticScroll = useRef<number | null>(null);
  const lastTranscriptTop = useRef(0);
  const lastTranscriptSize = useRef("");
  const [transcriptAtBottom, setTranscriptAtBottom] = useState(true);
  const composerRef = useRef<ComposerEditorHandle>(null);
  useEffect(() => {
    const focused = document.activeElement;
    if (switchingAgent
      && (focused === document.body || (focused instanceof HTMLButtonElement && focused.disabled))) {
      composerRef.current?.focus();
    }
  }, [switchingAgent]);
  const connection = useRemoteConnection();
  const resumeCancelRef = useRef<(() => void) | null>(null);
  const [litDraft, setLitDraft] = useState<{ projectId: string; disabled: string[] | null }>({ projectId, disabled: null });
  const draftLitSources = litDraft.projectId === projectId ? litDraft.disabled : null;
  const litSources = useChatLitSources(projectId, activeId, sideParentSessionId ?? null, draftLitSources, (disabled) => setLitDraft({ projectId, disabled }));
  const sourcesLabel = litSources.sources?.differs ? m.lit_sources_changed_label() : m.chat_panel_data_sources();
  const addTranscriptSelection = useCallback((selection: Pick<SelectionAction, "text" | "range">) => {
    composers.edit(stashKey, {
      annotations: [...composers.stashOf(stashKey).annotations, { id: `annotation-${crypto.randomUUID()}`, ...selection }],
    });
    composerRef.current?.focus();
  }, [composers, stashKey]);
  const transcriptSelection = useTranscriptSelection(threadInnerRef, addTranscriptSelection);
  const { dismiss: dismissTranscriptSelection } = transcriptSelection;
  const cancelResume = useCallback(() => resumeCancelRef.current?.(), []);

  useEffect(() => {
    cancelResume();
    dismissTranscriptSelection();
    return cancelResume;
  }, [activeId, projectId, dismissTranscriptSelection, cancelResume]);

  const [modelPickerRequest, setModelPickerRequest] = useState(0);
  const resetSkillMenuRef = useRef<() => void>(() => {});

  function addFiles(
    files: File[],
    target?: { scope: typeof composerScopeRef.current; stashKey: string },
  ) {
    setAttachError(null);
    setImageRefusedFor(null);
    const scope = target?.scope ?? composerScopeRef.current;
    const attachmentStashKey = target?.stashKey ?? stashKey;
    for (const file of files) {
      if (isEmptyMedia(file)) {
        setAttachError(m.chat_attachment_empty({ name: ltr(file.name) }));
        continue;
      }
      if (noImageInputError && isPictureType(file.type)) {
        setImageRefusedFor(selectedModel?.id ?? null);
        continue;
      }
      const attachment = composers.uploads.start(file, uploadChatAttachment);
      const stash = composers.stashOf(attachmentStashKey);
      const reattached = stash.missing.indexOf(file.name);
      composers.edit(attachmentStashKey, {
        attachments: [...stash.attachments, attachment],
        missing: stash.missing.filter((_, index) => index !== reattached),
      });
      if (composerMountedRef.current && composerScopeRef.current.projectId === scope.projectId && composerScopeRef.current.activeId === scope.activeId && composerScopeRef.current.mainView === scope.mainView) {
        composerRef.current?.insertToken(attachmentToken(attachment));
        continue;
      }
      composers.edit(attachmentStashKey, { draft: [stash.draft, attachmentToken(attachment)].filter(Boolean).join(" ") });
    }
  }

  function addDropped(transfer: DataTransfer) {
    const files: File[] = [];
    const folders: string[] = [];
    for (const item of Array.from(transfer.items)) {
      if (item.kind !== "file") continue;
      const entry = typeof item.webkitGetAsEntry === "function" ? item.webkitGetAsEntry() : null;
      const file = item.getAsFile();
      if (entry?.isDirectory) folders.push(entry.name);
      else if (file) files.push(file);
    }
    addFiles(files);
    if (folders.length > 0) setAttachError((current) => current ?? m.chat_attachment_folder({ name: ltr(folders[0]) }));
  }

  const dropFiles = useRef<(transfer: DataTransfer) => void>(() => {});
  dropFiles.current = addDropped;
  const acceptsDrops = useRef<() => boolean>(() => false);
  acceptsDrops.current = () =>
    !asking && connection === null && !contentInert && composerRef.current !== null
    && document.querySelector('[role=dialog][aria-modal="true"], [role=alertdialog]') === null;
  const [draggingFiles, setDraggingFiles] = useState(false);
  useEffect(() => {
    let depth = 0;
    const carriesFiles = (e: DragEvent) => Boolean(e.dataTransfer?.types.includes("Files"));
    const claims = (e: DragEvent) => {
      if (!carriesFiles(e) || !acceptsDrops.current()) return false;
      const target = e.target instanceof Element ? e.target : null;
      if (target?.closest("[role=dialog], [role=alertdialog]")) return false;
      return (target?.closest("[data-side-chat]") != null) === embedded;
    };
    const dragenter = (e: DragEvent) => {
      if (carriesFiles(e)) depth += 1;
    };
    const dragleave = (e: DragEvent) => {
      if (!carriesFiles(e)) return;
      depth = Math.max(0, depth - 1);
      if (depth === 0) setDraggingFiles(false);
    };
    const dragover = (e: DragEvent) => {
      const claimed = claims(e);
      setDraggingFiles(claimed);
      if (!claimed || !e.dataTransfer) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    };
    const drop = (e: DragEvent) => {
      depth = 0;
      setDraggingFiles(false);
      if (!e.dataTransfer || e.defaultPrevented || !claims(e)) return;
      e.preventDefault();
      dropFiles.current(e.dataTransfer);
    };
    window.addEventListener("dragenter", dragenter);
    window.addEventListener("dragleave", dragleave);
    document.addEventListener("dragover", dragover);
    document.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragenter", dragenter);
      window.removeEventListener("dragleave", dragleave);
      document.removeEventListener("dragover", dragover);
      document.removeEventListener("drop", drop);
    };
  }, [embedded]);

  function onComposerPaste(e: ClipboardEvent) {
    const data = e.clipboardData;
    if (!data) return;
    const files = Array.from(data.items)
      .filter((item) => item.kind === "file")
      .map((item) => item.getAsFile())
      .filter((f): f is File => f !== null);
    // An empty picture or PDF is the clipboard's placeholder for one `readClipboardImage` can fetch.
    const usable = files.filter((file) => !isEmptyMedia(file));
    if (usable.length > 0) {
      e.preventDefault();
      addFiles(usable);
      return;
    }
    const types = Array.from(data.types);
    const hasImageType =
      types.some((type) => type.startsWith("image/")) ||
      files.some((file) => file.type.startsWith("image/"));
    const mayContainImage = hasImageType || types.length === 0 || types.includes("Files");
    const hasText =
      types.some((type) => type.startsWith("text/")) ||
      Boolean(data.getData("text/plain"));
    if (!mayContainImage || (hasText && !hasImageType)) {
      return;
    }
    if (!secureClipboard()?.read) {
      return;
    }
    e.preventDefault();
    const scope = composerScopeRef.current;
    const attachmentStashKey = stashKey;
    void (async () => {
      const file = await readClipboardImage();
      if (file) {
        addFiles([file], { scope, stashKey: attachmentStashKey });
      }
    })();
  }

  const openSession = sessions.find((s) => s.id === activeId);
  const assistantLabel = openSession ? harnessLabel(openSession.harness, openSession.harnessName) : m.chat_the_agent();

  const allMessages = activeId ? (state.messagesBySession[activeId] ?? NO_MESSAGES) : NO_MESSAGES;
  const activeLeafId = activeId ? (state.activeLeafBySession[activeId] ?? null) : null;
  activeLeafRef.current = activeLeafId;
  const messages = useMemo(() => {
    const path = activePath(allMessages, activeLeafId);
    const pathIds = new Set(path.map((m) => m.id));
    const pendingUploads = allMessages.filter(
      (m) => m.id.startsWith(LOCAL_UPLOAD_PREFIX) && !pathIds.has(m.id),
    );
    return pendingUploads.length ? [...path, ...pendingUploads] : path;
  }, [allMessages, activeLeafId]);
  const queueItems = activeId ? state.queuedBySession[activeId] : undefined;
  const [queued, steers] = useMemo(() => {
    const items = queueItems ?? [];
    return [
      items.filter((item) => item.dispatchState !== "steering"),
      items.filter((item) => item.dispatchState === "steering"),
    ];
  }, [queueItems]);
  const unreadSteers = steers.filter(({ id, text }) =>
    !messages.some(({ parts }) => parts.some((part) => part.id.startsWith(`steer-${id}-`) && part.text === text)));

  const standing = attempts.filter((attempt) => attempt.status === "unconfirmed" || attempt.status === "refused");
  const creatingChat = !activeId && attempts.some((attempt) => attempt.status === "sending");

  const serverBusy = activeId ? state.busySessions.has(activeId) : false;
  const busy = serverBusy || messages.some((m) => m.id.startsWith(LOCAL_UPLOAD_PREFIX));
  const paused = !busy && Boolean(openSession?.paused);
  const [resumingSessionId, setResumingSessionId] = useState<string | null>(null);
  const resuming = resumingSessionId !== null && resumingSessionId === activeId;
  const usage = useQuery(getUsageQuery()).data;
  const limitTimerStopped = openSession?.limitTimerStopped ?? false;
  const limitTurn = messages[latestTurnIndex(messages)]?.parts
    .find((part) => isTurnStatusPart(part) && isUsageLimitPart(part))?.state?.input;
  const limitFor = (target: Pick<ModelSelection, "harness" | "profile" | "model">) =>
    usage?.limits.find((limit) => limit.harness === target.harness && (limit.profile ?? null) === (target.profile ?? null)
      && (!limit.model || limit.model === target.model));
  const queueTarget = queued[0]?.dispatchState === "queued" ? queued[0].target : null;
  const waitingTarget = !busy && !limitTurn && queueTarget && (limitTimerStopped || limitFor(queueTarget)) ? queueTarget : null;

  const savedSelection = selection ?? defaultSelection(harnesses);
  const pickedFor = openSession ? `${openSession.harness}:${openSession.profile ?? ""}` : "new";
  const picks = () => [settings, attempts.filter((attempt) => attempt.status === "sending").at(-1)?.stash.settings]
    .find((entry) => entry?.pickedFor === pickedFor);
  const { planMode: pickedPlanMode, pickedFor: _agent, ...sessionOverride }: ComposerSettings = picks() ?? {};
  const pendingAgent = openSession && sessionOverride.harness !== undefined
    && (sessionOverride.harness !== openSession.harness || (sessionOverride.profile ?? null) !== (openSession.profile ?? null))
    ? {
      ...sessionOverride,
      harness: sessionOverride.harness,
      model: sessionOverride.model ?? null,
      permissionMode: sessionOverride.permissionMode ?? null,
      reasoningLevel: sessionOverride.reasoningLevel ?? null,
    }
    : null;
  const rawSelection: ModelSelection | null = pendingAgent ?? (openSession
    ? {
      harness: openSession.harness,
      profile: openSession.profile ?? null,
      model: sessionOverride.model !== undefined ? sessionOverride.model : openSession.model,
      serviceTier: sessionOverride.serviceTier !== undefined ? sessionOverride.serviceTier : openSession.serviceTier,
      permissionMode: permissionOverride ?? openSession.permissionMode,
      reasoningLevel: sessionOverride.reasoningLevel ?? openSession.reasoningLevel,
      ...waitingTarget,
    }
    : savedSelection
      ? { ...savedSelection, ...sessionOverride }
      : null);
  const { data: skills = EMPTY_SKILLS } = useQuery(getSkillsQuery(rawSelection?.harness, projectId));
  const { data: uiState } = useQuery(getUiStateQuery());
  const catalogHarness = selectionHarness(harnesses, rawSelection);
  const nativeSession = pendingAgent ? null : openSession;
  const activeHarness = sessionAcpHarness(nativeSession, catalogHarness);
  const acpOptions = nativeOptions(nativeSession?.nativeConfiguration, { model: m.model_picker_model(), mode: m.model_picker_mode() });
  const acpModel = acpOptions.find((option) => option.category === "model");
  const acpMode = acpOptions.find((option) => option.category === "mode" && option.choices.some((choice) => choice.id === "plan"));
  const opts = activeHarness?.options;
  const planActivation = acpMode ? "command" : opts?.planActivation;
  const { data: setupCommands } = useQuery({ ...getHarnessSetupCommandsQuery(), enabled: !!onRunSetup });
  const setupPath = (command: string) => {
    if (!activeHarness) return undefined;
    const setup = setupCommands?.[activeHarness.id];
    if (activeHarness.id === "claude-code" && command === setup?.login && !activeHarness.loginEligible) return undefined;
    return harnessSetupPath(activeHarness, setup, command);
  };
  const commands = useMemo(
    () => commandsForHarness(skills, planActivation, activeHarness?.supportsCompaction),
    [skills, planActivation, activeHarness?.supportsCompaction],
  );
  const composerSelection = deriveComposerSelection(acpModel && rawSelection ? { ...rawSelection, model: acpModel.currentValue } : rawSelection, activeHarness);
  const reasoning = reasoningFor(activeHarness, composerSelection?.model);
  const selectedModel = activeHarness?.models.find((model) => model.id === composerSelection?.model);
  const confirmedEmpty = !!activeHarness?.agentReady
    && activeHarness.models.length === 0
    && Boolean(activeHarness.catalogEmpty)
    && !acpModel;
  const billedPerToken = activeHarness?.authMethod === "apiKey" || activeHarness?.authMethod === "thirdParty"
    || (!activeHarness?.authMethod && selectedModel?.free === false);
  const researching = openSession?.researching === true && uiState?.keepResearching !== false;
  const hasSelectedModel = !!selectedModel || (keepsUnlistedModel(activeHarness) && !!composerSelection?.model);
  const canRun = !!activeHarness?.agentReady && !confirmedEmpty && (!!activeId || !!sideParentSessionId || hasSelectedModel);
  // OpenCode reports a text-only model's image Read as both success and error, so refuse up front.
  const noImageInputError = selectedModel?.imageInput === false
    ? m.chat_model_no_image_input({ model: ltr(harnessModelLabel(selectedModel)) })
    : null;
  useEffect(() => setImageRefusedFor(null), [selectedModel?.id, stashKey]);

  const pick = (change: ComposerSettings, from = openSession ? picks() : { ...composerSelection, planMode: pickedPlanMode }) =>
    edit({ settings: { ...from, ...change, pickedFor } });
  const selectModel = (next: Partial<ModelSelection>) => {
    const otherAgent = next.harness !== undefined && (next.harness !== openSession?.harness || (next.profile ?? null) !== (openSession.profile ?? null));
    const waitingModel = waitingTarget && next.model
      && (next.model !== waitingTarget.model || waitingTarget.harness !== openSession?.harness
        || waitingTarget.profile !== (openSession.profile ?? null));
    if (openSession && composerSelection && (otherAgent || waitingModel)) {
      const agent = { ...composerSelection, ...next };
      setSettingsError(null);
      setSelection(agent);
      void onPreferredAgentChange(agent).catch(() => {});
      if (busy) {
        pick(agent, {});
        return;
      }
      agentSwitch.runWithOptions(workspace, openSession, { agent }, {
        onSuccessData: () => {
          edit({ settings: {} });
          if (composerScopeRef.current.activeId !== openSession.id) return;
          setRecoveryOverrides({});
        },
        onError: (error) => {
          if (composerScopeRef.current.activeId === openSession.id) setSettingsError(error instanceof Error ? error.message : m.chat_switch_agent_failed());
        },
      });
      return;
    }
    if (openSession?.harness.startsWith("acp:") && acpModel && next.model) {
      mutSetChatConfiguration.run(workspace, openSession, acpModel.id, next.model);
      return;
    }
    if (!composerSelection) return;
    const merged = { ...composerSelection, ...next };
    const from = pendingAgent && next.harness && openSession ? openSession : composerSelection;
    const changed: Partial<ModelSelection> = {};
    if (next.model !== undefined && next.model !== from.model) changed.model = next.model;
    if (
      next.serviceTier !== undefined &&
      next.serviceTier !== from.serviceTier
    )
      changed.serviceTier = next.serviceTier;
    if (
      next.permissionMode !== undefined &&
      next.permissionMode !== from.permissionMode
    )
      changed.permissionMode = next.permissionMode;
    if (
      next.reasoningLevel !== undefined &&
      next.reasoningLevel !== from.reasoningLevel
    )
      changed.reasoningLevel = next.reasoningLevel;
    setRecoveryOverrides((current) => ({ ...current, ...changed }));
    setSelection(merged);
    void onPreferredAgentChange(merged).catch(() => {});
    if (openSession) {
      const { permissionMode: _saved, ...picked } = changed;
      if (pendingAgent && next.harness) pick(picked, {});
      else pick(picked);
    } else pick(merged);
  };
  const setPermissionMode = (id: string) => withFullAccess(id === "bypassPermissions", () => applyPermissionMode(id));
  const applyPermissionMode = (id: string) => {
    if (pendingAgent) {
      pick({ permissionMode: id });
      return;
    }
    if (id === "plan" && activeHarness?.id === "claude-code") {
      setRecoveryOverrides((current) => ({ ...current, permissionMode: id }));
      if (!openSession) pick({ permissionMode: id });
    } else {
      selectModel({ permissionMode: id });
    }
    if (!openSession) return;
    setPermissionOverride(id);
    const mutation = ++settingsMutationSeq.current;
    const clearOverride = () => setPermissionOverride(null);
    setSettingsError(null);
    void patchSession(openSession, { permissionMode: id })
      .then(() => {
        if (settingsMutationSeq.current === mutation) clearOverride();
      })
      .catch(() => {
        if (settingsMutationSeq.current !== mutation) return;
        clearOverride();
        setSettingsError(m.chat_update_permissions_failed());
      });
  };
  const withFullAccess = (bypass: boolean, then: () => void, cancel?: () => void) => {
    if (!bypass || activeHarness?.id !== "claude-code" || !activeHarness.fullAccessNeedsRootConsent) { then(); return; }
    workspace.dialogs.showConfirmDialog({
      title: m.chat_root_bypass_title(),
      description: m.chat_root_bypass_description(),
      confirmLabel: m.chat_root_bypass_confirm(),
      destructive: true,
      onCancel: () => cancel?.(),
      onConfirm: async () => {
        await workspace.api.allowClaudeRootFullAccess();
        setScopedQueryData(getHarnessesQuery().queryKey, (current) =>
          current?.map((harness) => harness.id === "claude-code" ? { ...harness, fullAccessNeedsRootConsent: false } : harness));
        then();
      },
    });
  };
  const withFullAccessRef = useRef(withFullAccess);
  withFullAccessRef.current = withFullAccess;
  const setReasoningLevel = (id: string) => selectModel({ reasoningLevel: id });
  const sessionGoal = openSession?.goal?.trim() || "";
  const planActive = acpMode ? acpMode.currentValue === "plan" : composerSelection?.harness === "claude-code"
    ? composerSelection.permissionMode === "plan"
    : planActivation === "command"
      ? planModeOverride ?? pickedPlanMode ?? openSession?.planMode ?? false
      : false;
  useEffect(() => {
    if (planModeOverride === null || openSession?.planMode !== planModeOverride) return;
    planModeOverrideRef.current = null;
    setPlanModeOverride(null);
  }, [openSession?.planMode, planModeOverride]);

  async function setIndependentPlanMode(planMode: boolean) {
    if (!openSession) {
      pick({ planMode });
      return;
    }
    if (acpMode) {
      const next = planMode ? "plan" : acpMode.choices.find((choice) => choice.id !== "plan")?.id;
      if (!next) throw new Error(m.chat_toggle_plan_failed());
      await mutSetChatConfiguration.runAsHeadlessPromise(workspace, openSession, acpMode.id, next, {});
      return;
    }
    setRecoveryOverrides((current) => ({ ...current, planMode }));
    planModeOverrideRef.current = planMode;
    setPlanModeOverride(planMode);
    const mutation = ++planMutationSeq.current;
    setSettingsError(null);
    try {
      await patchSession(openSession, { planMode });
      if (planMutationSeq.current === mutation) {
        planModeOverrideRef.current = null;
        setPlanModeOverride(null);
        setSettingsError(null);
      }
    } catch (error) {
      if (planMutationSeq.current === mutation) {
        planModeOverrideRef.current = null;
        setPlanModeOverride(null);
      }
      throw error;
    }
  }

  async function exitPlanMode() {
    if (composerSelection?.harness === "claude-code") {
      setPermissionMode("auto");
      return;
    }
    try {
      await setIndependentPlanMode(false);
    } catch {
      setSettingsError(m.chat_exit_plan_failed());
    }
  }

  async function togglePlanMode() {
    const nextPlanMode = !planActive;
    try {
      if (composerSelection?.harness === "claude-code") {
        setPermissionMode(nextPlanMode ? "plan" : "auto");
      } else if (planActivation === "command") {
        await setIndependentPlanMode(nextPlanMode);
      } else {
        throw new Error(m.chat_selected_harness_unavailable());
      }
    } catch {
      setSettingsError(m.chat_toggle_plan_failed());
    }
  }

  function runComposerCommand(name: ComposerCommandName, argument = ""): boolean {
    switch (name) {
      case "plan":
        void togglePlanMode();
        return false;
      case "new":
        if (embedded) {
          const parent = openSession?.id ?? sideParentSessionId;
          if (parent) onOpenSideChat?.(parent, "");
        } else startChatIn(projectId);
        return false;
      case "resume":
        showCustomDialog({
          component: ResumeDialog,
          props: {
            activeSessionId: activeId,
            cancelRef: resumeCancelRef,
            onResume: (session) => {
              onActiveSessionChange(session.id, { projectId: session.projectId });
            },
            onImport: (chat) => { void importChat(chat); },
          },
          onConfirm: () => {},
          onCancel: "close",
        });
        return true;
      case "model":
        setModelPickerRequest((request) => request + 1);
        return true;
      case "compact":
        void compactSession();
        return false;
      case "goal":
        edit({ goal: true });
        return false;
      case "side":
        openSide(argument);
        return false;
      case "copy": {
        const tail = messages.at(-1);
        const streamingTail = busy && tail?.role === "assistant" && !tail.completedAt;
        const text = lastResponseText(streamingTail ? messages.slice(0, -1) : messages);
        if (text) void copyToClipboard(text);
        else showAlert(m.chat_nothing_to_copy(), "info");
        return false;
      }
      case "export": {
        const title = openSession?.title?.trim() || m.chat_untitled();
        const markdown = openSession
          ? transcriptMarkdown(title, messages, {
            user: m.chat_export_you(),
            assistant: assistantLabel,
          })
          : null;
        if (markdown) downloadFile(transcriptFileName(title), new Blob([markdown], { type: "text/markdown;charset=utf-8" }));
        else showAlert(m.chat_nothing_to_export(), "info");
        return false;
      }
      default:
        return name satisfies never;
    }
  }

  function openSide(question: string) {
    if (embedded) showAlert(m.side_chat_main_only(), "info");
    else if (!openSession || !onOpenSideChat) showAlert(m.side_chat_needs_a_chat(), "info");
    else onOpenSideChat(openSession.id, question);
  }

  async function importChat(chat: NativeChat) {
    setSettingsError(null);
    const visit = projectVisitRef.current;
    try {
      const session = await mutImportNativeChat.runAsHeadlessPromise(workspace, projectId, chat, {});
      if (projectVisitRef.current !== visit) return;
      setSessions((current) => [session, ...current.filter((row) => row.id !== session.id)]);
      onActiveSessionChange(session.id, { projectId: session.projectId });
    } catch (err) {
      if (projectVisitRef.current !== visit) return;
      setSettingsError(m.chat_import_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  async function setGoal(argument: string) {
    const wanted = argument.trim();
    if (!wanted) {
      const goal = openSession?.goal?.trim();
      showAlert(goal ? m.chat_goal_current({ goal: autoDir(goal) }) : m.chat_goal_none(), "info");
      return;
    }
    const sourceScope = composerScopeRef.current;
    const inSourceScope = () => composerScopeRef.current.activeId === sourceScope.activeId;
    setSettingsError(null);
    let sessionId = activeId;
    if (!sessionId) {
      if (!canRun || !composerSelection) {
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        sessionId = (await openNewSession(
          composerSelection,
          effectiveCommandPlanMode(planActivation, pickedPlanMode, planModeOverrideRef.current),
        )).id;
      } catch (err) {
        setSettingsError(m.chat_goal_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
        return;
      }
    }
    const clearing = /^(clear|none|off)$/i.test(wanted);
    try {
      await patchSession({ id: sessionId, projectId }, { goal: clearing ? null : wanted });
      showAlert(clearing ? m.chat_goal_cleared() : m.chat_goal_set(), "success");
    } catch (err) {
      if (!inSourceScope()) return;
      setSettingsError(m.chat_goal_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  async function compactSession() {
    if (!activeHarness?.supportsCompaction) return;
    const sessionId = activeId;
    if (!sessionId) {
      showAlert(m.chat_nothing_to_compact(), "info");
      return;
    }
    if (busy) {
      setSettingsError(m.chat_compact_busy());
      return;
    }
    setSettingsError(null);
    const sourceScope = composerScopeRef.current;
    try {
      // SSE may deliver the final result before this initial progress response.
      const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, sessionId, {});
      dispatch({ type: "upsertMessage", sessionId, message, onlyIfMissing: true });
    } catch (err) {
      if (composerScopeRef.current.activeId !== sourceScope.activeId) return;
      setSettingsError(m.chat_compact_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  const forgetSession = useCallback((sessionId: string) => {
    removeCachedSession(sessionId);
    composers.forget(sessionId);
    if (prefillScopesRef.current.get(projectId) === sessionId) prefillScopesRef.current.delete(projectId);
    if (composerScopeRef.current.projectId === projectId
      && composerScopeRef.current.activeId === sessionId
      && composerScopeRef.current.mainView === "chat") {
      onActiveSessionChangeRef.current(null, { replace: true });
    }
    workspace.unread.forget(sessionId);
  }, [removeCachedSession, composers, projectId, workspace.unread]);

  const syncSessionList = useCallback(async (force = false): Promise<ChatSession[] | null> => {
    // Snapshot BEFORE the fetch: a session created while the request is in
    // flight is absent from the response but also absent here, so it can
    // never be mistaken for deleted (forgetSession tombstones — a false
    // positive would kill a live session for good).
    const visit = projectVisitRef.current;
    if (visit.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return null;
    const before = (queryClient.getQueryData(sessionsOptions.queryKey) ?? []).map((s) => s.id);
    try {
      const response = await queryClient.query({ ...sessionsOptions, ...(force ? { staleTime: 0 } : {}) });
      if (projectVisitRef.current !== visit || !isCurrentScope(sessionsOptions.queryKey)) return null;
      const list = response.filter((s) => !deletedSessionIds.has(s.id));
      const ids = new Set(list.map((s) => s.id));
      for (const id of before) if (!ids.has(id)) forgetSession(id);
      return list;
    } catch {
      return null;
    }
  }, [projectId, isCurrentScope, sessionsOptions, queryClient, deletedSessionIds, forgetSession]);

  const reseedSession = useCallback(
    async (sessionId: string) => {
      if (projectVisitRef.current.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return;
      await Promise.all([
        queryClient.query({ ...getChatMessagesQuery(sessionId), staleTime: 0 }),
        syncSessionList(true),
      ]).catch(() => {});
    },
    [projectId, isCurrentScope, sessionsOptions.queryKey, queryClient, getChatMessagesQuery, syncSessionList],
  );

  useEffect(() => {
    if (projectId === DEMO_PROJECT_ID) {
      const readDemoSessions = loadReadDemoSessions();
      workspace.unread.mark([DEMO_FIGURE_SESSION_ID, DEMO_LITERATURE_SESSION_ID].filter((sessionId) => !readDemoSessions.has(sessionId)));
    }
    setDemoHintDismissed(false);
    void syncSessionList();
    const visit = projectVisitRef.current;
    return () => {
      if (projectVisitRef.current === visit) projectVisitRef.current = { projectId };
    };
  }, [projectId, syncSessionList, workspace.unread]);

  useEffect(() => onChatEvent((ev) => {
    if (ev.type === "session" && ev.session.id === composerScopeRef.current.activeId && ev.session.projectId !== projectId) {
      onActiveSessionChangeRef.current(ev.session.id, { projectId: ev.session.projectId, replace: true });
    }
    if (ev.type === "sessionDeleted") forgetSession(ev.sessionId);
  }), [projectId, onChatEvent, forgetSession]);

  useEffect(() => onChatEvent((event) => {
    if (event.type === "reconnected") void syncSessionList(true);
  }), [onChatEvent, syncSessionList]);

  const viewedSessionId = mainView === "chat" ? activeId : null;
  useEffect(() => {
    if (embedded) return undefined;
    workspace.unread.view(viewedSessionId);
    return () => workspace.unread.view(null);
  }, [embedded, viewedSessionId, workspace.unread]);

  const contextUsage = openSession?.contextUsage;
  const cacheWarmUntil = (contextUsage?.usedTokens ?? 0) >= COLD_COMPACT_MIN_TOKENS
    && contextUsage?.cacheTtlSecs && contextUsage.cacheWarmedAt
    ? contextUsage.cacheWarmedAt + contextUsage.cacheTtlSecs * 1000
    : null;
  const [cacheCold, setCacheCold] = useState(false);
  useEffect(() => {
    const wait = cacheWarmUntil === null ? null : cacheWarmUntil - Date.now();
    setCacheCold(wait !== null && wait <= 0);
    if (wait === null || wait <= 0) return undefined;
    const timer = window.setTimeout(() => setCacheCold(true), wait);
    return () => window.clearTimeout(timer);
  }, [cacheWarmUntil]);
  const [fullContextSessionId, setFullContextSessionId] = useState<string | null>(null);
  const fullContext = fullContextSessionId === activeId;

  const canFork = !busy && !!activeHarness?.agentReady;
  const hasPendingTailTool = busy && streamTailTool(messages) != null;
  const hasStreamingText = busy && streamTailIsText(messages);
  const hasRetryingQueue = queued.some((item) => item.dispatchState === "retrying");
  const nextQueueRetryAt = queued.reduce<number | null>((latest, item) => {
    if (item.dispatchState !== "retrying" || typeof item.nextRetryAt !== "number") return latest;
    return latest === null ? item.nextRetryAt : Math.min(latest, item.nextRetryAt);
  }, null);
  const [queueClock, setQueueClock] = useState(() => Date.now());
  useEffect(() => {
    if (!hasRetryingQueue || nextQueueRetryAt === null) return undefined;
    setQueueClock(Date.now());
    if (nextQueueRetryAt <= Date.now()) return undefined;
    const timer = window.setInterval(() => {
      const current = Date.now();
      setQueueClock(current);
      if (current >= nextQueueRetryAt) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [hasRetryingQueue, nextQueueRetryAt]);
  useEffect(() => {
    const queuedMode = queued.reduce<boolean | undefined>(
      (mode, item) => item.planMode ?? mode,
      undefined,
    );
    if (queuedMode !== undefined) {
      queuedPlanOverrideSeen.current = true;
      planModeOverrideRef.current = queuedMode;
      setPlanModeOverride(queuedMode);
    } else if (queuedPlanOverrideSeen.current) {
      queuedPlanOverrideSeen.current = false;
      planModeOverrideRef.current = null;
      setPlanModeOverride(null);
    }
  }, [queued]);
  const historyLoading = !!activeId && historyQuery.isPending;
  const pendingNativePrompts = busy ? messages.flatMap((message) => message.parts.flatMap((part) =>
    part.type === "prompt" && part.prompt && !part.prompt.resolved && part.prompt.nativeId ? [part.prompt] : [],
  )) : [];
  const awaitingInput = pendingNativePrompts.length > 0;
  const pendingQuestions = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved && (!part.prompt.nativeId || busy),
  )), [messages, busy]);
  const pendingEnv = useMemo(() => messages.flatMap((message) => message.parts).find((part) =>
    part.type === "prompt" && part.prompt?.kind === "env" && !part.prompt.resolved,
  ), [messages]);
  const pendingSwarmProposals = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "swarm_setup" && !part.prompt.resolved && part.prompt.swarmSetup,
  )), [messages]);
  const activeSwarmProposalPart = pendingSwarmProposals.at(-1) ?? null;
  const dockedSwarmProposal = !(pendingSwarmSourceSessionId && pendingSwarmSourceSessionId === activeId)
    && activeSwarmProposalPart?.prompt?.swarmSetup
    ? {
      key: `${activeSwarmProposalPart.id}:${activeSwarmProposalPart.prompt.swarmSetup.revision ?? 0}:${JSON.stringify(activeSwarmProposalPart.prompt.swarmSetup)}`,
      proposal: activeSwarmProposalPart.prompt.swarmSetup,
      partId: activeSwarmProposalPart.id,
    }
    : null;
  const activeSession = openSession;
  const savesProject = !embedded && Boolean(activeSession?.pendingProject || currentProject?.scratch);
  const parent = embedded ? parentChat(sessions, activeSession) : undefined;
  const parentTab = parentChat(sessions, parent) && parent;
  const backLabel = m.side_chat_back({ title: autoDir(parentTab?.title?.trim() || m.side_chat_open()) });
  const hasPriorUserMessage = useMemo(
    () => Boolean(activeSession?.delegate?.notifies) && messages.some((message) => message.parts.some((part) =>
      (part.type === "steer" || (message.role === "user" && part.type === "text")) && Boolean(part.text) && !part.orx)),
    [activeSession?.delegate?.notifies, messages],
  );
  const activeTitleReveal = activeSession ? titleReveals.get(activeSession.id) : undefined;
  const savedTitle = activeSession?.title?.replace(/\s*\n\s*/g, " ").trim() || "";

  const pendingPlan = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i--) {
      if (messages[i].id.startsWith(LOCAL_UPLOAD_PREFIX) && messages[i].parentId !== messages[i - 1]?.id) continue;
      if (messages[i].role === "user" && !shellExchangePart(messages[i])) break;
      for (const part of messages[i].parts) {
        if (part.type === "prompt" && part.prompt?.kind === "plan" && !part.prompt.resolved) {
          return {
            promptId: part.id,
            plan: part.prompt.plan ?? "",
            synthesized: !!part.prompt.synthesized,
          };
        }
      }
    }
    return null;
  }, [messages]);

  const transcriptSkills = useMemo(
    () => commands.filter((command) => command.source !== "command"),
    [commands],
  );
  const [revising, setRevising] = useState<{ sessionId: string; promptId: string } | null>(null);
  const revisingPlan = revising?.sessionId === activeId ? revising : null;
  useEffect(() => {
    if (!revising) return;
    const stillBusy = state.busySessions.has(revising.sessionId);
    const replaced =
      revising.sessionId === activeId && pendingPlan && pendingPlan.promptId !== revising.promptId;
    if (!stillBusy || replaced) setRevising(null);
  }, [revising, pendingPlan, state.busySessions, activeId]);

  const canSteerTurn =
    busy &&
    !pendingPlan &&
    pendingNativePrompts.every((prompt) => prompt.kind === "permission");

  const openPlan = useMemo(
    () =>
      onOpenPlan && activeId
        ? (plan: string, promptId: string, intent: TabOpenIntent) =>
          onOpenPlan(plan, activeId, promptId, intent)
        : undefined,
    [onOpenPlan, activeId],
  );

  const openSubagent = useMemo(
    () =>
      onOpenSubagent && activeId
        ? (spawnPartId: string, label: string | undefined, intent: TabOpenIntent) =>
          onOpenSubagent(activeId, spawnPartId, label, intent)
        : undefined,
    [onOpenSubagent, activeId],
  );

  const openFileInSession = useMemo(
    () =>
      onOpenFile &&
      ((
        path: string,
        line: number | undefined,
        exp: string | undefined,
        ref: string | undefined,
        intent: TabOpenIntent,
      ) => onOpenFile(path, activeId ?? undefined, line, exp, ref, intent)),
    [onOpenFile, activeId],
  );

  const overridesSession = useRef<string | null | undefined>(undefined);
  const queuedBySessionRef = useRef(state.queuedBySession);
  queuedBySessionRef.current = state.queuedBySession;
  useEffect(() => {
    if (overridesSession.current === activeId) return;
    overridesSession.current = activeId;
    setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
    settingsMutationSeq.current += 1;
    planMutationSeq.current += 1;
    const queuedMode = (activeId ? queuedBySessionRef.current[activeId] ?? [] : []).reduce<
      boolean | undefined
    >((mode, item) => item.planMode ?? mode, undefined);
    queuedPlanOverrideSeen.current = queuedMode !== undefined;
    planModeOverrideRef.current = queuedMode ?? null;
    setPlanModeOverride(queuedMode ?? null);
    setPermissionOverride(null);
    setSettingsError(null);
  }, [activeId]);

  const launchHere = mainView === "chat" && launch?.projectId === projectId
    && (activeId === launch.sessionId || (activeId === null && !launch.reached));
  if (launch && !launch.left && !launchHere) setLaunch({ ...launch, left: true });
  else if (launch?.sessionId && !launch.reached && activeId === launch.sessionId) setLaunch({ ...launch, reached: true });
  const launching = launch && !launch.left && launchHere ? launch : null;
  const launchingMessage = launching?.message;
  const saveProject = savesProject && activeSession && currentProject && !launching
    ? { project: currentProject, session: activeSession }
    : null;
  const bottomThreshold = saveProject ? 14 : 60;
  const launchMessages = useMemo(() => launchingMessage ? [launchingMessage] : null, [launchingMessage]);
  const firstTurnStarting = launching !== null || (busy && allMessages.length === 1);
  const statusLine = firstTurnStarting ? (activeSession?.sideParentSessionId || sideParentSessionId ? m.chat_starting() : m.chat_setting_up_worktree())
    : busy && !awaitingInput && !hasPendingTailTool && !hasStreamingText ? m.chat_thinking() : null;
  const statusLineRef = useRef<HTMLDivElement>(null);
  const sentTail = () => {
    let sent: string | null = null;
    return (started: boolean) => {
      const bubble = [...threadInnerRef.current?.querySelectorAll(".msg-user") ?? []].at(-1);
      const row = bubble?.closest<HTMLElement>("[data-message-id]");
      if (!bubble || !row) return null;
      if (started ? bubble.textContent !== sent : !row.dataset.messageId?.startsWith(LOCAL_PREFIX)) return null;
      sent = bubble.textContent;
      const status = statusLineRef.current;
      return { rising: status ? [row, status] : [row], fading: status };
    };
  };

  const threadMounted = launching !== null || (mainView === "chat" && (messages.length > 0 || busy));

  const starterHarness = composerSelection?.harness ?? null;
  const starterModel = composerSelection?.model ?? null;
  const historyError = !historyQuery.data ? historyQuery.error : null;
  const setNewProject = useCallback(
    (name: string | null, target = projectId) => composers.edit(`${target}:new`, { newProject: name }),
    [composers, projectId],
  );
  const starterVisible = mainView === "chat" && !embedded && !threadMounted && !contentLoading && !contentError && !historyLoading && !historyError && !currentProject?.scratch && newProject === null;
  const starterQuery = useQuery({
    ...getProjectStarterPromptsQuery(projectId, starterHarness ?? "claude-code", starterModel, getLocale(), composerSelection?.profile ?? null),
    enabled: starterVisible && starterHarness !== null,
    subscribed: starterVisible && starterHarness !== null,
  });
  const starterPrompts = !starterVisible ? null
    : starterQuery.data?.blank ? blankStarterPrompts()
      : (starterQuery.data?.prompts ?? null);
  const starterLoading = starterVisible && starterHarness !== null && starterQuery.isPending;
  const telemetrySurface: FirstActionSurface =
    projectId === DEMO_PROJECT_ID ? "demo" : "project";
  const applyStarterPrompt = (prompt: string) => {
    resetSkillMenuRef.current();
    composerRef.current?.setText(prompt, prompt.length, { resetHeight: true });
  };
  useEffect(() => () => composers.leave(stashKey), [composers, stashKey]);
  const requestNewChatFocus = useComposerFocus(
    composerRef,
    composerFocusNonce,
    mainView === "chat" && !contentLoading && !contentError && !historyLoading,
    projectId,
    activeId,
  );
  useEffect(() => {
    if (embedded) return undefined;
    const take = () => {
      const request = workspace.events.takeNewChat(projectId);
      if (!request) return;
      composerScopeRef.current = { ...composerScopeRef.current };
      setNewProject(request.newProject ? "" : null);
      requestNewChatFocus(projectId);
    };
    take();
    return workspace.events.onNewChatRequest(take);
  }, [embedded, projectId, workspace.events, setNewProject, requestNewChatFocus]);
  const demoHintId = useId();
  const updateTranscriptBottom = useCallback((el: HTMLDivElement) => {
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = distance < bottomThreshold;
    const nearBottom = distance < 60;
    const programmatic = programmaticScroll.current !== null && Math.abs(el.scrollTop - programmaticScroll.current) <= 1;
    const movedUp = el.scrollTop < lastTranscriptTop.current;
    // Chromium can reset the offset while the pane resizes; that is no user scroll, and the resize re-pins.
    const size = `${el.clientWidth}x${el.clientHeight}`;
    const resized = lastTranscriptSize.current !== "" && size !== lastTranscriptSize.current;
    programmaticScroll.current = null;
    lastTranscriptTop.current = el.scrollTop;
    lastTranscriptSize.current = size;
    if (!programmatic && !resized) stickToBottom.current = distance <= 1 || (nearBottom && !movedUp);
    setTranscriptAtBottom(atBottom);
  }, [bottomThreshold]);
  const pinTranscriptToBottom = useCallback(() => {
    stickToBottom.current = true;
    setTranscriptAtBottom(true);
    scrollToEndRef.current?.();
  }, []);
  const leaveTranscriptFeed = useCallback((forward: boolean) => {
    (forward ? composerRef.current : threadRef.current)?.focus();
  }, []);
  useEffect(() => {
    const el = threadRef.current;
    const inner = threadInnerRef.current;
    if (!el || !inner) return undefined;
    const sync = () => {
      if (stickToBottom.current) scrollToEndRef.current?.();
      else setTranscriptAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < bottomThreshold);
    };
    sync();
    const observer = new ResizeObserver(sync);
    observer.observe(el);
    observer.observe(inner);
    return () => observer.disconnect();
  }, [threadMounted, bottomThreshold]);

  const scrollToTranscriptBottom = useCallback((event: ReactMouseEvent<HTMLButtonElement>) => {
    event.currentTarget.blur();
    pinTranscriptToBottom();
  }, [pinTranscriptToBottom]);

  async function send({
    queue = false,
    starter,
    takeoverConfirmed = false,
    answeringKey,
  }: {
    queue?: boolean;
    starter?: string;
    takeoverConfirmed?: boolean;
    answeringKey?: string;
  } = {}) {
    if (switchingAgent) return;
    const fromKey = answeringKey ?? stashKey;
    const source = composers.stashOf(fromKey);
    const originalText = (starter ?? source.draft).trim();
    if (starter === undefined && /^\s*\/lit-review\s*$/i.test(originalText) && source.annotations.length === 0) return;
    const composerCommand = starter === undefined
      ? parseComposerCommand(originalText, planActivation)
      : null;
    const goalCommand = composerCommand?.name === "goal";
    if (goalCommand && !composerCommand.prompt) {
      edit({ draft: "", goal: true });
      resetSkillMenuRef.current();
      return;
    }
    if (!answeringKey && (goalCommand || source.goal)
      && /^(clear|none|off)$/i.test(goalCommand ? composerCommand.prompt : originalText)) {
      edit({ draft: "", goal: false });
      await setGoal("clear");
      return;
    }
    if (composerCommand && composerCommand.name !== "plan" && !goalCommand) {
      if (composerCommand.name !== "side" || !composerCommand.prompt) edit({ draft: takesArgument(composerCommand.name) ? "" : composerCommand.prompt });
      resetSkillMenuRef.current();
      runComposerCommand(composerCommand.name, composerCommand.prompt);
      return;
    }
    const sourceCited = citedAttachments(source.draft, source.attachments, composers.uploads.get);
    const imageInputBlocked = !!noImageInputError && sourceCited.attachments.some((a) => isPictureType(a.mediaType));
    if (!answeringKey && imageInputBlocked) return;
    if (starter === undefined) {
      captureUiEvent({
        name: "first_action",
        surface: telemetrySurface,
        action: "typed_prompt",
      });
    }
    if (preparingSend.current) return;
    if (busy && openSession && pendingAgent && !takeoverConfirmed
      && (pendingAgent.harness !== openSession.harness || (pendingAgent.profile ?? null) !== (openSession.profile ?? null))) {
      const running = selectionHarness(harnesses, openSession);
      const runningName = running ? harnessDisplayName(running) : openSession.harnessName ?? openSession.harness;
      const nextName = activeHarness ? harnessDisplayName(activeHarness) : pendingAgent.harness;
      showConfirmDialog({
        title: m.chat_takeover_title({ agent: autoDir(runningName) }),
        description: m.chat_takeover_description({ agent: autoDir(nextName) }),
        confirmLabel: m.chat_takeover_confirm(),
        destructive: true,
        onCancel: "close",
        onConfirm: () => void send({ queue, starter, takeoverConfirmed: true, answeringKey }),
      });
      return;
    }
    const planRequested = composerCommand?.name === "plan";
    const goalRequested = !answeringKey && (goalCommand || source.goal);
    const independentPlanMode = effectiveCommandPlanMode(
      acpMode ? undefined : planActivation,
      planRequested || pickedPlanMode,
      planModeOverrideRef.current,
    );
    const planPermissionMode = planRequested && activeHarness?.id === "claude-code" ? "plan" : undefined;
    const { text, attachments: pending } = answeringKey
      ? { text: originalText, attachments: [] }
      : citedAttachments(composerCommand ? composerCommand.prompt : originalText, source.attachments, composers.uploads.get);
    const uploadIds = pending.map((a) => a.id);
    const pendingAnnotations = answeringKey ? [] : source.annotations;
    const wireAnnotations = pendingAnnotations.map(({ text }) => ({ text }));
    let sid = activeId;
    const active = () => isCurrentScope(sessionsOptions.queryKey) && (!sid || !deletedSessionIds.has(sid))
      && (!sideParentSessionId || !deletedSessionIds.has(sideParentSessionId));
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return composerMountedRef.current && active() && current.projectId === projectId
        && current.activeId === sid && current.mainView === mainView;
    };

    if (planRequested && !text && pending.length === 0 && pendingAnnotations.length === 0) {
      edit({ draft: "" });
      resetSkillMenuRef.current();
      try {
        if (activeHarness?.id === "claude-code") {
          setPermissionMode(planActive ? "auto" : "plan");
        } else if (planActivation === "command") {
          await setIndependentPlanMode(!planActive);
        } else {
          throw new Error(m.chat_selected_harness_unavailable());
        }
      } catch {
        if (inSourceScope()) setSettingsError(m.chat_toggle_plan_failed());
        if (active() && !composers.stashOf(stashKey).draft) edit({ draft: source.draft });
      }
      return;
    }
    const effective = composerSelection
      ? {
        ...composerSelection,
        ...(planPermissionMode ? { permissionMode: planPermissionMode } : {}),
      }
      : null;
    let planCommandMutation: number | null = null;
    const previousPlanModeOverride = planModeOverrideRef.current;
    if (planRequested && !acpMode && planActivation === "command") {
      planCommandMutation = ++planMutationSeq.current;
      planModeOverrideRef.current = true;
      setPlanModeOverride(true);
    }
    const clearFailedPlanCommand = () => {
      if (!inSourceScope() || planCommandMutation === null
        || planMutationSeq.current !== planCommandMutation) return;
      planModeOverrideRef.current = previousPlanModeOverride;
      setPlanModeOverride(previousPlanModeOverride);
    };
    if ((!text && pending.length === 0 && pendingAnnotations.length === 0) || (goalRequested && !text)) return;
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    const takeover = openSession && effective && (effective.harness !== openSession.harness
      || (effective.profile ?? null) !== (openSession.profile ?? null)) ? effective : undefined;
    const mode = queue && (busy || paused) && !takeover
      ? "queue"
      : busy && canSteerTurn && !queue && !takeover && !planRequested && !goalRequested
        ? "steer"
        : null;
    const steersIfRunning = !busy && !queue && !takeover && !planRequested && !goalRequested;
    const autoCompactOffered = cacheCold && !busy && !asking && bashCommand(source.draft) === null && !!activeHarness?.supportsCompaction;
    const compactFirst = autoCompactOffered && !fullContext && !takeover;
    const turnOpts = effective ? {
      agent: takeover,
      model: effective.model,
      serviceTier: effective.serviceTier,
      permissionMode: effective.permissionMode,
      planMode: busy && planActivation === "command" ? (independentPlanMode ?? openSession?.planMode) : independentPlanMode,
      reasoningLevel: effective.reasoningLevel,
    } : {};
    const finishSentMessage = () => {
      composers.settle(clientTurnId);
      if (inSourceScope()) {
        setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
        setFullContextSessionId(null);
      }
    };
    const assertNotCancelled = (signal: AbortSignal) => {
      if (signal.aborted) throw new PendingSendCancelled();
    };
    const awaitPendingUploads = (signal: AbortSignal): Promise<AttachmentRef[]> => {
      if (!pending.length) return Promise.resolve([]);
      return new Promise<AttachmentRef[]>((resolve, reject) => {
        const onAbort = () => reject(new PendingSendCancelled());
        if (signal.aborted) {
          onAbort();
          return;
        }
        signal.addEventListener("abort", onAbort, { once: true });
        void Promise.all(pending.map((a) => composers.uploads.awaitUpload(a.id, uploadChatAttachment))).then(
          (uploaded) => {
            signal.removeEventListener("abort", onAbort);
            resolve(uploaded.map((u) => ({ fileName: u.fileName, displayName: u.displayName })));
          },
          (error: unknown) => {
            signal.removeEventListener("abort", onAbort);
            reject(error instanceof Error ? error : new Error(String(error)));
          },
        );
      });
    };
    const busySend = busy || (paused && mode === "queue") || !!turnOpts.agent || compactFirst;
    if (busySend) {
      if (!activeId || !activeHarness?.agentReady || confirmedEmpty) {
        clearFailedPlanCommand();
        return;
      }
      if (mode === "steer") {
        const waiting = () => threadInnerRef.current?.querySelector(".msg-steer-pending");
        const waitingBefore = waiting()?.childElementCount ?? 0;
        riseIntoPlace(threadRef, threadInnerRef, () => {
          const steers = waiting();
          const label = steers?.lastElementChild;
          const steer = label?.previousElementSibling;
          if (!steers || steers.childElementCount <= waitingBefore || !(steer instanceof HTMLElement) || !(label instanceof HTMLElement)) return null;
          return { rising: [steer, label], fading: waitingBefore === 0 ? label : null };
        }, 3000);
      }
    } else if (!canRun || !effective) {
      clearFailedPlanCommand();
      if (!canRun && activeHarness?.agentReady) setModelPickerRequest((request) => request + 1);
      return;
    }

    const showIdle = !busySend && !usageLimit && (!queued.length || paused) && mode === null;
    const uploading = composers.uploads.needsUpload(uploadIds);
    const showUpload = busySend && uploading;
    const local = {
      id: `${showIdle && !uploading ? LOCAL_PREFIX : LOCAL_UPLOAD_PREFIX}${clientTurnId}`,
      text: text || (pendingAnnotations.length ? m.chat_asked_about_selection() : ""),
      attachments: pending.map((a) => ({ url: a.previewUrl, mediaType: a.mediaType, name: a.name })),
      annotations: pendingAnnotations,
      uploadIds,
    };
    try {
      const stash = { ...source, draft: starter ?? source.draft, attachments: pending, annotations: pendingAnnotations, settings: picks() ?? {} };
      composers.begin({ id: clientTurnId, key: fromKey, sessionId: sid, stash }, answeringKey ? { ...source, draft: "" } : EMPTY_COMPOSER_STASH);
      if (answeringKey) edit({ settings: {} });
      if (planPermissionMode && openSession && !takeover) setPermissionMode(planPermissionMode);
      setAttachError(null);
      setImageRefusedFor(null);

      if (!busySend) {
        preparingSend.current = true;
        try {
          if (!sid && effective) {
            riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
            const launchMessage = optimisticUserMessage(local, null);
            setLaunch({ projectId, sessionId: null, message: launchMessage });
            const session = await openNewSession(effective, independentPlanMode, launchMessage);
            sid = session.id;
            composers.update(clientTurnId, { key: `${embedded ? "side:" : ""}${sid}`, sessionId: sid, stash: { ...stash, settings: {} } });
          }
          if (!active()) return;
          if (!sid) throw new Error(m.chat_session_not_created());
          await loadChatMessages(sid);
        } finally {
          preparingSend.current = false;
          setLaunch(null);
        }
      }
      if (!sid || !active()) return;
      if (showIdle || showUpload) {
        if (showIdle && activeId !== null && inSourceScope()) riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
        dispatch({ type: "optimisticUser", sessionId: sid, ...local });
        if (showIdle) dispatch({ type: "busy", sessionId: sid, busy: true });
      }
      if (inSourceScope() && (!busySend || showUpload)) pinTranscriptToBottom();

      const targetSessionId = sid;
      const response = await composers.runPendingSend(targetSessionId, !busySend, async (signal, markSubmitted) => {
        const attachmentRefs = await awaitPendingUploads(signal);
        assertNotCancelled(signal);
        if (acpMode && planRequested) await setIndependentPlanMode(true);
        return queueSessionMutation(async () => {
          assertNotCancelled(signal);
          if (compactFirst) {
            const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, targetSessionId, {});
            dispatch({ type: "upsertMessage", sessionId: targetSessionId, message, onlyIfMissing: true });
          }
          if (goalRequested) {
            const session = await patchChatSession(targetSessionId, { goal: text });
            setSessions((current) => current.map((candidate) => candidate.id === session.id ? session : candidate));
          }
          assertNotCancelled(signal);
          markSubmitted();
          if (uploading) dispatch({ type: "submitLocal", sessionId: targetSessionId, messageId: local.id });
          return sendChatMessage(
            targetSessionId,
            text,
            clientTurnId,
            turnOpts,
            attachmentRefs.length ? attachmentRefs : undefined,
            wireAnnotations,
            mode ?? (steersIfRunning ? "steer" : undefined),
          );
        });
      });
      finishSentMessage();
      const refresh = "turn" in response
        ? response.turn.existing || (!busySend && response.turn.queued)
        : !busySend;
      if (showIdle || showUpload) {
        dispatch({ type: showUpload || refresh ? "removeLocal" : "confirmLocal", sessionId: sid, messageId: local.id });
      }
      if (refresh) await reseedSession(sid);
    } catch (err) {
      if (!active()) return;
      const rejected = err instanceof RejectedResponseError;
      const unconfirmed = err instanceof UnconfirmedSendError || (!sid && !rejected);
      if (sid && unconfirmed) {
        if (!showIdle && !showUpload) {
          dispatch({ type: "optimisticUser", sessionId: sid, ...local });
          dispatch({ type: "submitLocal", sessionId: sid, messageId: local.id });
          if (inSourceScope()) pinTranscriptToBottom();
        }
        const accepted = await awaitChatSubmission(sid, clientTurnId, active);
        if (accepted === undefined) return;
        if (accepted) {
          finishSentMessage();
          dispatch({ type: "confirmLocal", sessionId: sid, messageId: local.id });
          await reseedSession(sid);
          dispatch({ type: "removeLocal", sessionId: sid, messageId: local.id });
          return;
        }
      }
      if (sid) {
        dispatch({ type: "removeLocal", sessionId: sid, messageId: local.id });
        if (showIdle) dispatch({ type: "busy", sessionId: sid, busy: false });
      }
      if (rejected) composers.uploads.invalidate(uploadIds);
      clearFailedPlanCommand();
      const cancelled = err instanceof PendingSendCancelled;
      const msg = err instanceof Error ? err.message : String(err);
      const returned = composers.fail(
        clientTurnId, unconfirmed ? "unconfirmed" : "refused", cancelled ? undefined : msg, !unconfirmed && !answeringKey,
      );
      if (sid && (unconfirmed || rejected)) void reseedSession(sid);
      if (!returned || cancelled) return;
      if (!sid) {
        showAlert(m.chat_message_not_sent({ error: ltr(msg) }), "error");
      } else {
        dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(msg) }) });
      }
    }
  }

  async function openNewSession(selection: ModelSelection, planMode: boolean | undefined, launchMessage?: ChatMessage) {
    const scope = composerScopeRef.current;
    const visit = projectVisitRef.current;
    const created = newProject !== null ? await mutCreateScratchProject.runAsHeadlessPromise(workspace, {}) : null;
    const opened = sideParentSessionId
      ? await mutOpenSideChat.runAsHeadlessPromise(workspace, sideParentSessionId, selection, {})
      : await mutCreateChatSession.runAsHeadlessPromise(workspace, created?.id ?? projectId, selection.harness, {
        profile: selection.profile,
        model: selection.model,
        serviceTier: selection.serviceTier,
        permissionMode: selection.permissionMode,
        planMode,
        reasoningLevel: selection.reasoningLevel,
        disabledLitSources: draftLitSources ?? undefined,
      }, {});
    const session = sideParentSessionId && planMode ? await patchChatSession(opened.id, { planMode }) : opened;
    const name = newProject?.trim();
    if (created && name) {
      await mutUpdateProject.runAsHeadlessPromise(workspace, session.projectId, { name }, {})
        .catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
    }
    setLitDraft({ projectId, disabled: null });
    if (sideParentSessionId && draftLitSources !== null) {
      await mutSetChatLitSources.runAsHeadlessPromise(workspace, session.id, draftLitSources, {});
    }
    const here = session.projectId === projectId;
    if (here && isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit) {
      setSessions((cur) => [session, ...cur.filter((row) => row.id !== session.id)]);
      if (!queryClient.getQueryData(sessionsOptions.queryKey)) void syncSessionList(true);
    }
    if (isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit && composerScopeRef.current === scope) {
      const typed = composers.stashOf(stashKey);
      composers.edit(stashKey, EMPTY_COMPOSER_STASH);
      composers.edit(`${embedded ? "side:" : ""}${session.id}`, { ...typed, settings: {}, newProject: null });
      if (launchMessage) flushSync(() => setLaunch((current) => current?.message === launchMessage ? { ...current, sessionId: session.id } : current));
      onActiveSessionChangeRef.current(session.id, { replace: true, projectId: session.projectId, launching: Boolean(launchMessage) });
      composerScopeRef.current = { ...scope, activeId: session.id };
    }
    return session;
  }

  async function runShell() {
    if (switchingAgent) return;
    const currentDraft = composers.stashOf(stashKey).draft;
    const command = bashCommand(currentDraft);
    if (!command) return;
    setSettingsError(null);
    if (busy) {
      setSettingsError(m.chat_bash_busy());
      return;
    }
    let sid = activeId;
    if (!sid && (!canRun || !composerSelection)) {
      setSettingsError(m.chat_selected_harness_unavailable());
      return;
    }
    const sourceScope = composerScopeRef.current;
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return current.projectId === sourceScope.projectId
        && current.activeId === sid
        && current.mainView === sourceScope.mainView;
    };
    const attemptId = `sh_${crypto.randomUUID()}`;
    const stash = { ...EMPTY_COMPOSER_STASH, draft: currentDraft, newProject };
    composers.begin({ id: attemptId, key: stashKey, sessionId: sid, stash: { ...stash, settings: sid ? {} : settings } }, { ...composers.stashOf(stashKey), draft: "", newProject: null, settings: sid ? settings : {} });
    resetSkillMenuRef.current();
    if (!sid) {
      try {
        const planMode = effectiveCommandPlanMode(
          planActivation,
          pickedPlanMode,
          planModeOverrideRef.current,
        );
        if (!composerSelection) throw new Error(m.chat_selected_harness_unavailable());
        sid = (await openNewSession(composerSelection, planMode)).id;
        composers.update(attemptId, { key: `${embedded ? "side:" : ""}${sid}`, sessionId: sid, stash });
      } catch (err) {
        const detail = err instanceof Error ? err.message : String(err);
        const returned = composers.fail(attemptId, err instanceof RejectedResponseError ? "refused" : "unconfirmed", detail);
        if (returned && inSourceScope()) setSettingsError(m.chat_bash_failed({ error: ltr(detail) }));
        return;
      }
    }
    const localId = `${LOCAL_PREFIX}shell-${Date.now()}`;
    dispatch({ type: "localShell", sessionId: sid, id: localId, command });
    if (inSourceScope()) pinTranscriptToBottom();
    try {
      const { message } = await mutRunShellCommand.runAsHeadlessPromise(workspace, sid, command, {});
      composers.settle(attemptId);
      dispatch({ type: "upsertMessage", sessionId: sid, message });
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      if (!(err instanceof RejectedResponseError)) {
        composers.fail(attemptId, "unconfirmed", detail);
        dispatch({ type: "removeLocal", sessionId: sid, messageId: localId });
        return;
      }
      composers.settle(attemptId);
      dispatch({
        type: "localShell",
        sessionId: sid,
        id: localId,
        command,
        error: m.chat_bash_failed({ error: ltr(detail) }),
      });
    }
  }

  function stop() {
    if (!activeId) return;
    const { cancelled, allIdle } = composers.cancelPendingSends(activeId);
    if (cancelled && (allIdle || !serverBusy)) return;
    mutInterruptChat.runWithOptions(workspace, activeId, {
      onError: (error) => setSettingsError(m.chat_stop_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  async function resume() {
    if (!activeId || resuming) return;
    const sessionId = activeId;
    setSettingsError(null);
    setResumingSessionId(sessionId);
    try {
      const turnOpts = composerSelection && !pendingAgent ? {
        model: composerSelection.model,
        serviceTier: composerSelection.serviceTier,
        permissionMode: composerSelection.permissionMode,
        planMode: planActivation === "command" ? (planModeOverride ?? openSession?.planMode) : undefined,
        reasoningLevel: composerSelection.reasoningLevel,
      } : {};
      const response = await mutResumeChat.runAsHeadlessPromise(workspace, sessionId, turnOpts, {});
      if (response.turn?.existing) await reseedSession(sessionId);
    } catch (error) {
      setSettingsError(m.chat_resume_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }));
    } finally {
      setResumingSessionId((current) => current === sessionId ? null : current);
    }
  }

  const recoverFailedTurn = useCallback(
    async (turnId: string, action: "retry" | "continue") => {
      if (!activeId || recoveringTurnRef.current) return;
      recoveringTurnRef.current = true;
      setSettingsError(null);
      setRecoveringTurnId(turnId);
      try {
        const turnOpts = recoveryTurnOptions({
          model: recoveryOverrides.model,
          serviceTier: recoveryOverrides.serviceTier,
          permissionMode: recoveryOverrides.permissionMode,
          planMode: recoveryOverrides.planMode,
          reasoningLevel: recoveryOverrides.reasoningLevel,
        });
        const sessionId = activeId;
        const response = await mutRecoverChatTurn.runAsHeadlessPromise(workspace, sessionId, turnId, action, turnOpts, {});
        if (response.turn.existing) await reseedSession(sessionId);
        setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
      } catch (error) {
        setSettingsError(m.chat_recover_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }));
      } finally {
        recoveringTurnRef.current = false;
        setRecoveringTurnId(null);
      }
    },
    [workspace, activeId, recoveryOverrides, reseedSession],
  );
  const signIn = useAgentSignIn();
  const agentName = activeHarness?.profile?.name ?? (activeHarness && harnessDisplayName(activeHarness));
  const accountOf = (entry: { harness: string; profile?: string | null }) =>
    activeHarness && entry.harness === activeHarness.id && (entry.profile ?? null) === (activeHarness.profile?.id ?? null);
  const usageLimit = composerSelection && limitFor(composerSelection);
  const limitName = usageLimit?.model && selectedModel ? harnessModelLabel(selectedModel) : usageLimit?.model ?? agentName;
  const unknownReset = limitTurn?.resetAt == null && limitTurn?.cause === "usage_limit";
  const limitRetry = activeHarness && limitTurn?.turnId && limitTurn.recoveryAction && (usageLimit || unknownReset)
    && (!limitTurn.harness
      || (limitTurn.harness === activeHarness.id && (limitTurn.profile ?? null) === (activeHarness.profile?.id ?? null)))
    ? { turnId: limitTurn.turnId, action: limitTurn.recoveryAction }
    : undefined;
  const clearLimit = useMutate(mutClearUsageLimit);

  const compaction = messages.at(-1)?.parts.find((part) => part.tool === "compacted")?.state?.status;
  const compacting = compaction === "running" || (compaction === "completed" && !usageLimit && !limitTimerStopped);
  const sentBehindCompaction = compacting && queued[0]?.dispatchState === "queued" ? queued[0] : null;
  const parked = sentBehindCompaction ? queued.slice(1) : queued;
  const pendingSent = sentBehindCompaction ? [sentBehindCompaction, ...unreadSteers] : unreadSteers;
  const firstBlockedQueueIndex = parked.findIndex((item) => item.dispatchState === "blocked");

  const composerSignedOut = activeHarness?.authState === "needsLogin" && (activeHarness.id !== "claude-code" || Boolean(activeHarness.profile) || activeHarness.loginEligible);
  const signedOutTurn = composerSignedOut && messages.at(-1)?.parts.find((part) => part.id === "turn-recovery" && isSignInFailure(part));
  const signInTurn = signedOutTurn ? signedOutTurn.state?.input : undefined;
  const signInRecovery = parseRecoveryAction(signInTurn?.recoveryAction);
  const composerSignIn = composerSignedOut ? signIn(activeHarness, () => {
    if (signInTurn?.turnId && (signInRecovery === "retry" || signInRecovery === "continue")) {
      void recoverFailedTurn(signInTurn.turnId, signInRecovery);
    }
  }) : undefined;
  const hasComposerSignIn = Boolean(composerSignIn);
  const signInRef = useRef(signIn);
  signInRef.current = signIn;
  const compactSessionRef = useRef(compactSession);
  compactSessionRef.current = compactSession;
  const failureActions = useMemo<FailureActions | undefined>(() => {
    if (!activeHarness) return undefined;
    const failedAgent = (input: FailureInput) => input.harness
      ? selectionHarness(harnesses, { harness: input.harness, profile: input.profile ?? null }) ?? (input.harness === activeHarness.id ? activeHarness : undefined)
      : activeHarness;
    return {
      agent: failedAgent,
      fix: (cause, input) => {
        if (cause === "sign_in") {
          const agent = failedAgent(input);
          const action = parseRecoveryAction(input.recoveryAction);
          if (agent && harnessKey(agent) === harnessKey(activeHarness) && hasComposerSignIn) return undefined;
          return signInRef.current(agent, () => { if (input.turnId && (action === "retry" || action === "continue")) void recoverFailedTurn(input.turnId, action); });
        }
        if (cause === "model_unavailable" || cause === "usage_limit") return () => setModelPickerRequest((request) => request + 1);
        if (cause === "context_full" && activeHarness.supportsCompaction) return () => void compactSessionRef.current();
        return undefined;
      },
    };
  }, [activeHarness, harnesses, hasComposerSignIn, recoverFailedTurn]);

  const forkTurn = useCallback(
    (messageId: string, text: string) => {
      if (!activeId || busy || !activeHarness?.agentReady) return;
      const sid = activeId;
      pinTranscriptToBottom();
      mutForkChatTurn.runWithOptions(workspace, { id: sid, projectId }, messageId, text, {
        onError: (err) => {
          const detail = err instanceof Error ? err.message : String(err);
          dispatch({ type: "localError", sessionId: sid, text: m.chat_resend_failed({ error: ltr(detail) }) });
        },
      });
    },
    [workspace, activeId, projectId, busy, activeHarness?.agentReady, pinTranscriptToBottom, dispatch],
  );

  const selectBranch = useCallback(
    (leafId: string) => {
      if (!activeId || busy) return;
      const sid = activeId;
      mutSelectChatBranch.runWithOptions(workspace, sid, leafId, {
        onError: (err) => {
          const detail = err instanceof Error ? err.message : String(err);
          dispatch({ type: "localError", sessionId: sid, text: m.chat_switch_fork_failed({ error: ltr(detail) }) });
        },
      });
    },
    [workspace, activeId, busy, dispatch],
  );

  const forkedForNonce = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (!focusedMessage || focusedMessage.sessionId !== activeId || busy) return;
    if (forkedForNonce.current === focusedMessage.nonce) return;
    const { messageId } = focusedMessage;
    if (messages.some((message) => message.id === messageId)) {
      forkedForNonce.current = focusedMessage.nonce;
      return;
    }
    if (!allMessages.some((message) => message.id === messageId)) return;
    forkedForNonce.current = focusedMessage.nonce;
    const previous = activeLeafRef.current;
    if (focusedMessage.query && previous) {
      setBranchReturn((current) => current?.sessionId === activeId ? current : { sessionId: activeId, leafId: previous });
    }
    selectBranch(messageId);
  }, [focusedMessage, activeId, busy, messages, allMessages, selectBranch]);
  const restoreSearchBranch = useCallback(() => {
    if (!branchReturn || branchReturn.sessionId !== activeId) return;
    selectBranch(branchReturn.leafId);
    setBranchReturn(null);
  }, [branchReturn, activeId, selectBranch]);
  const searchedPart = useMemo(() => {
    if (focusedMessage?.sessionId !== activeId || !focusedMessage.partId) return undefined;
    const message = allMessages.find((message) => message.id === focusedMessage.messageId);
    return message && findPartById(message.parts, focusedMessage.partId);
  }, [focusedMessage, activeId, allMessages]);
  const allMessagesRef = useRef(allMessages);
  allMessagesRef.current = allMessages;
  const respond = useCallback(
    (answer: RespondReq): Promise<boolean> => {
      if (!activeId) return Promise.resolve(false);
      const deliver = () => mutRespondChat.runAsHeadlessPromise(workspace, { id: activeId, projectId }, answer, {}).then(() => true, (error: unknown) => {
        showAlert(error instanceof Error ? error.message : String(error), "error");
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

  const questions = useQuestions(activeId, pendingQuestions, respond, composers);

  const openSwarmQuestions = useMemo(
    () => (swarmQuestions && !swarmQuestions.hidden
      ? swarmQuestions.questions.filter((q) => q.status === "open" && q.audience === "operator")
      : []),
    [swarmQuestions],
  );
  const swarmMemberById = useMemo(
    () => new Map((swarmQuestions?.members ?? []).map((member) => [member.id, member])),
    [swarmQuestions?.members],
  );
  const [swarmQuestionSelectedId, setSwarmQuestionSelectedId] = useState<string | null>(null);
  const [swarmQuestionBusyKeys, setSwarmQuestionBusyKeys] = useState<ReadonlySet<string>>(() => new Set());
  const swarmFocusId = swarmQuestions?.focusId ?? null;
  const swarmFocusNonce = swarmQuestions?.focusNonce ?? 0;
  useEffect(() => {
    if (swarmFocusId && swarmFocusNonce > 0) setSwarmQuestionSelectedId(swarmFocusId);
  }, [swarmFocusId, swarmFocusNonce]);

  const activeSwarmQuestionIndex = useMemo(() => {
    if (questions.part !== null || openSwarmQuestions.length === 0) return -1;
    if (swarmQuestionSelectedId) {
      const idx = openSwarmQuestions.findIndex((q) => q.id === swarmQuestionSelectedId);
      if (idx >= 0) return idx;
    }
    return 0;
  }, [questions.part, openSwarmQuestions, swarmQuestionSelectedId]);
  const activeSwarmQuestion = activeSwarmQuestionIndex >= 0 ? openSwarmQuestions[activeSwarmQuestionIndex] : null;
  const activeSwarmDraftKey = swarmQuestions && activeSwarmQuestion
    ? `swarm-question:${swarmQuestions.swarmId}:${activeSwarmQuestion.id}`
    : null;
  const activeSwarmPart = useMemo<ChatPart | null>(() => {
    if (!activeSwarmQuestion) return null;
    const sameTitleAndBody = activeSwarmQuestion.body.trim() === activeSwarmQuestion.title.trim();
    return {
      id: activeSwarmQuestion.id,
      type: "prompt",
      prompt: {
        kind: "question",
        header: activeSwarmQuestion.askerKind === "member" ? undefined : (sameTitleAndBody ? undefined : activeSwarmQuestion.title),
        question: sameTitleAndBody ? activeSwarmQuestion.title : activeSwarmQuestion.body,
        options: (activeSwarmQuestion.options ?? []).map((opt) => ({
          label: opt.label,
          description: opt.description ?? undefined,
        })),
        multiSelect: Boolean(activeSwarmQuestion.multiSelect),
        resolved: false,
      },
    };
  }, [activeSwarmQuestion]);
  const swarmQuestionBusy = activeSwarmDraftKey !== null && swarmQuestionBusyKeys.has(activeSwarmDraftKey);
  const swarmQuestionsPaused = Boolean(swarmQuestions?.paused);
  const submitSwarmAnswer = useCallback(
    async (answers: string[], note: string) => {
      if (!swarmQuestions || swarmQuestions.paused || !activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
      const trimmed = note.trim();
      if (answers.length === 0 && !trimmed) return;
      const qid = activeSwarmQuestion.id;
      const key = activeSwarmDraftKey;
      setSwarmQuestionBusyKeys((prev) => new Set(prev).add(key));
      try {
        await workspace.api.answerSwarmQuestion(swarmQuestions.swarmId, qid, {
          answers,
          note: trimmed || undefined,
        });
        composers.edit(key, EMPTY_COMPOSER_STASH);
      } catch (error) {
        showAlert(error instanceof Error ? error.message : String(error), "error");
      } finally {
        setSwarmQuestionBusyKeys((prev) => {
          if (!prev.has(key)) return prev;
          const next = new Set(prev);
          next.delete(key);
          return next;
        });
      }
    },
    [swarmQuestions, activeSwarmQuestion, activeSwarmDraftKey, swarmQuestionBusyKeys, workspace.api, composers],
  );
  const pickSwarmOption = useCallback(
    (label: string) => {
      if (!activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionsPaused || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
      const key = activeSwarmDraftKey;
      const cur = composers.stashOf(key);
      if (activeSwarmQuestion.multiSelect) {
        const picked = cur.picked.includes(label)
          ? cur.picked.filter((item) => item !== label)
          : [...cur.picked, label];
        composers.edit(key, { picked });
        return;
      }
      composers.edit(key, { picked: [label] });
      void submitSwarmAnswer([label], cur.draft);
    },
    [activeSwarmQuestion, activeSwarmDraftKey, swarmQuestionsPaused, swarmQuestionBusyKeys, composers, submitSwarmAnswer],
  );
  const askDirectorFromSwarmQuestion = async () => {
    if (!activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
    const text = composers.stashOf(activeSwarmDraftKey).draft.trim();
    if (!text) return;
    const qid = activeSwarmQuestion.id;
    const key = activeSwarmDraftKey;
    setSwarmQuestionBusyKeys((prev) => new Set(prev).add(key));
    try {
      await send({
        starter: `Re \`${qid}\`: ${text}`,
        answeringKey: key,
      });
    } finally {
      setSwarmQuestionBusyKeys((prev) => {
        if (!prev.has(key)) return prev;
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const askingNative = questions.part !== null;
  const askingSwarm = !askingNative && activeSwarmPart !== null;
  const asking = askingNative || askingSwarm;
  const showQuestion = questions.show;
  const searchedPartId = focusedMessage?.sessionId === activeId ? focusedMessage.partId : undefined;
  useEffect(() => {
    if (searchedPartId) showQuestion(searchedPartId);
  }, [searchedPartId, showQuestion]);

  useEffect(() => {
    if (contentLoading || historyLoading || !focusedMessage?.query || focusedMessage.sessionId !== activeId || openedSearchNonce === focusedMessage.nonce) return;
    const message = messages.find((message) => message.id === focusedMessage.messageId);
    if (!message) return;
    openedSearchNonce = focusedMessage.nonce;
    const part = focusedMessage.partId ? findPartById(message.parts, focusedMessage.partId) : undefined;
    handedOffSearchNonce = (focusedMessage.spawnPartId ? openSubagent : part?.prompt?.kind === "plan" && openPlan) ? focusedMessage.nonce : undefined;
    if (focusedMessage.spawnPartId) openSubagent?.(focusedMessage.spawnPartId, undefined, "preview");
    else if (part?.prompt?.kind === "plan") openPlan?.(part.prompt.plan ?? "", part.id, "preview");
  }, [contentLoading, historyLoading, focusedMessage, activeId, messages, openSubagent, openPlan]);
  useLayoutEffect(() => {
    if (!focusedMessage?.query || !focusedMessage.partId || focusedMessage.sessionId !== activeId) return undefined;
    const root = threadRef.current?.closest(".chat-pane")?.querySelector<HTMLElement>(`.chat-prompt-questions [data-part-id="${CSS.escape(focusedMessage.partId)}"]`);
    if (!root || !("highlights" in CSS) || typeof Highlight === "undefined") return undefined;
    const name = embedded ? "side-chat-search-prompt" : "chat-search-prompt";
    const highlight = new Highlight(...chatSearchRanges(root, focusedMessage.query));
    CSS.highlights.set(name, highlight);
    root.scrollIntoView({ block: "nearest" });
    return () => { if (CSS.highlights.get(name) === highlight) CSS.highlights.delete(name); };
  }, [focusedMessage, activeId, questions.part, embedded]);

  function cancelQueued(itemId: string) {
    if (!activeId) return;
    mutCancelQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_remove_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function retryQueued(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutRetryQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_retry_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function commitQueuedEdit() {
    const editing = editingQueued;
    if (!editing) return;
    setEditingQueued(null);
    const next = editing.text.trim();
    if (!next || next === editing.original.trim()) return;
    setSettingsError(null);
    mutEditQueuedMessage.runWithOptions(workspace, editing.sessionId, editing.id, next, {
      onError: (error) => {
        setSettingsError(m.chat_edit_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }));
        setEditingQueued((current) => current ?? { ...editing, text: next });
      },
    });
  }

  useEffect(() => {
    const editing = editingQueued;
    if (!editing || editing.sessionId !== activeId || !queueItems || parked.some((item) => item.id === editing.id)) return;
    setEditingQueued(null);
    const unsaved = editing.text.trim();
    if (!unsaved || unsaved === editing.original.trim()) return;
    setSettingsError(m.chat_edit_queued_sent_first());
    if (!composers.stashOf(stashKey).draft.trim()) {
      composerRef.current?.setText(unsaved, unsaved.length);
      composerRef.current?.focus("end");
    }
  }, [editingQueued, activeId, queueItems, parked, composers, stashKey]);

  function sendQueuedNow(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutSteerQueuedMessage.runWithOptions(workspace, activeId, itemId, busy, {
      onError: (error) => setSettingsError(m.chat_send_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  useHotkey("Escape", () => {
    if (commandRegion() !== (embedded ? "right" : "left")) return;
    stop();
    composerRef.current?.focus();
  }, { enabled: busy && mainView === "chat", preventDefault: true, stopPropagation: false, conflictBehavior: "allow" });

  function stopNotifyingParent(session: ChatSession) {
    mutPatchChatSession.run(workspace, session, { notifyParent: false });
  }

  function rename(session: ChatSession, title: string) {
    mutPatchChatSession.run(workspace, session, { title });
  }

  function removeSession(session: ChatSession) {
    const target = workspace;
    const title = session.title?.trim() || m.chat_untitled();
    const unnamed = sidebarProjects.find((project) => project.id === session.projectId)?.unnamed;
    const siblings = queryClient.getQueryData(target.queries.listChatSessionsQuery(session.projectId).queryKey)?.filter((row) => row.id !== session.id && !row.sideParentSessionId);
    const lastOfUnnamed = unnamed && !siblings?.length;
    showConfirmDialog({
      title: m.chat_delete_forever(),
      description: lastOfUnnamed
        ? m.chat_delete_scratch_session_confirm({ title: autoDir(title) })
        : session.sideParentSessionId
          ? m.side_chat_delete_confirm({ title: autoDir(title) })
          : m.chat_delete_session_confirm({ title: autoDir(title) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => {
        const active = session.id === activeSessionId;
        if (active && !lastOfUnnamed) onActiveSessionChangeRef.current(null, { replace: true });
        mutDeleteChatSession.runWithOptions(target, session, { onSuccessData: () => {
          forgetSession(session.id);
          if (!lastOfUnnamed) return;
          target.setScopedQueryData(target.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          target.invalidation.removeProject(session.projectId);
          if (active) void navigate({ to: "/projects", replace: true });
        } });
      },
    });
  }

  const startNewProject = useCallback(() => {
    composerScopeRef.current = { ...composerScopeRef.current };
    setNewProject("");
    requestNewChatFocus(projectId);
    onActiveSessionChange(null);
  }, [onActiveSessionChange, projectId, setNewProject, requestNewChatFocus]);
  const startChatIn = useCallback((target: string) => {
    if (sidebarProjects.find((project) => project.id === target)?.unnamed) {
      startNewProject();
      return;
    }
    composerScopeRef.current = { ...composerScopeRef.current };
    setNewProject(null, target);
    requestNewChatFocus(target);
    onActiveSessionChange(null, { projectId: target });
  }, [onActiveSessionChange, sidebarProjects, startNewProject, setNewProject, requestNewChatFocus]);

  const openSpawnedSession = useCallback(
    async (sessionId: string) => {
      const visit = projectVisitRef.current;
      const scope = composerScopeRef.current;
      try {
        const session = await getChatSession(sessionId);
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        onOpenDelegate?.(sessionId, session.projectId);
      } catch (error) {
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        showAlert(error instanceof Error ? error.message : String(error), "error");
      }
    },
    [onOpenDelegate, getChatSession],
  );
  const openSpawnedSessionInBackground = useCallback((sessionId: string) => { void openSpawnedSession(sessionId); }, [openSpawnedSession]);
  const recoverFailedTurnInBackground = useCallback((turnId: string, action: "retry" | "continue") => { void recoverFailedTurn(turnId, action); }, [recoverFailedTurn]);

  const newTask = () => {
    if (commandRegion() === "right" && document.querySelector(".right-pane [data-side-chat]")) return;
    startChatIn(projectId);
  };
  useHotkey(appHotkeys["task.new"], newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });
  useHotkey(appHotkeys["chat.find"], openFind, { enabled: mainView === "chat" && !contentInert && (embedded ? searchRegion === "right" : searchRegion !== "right"), requireReset: true, ignoreInputs: false, capture: true, conflictBehavior: "allow" });
  useHotkey("Mod+Shift+Enter", newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });

  const headerClass = `chat-header flex items-center gap-2 py-0 px-4 bg-background shrink-0 h-12 mac-titlebar:h-titlebar relative z-4 w-full max-w-readable my-0 mx-auto [&::after]:content-[''] [&::after]:absolute [&::after]:top-full [&::after]:start-0 [&::after]:end-0 [&::after]:h-6 [&::after]:bg-[linear-gradient(to_bottom,_var(--base),_transparent)] [&::after]:pointer-events-none`;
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
          <div key={mainView} className="settings-view-scroll flex-1 min-h-0 overflow-y-auto [scrollbar-gutter:stable_both-edges]">
            {contentError ? <div role="alert" className="p-6 text-subtext">{contentError}<Button onClick={onRetryContent}>{m.app_retry()}</Button></div>
              : contentLoading ? <LoadingRow className="p-6"><Spinner />{m.chat_panel_loading_conversation()}</LoadingRow> : children}
          </div>
        </section>
      </>
    );
  }

  return (
    <>
      <section inert={contentInert} data-side-chat={embedded || undefined} className="chat-pane relative flex-1 min-w-0 flex flex-col bg-background min-h-0">
        {/* Header — session title on the left, end-pane view switchers on the
          right, fading into the chat below (sessions live in the rail). */}
        <div className={shell.railDocked || embedded ? "contents" : "chat-heading-row grid shrink-0 grid-cols-[4.875rem_minmax(0,1fr)_4.875rem] mac-titlebar:grid-cols-titlebar-chat items-center"}>
          {railClosedControls}
          <div className={headerClass}>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            {activeSession && <>
              {parentTab && (
                <Tooltip interactive content={backLabel}>
                  <IconButton aria-label={backLabel} onClick={() => onOpenDelegate?.(parentTab.id)} className="-ms-1.5">
                    <ArrowLeft size={16} className="rtl:-scale-x-100" />
                  </IconButton>
                </Tooltip>
              )}
              {!hideDelete ? (
                <ChatTitleField
                  key={activeSession.id}
                  title={savedTitle}
                  label={embedded ? m.side_chat_title() : m.chat_panel_session_title()}
                  revealing={activeTitleReveal !== undefined}
                  onRename={(title) => rename(activeSession, title)}
                  onDone={() => composerRef.current?.focus()}
                />
              ) : savedTitle && (
                <PaperTitle variant="header" className="flex-initial" title={savedTitle}>
                  <TitleReveal key={activeTitleReveal ?? "static"} title={savedTitle} animate={activeTitleReveal !== undefined} />
                </PaperTitle>
              )}
              {!savedTitle && busy && <Spinner />}
              {savesProject ? null : activeSession.pendingProject ? <PendingProjectMove session={activeSession} /> : (
                <span className="min-w-0 truncate rounded-md border border-border bg-surface px-2.5 py-0.5 text-sm font-normal text-subtext" title={projectName}>
                  {projectName}
                </span>
              )}
            </>}
          </div>
          {embedded && activeSession?.sideParentSessionId && !hideDelete && (
            <IconButton aria-label={m.side_chat_delete()} data-tip={m.side_chat_delete()} onClick={() => removeSession(activeSession)}>
              <Trash2 size={16} />
            </IconButton>
          )}
          {embedded && activeSession && confirmStop && (
            <Tooltip interactive content={m.swarm_stop()}>
              <Button
                type="button"
                size="small"
                variant="ghost"
                disabled={!busy}
                aria-label={m.swarm_stop()}
                className="h-7 gap-1 px-2 text-xs text-accent-red"
                onClick={() => {
                  const name = activeSession.title?.trim() || "agent";
                  showConfirmDialog({
                    title: m.swarm_member_stop_confirm_title({ name: autoDir(name) }),
                    description: m.swarm_member_stop_confirm_description(),
                    confirmLabel: m.swarm_member_stop_confirm_action(),
                    destructive: true,
                    onCancel: "close",
                    onConfirm: () => stop(),
                  });
                }}
              >
                <Square size={12} aria-hidden="true" />
                <span>{m.swarm_stop()}</span>
              </Button>
            </Tooltip>
          )}
          {embedded && <IconButton aria-label={m.chat_search_title()} data-tip={findRequest === null ? m.chat_search_title() : undefined} aria-expanded={findRequest !== null} aria-keyshortcuts="Control+f Meta+f" onClick={openFind}><Search size={16} /></IconButton>}
          </div>
        </div>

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
          <div className="chat-loading flex-1 min-h-0 overflow-hidden [scrollbar-gutter:stable_both-edges]" role="status" aria-label={m.chat_panel_loading_conversation()} aria-busy="true">
            <div aria-hidden="true" className="mx-auto flex h-full w-full max-w-readable flex-col gap-6 px-4 pb-8 pt-4 motion-safe:animate-pulse">
              <div className="ms-auto h-14 w-3/5 shrink-0 rounded-lg bg-panel" />
              <div className="flex shrink-0 flex-col gap-3">
                {["w-5/6", "w-full", "w-11/12", "w-2/3", "w-full", "w-3/4", "w-1/2"].map((width, index) => (
                  <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />
                ))}
              </div>
              <div className="ms-auto h-10 w-2/5 shrink-0 rounded-lg bg-panel" />
              <div className="flex shrink-0 flex-col gap-3">
                {["w-full", "w-11/12", "w-3/4", "w-5/6", "w-1/2", "w-full", "w-5/6", "w-11/12", "w-2/3", "w-3/4", "w-1/3"].map((width, index) => (
                  <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />
                ))}
              </div>
              <div className="ms-auto h-16 w-1/2 shrink-0 rounded-lg bg-panel" />
            </div>
          </div>
        ) : !threadMounted && (activeSession?.sideParentSessionId || sideParentSessionId) ? (
          <div className="chat-empty min-h-0 flex flex-1 flex-col items-center justify-center-safe gap-3 overflow-y-auto px-8 before:h-5 before:shrink-0 after:h-5 after:shrink-0 text-center text-subtext">
            <MessagesSquare size={22} />
            <p className="m-0 text-balance">{m.side_chat_empty()}</p>
          </div>
        ) : !threadMounted ? (
          <div className="chat-empty min-h-0 flex-1 flex flex-col items-center justify-center-safe overflow-y-auto text-text px-8 before:h-8 before:shrink-0 after:h-8 after:shrink-0 text-center [&_h2]:m-0 [&_h2]:text-5xl [&_h2]:font-medium [&_h2]:tracking-tight [&_h2]:text-text">
            <div className="chat-empty-mark w-10.5 h-10.5 mb-5.5 [&_svg]:block [&_svg]:w-full [&_svg]:h-full">
              <BrandMark />
            </div>
            <h2>{m.chat_panel_what_should_we_research()}</h2>
            {starterLoading && (
              <>
                <div className={STARTER_GRID_CLASS} aria-hidden="true">
                  {STARTER_ICONS.map((Icon, index) => (
                    <div
                      key={index}
                      className={`flex min-h-22 animate-pulse flex-col items-start justify-center gap-2.5 rounded-xl border bg-background px-5 py-4 ${STARTER_TONES[index].box}`}
                    >
                      <span className={`flex w-full items-center gap-2.5 ${STARTER_TONES[index].icon}`}>
                        <Icon size={16} />
                        <span className="h-3.5 w-2/5 rounded-xs bg-panel" />
                      </span>
                      <span className="h-3 w-4/5 rounded-xs bg-panel" />
                    </div>
                  ))}
                </div>
                <LoadingRow className="mt-3" role="status">
                  <Spinner />
                  <span>{m.chat_panel_starter_generating()}</span>
                </LoadingRow>
              </>
            )}
            {starterPrompts && starterPrompts.length > 0 && (
              <div className={STARTER_GRID_CLASS} role="group" aria-label={m.chat_panel_starter_prompts()} inert={connection !== null}>
                {starterPrompts.map((item, index) => {
                  const Icon = STARTER_ICONS[index];
                  const tone = STARTER_TONES[index];
                  const pickStarter = (edit: boolean) => {
                    captureUiEvent({ name: "project_starter_clicked", slot: index + 1 });
                    captureUiEvent({
                      name: "first_action",
                      surface: telemetrySurface,
                      action: "starter_click",
                    });
                    const stash = composers.stashOf(stashKey);
                    const composerEmpty = !stash.draft.trim() && stash.annotations.length === 0;
                    if (edit || !activeHarness?.agentReady || !composerEmpty) applyStarterPrompt(item.prompt);
                    else void send({ starter: item.prompt });
                  };
                  return (
                    <div key={index} className="relative min-w-0">
                      <button
                        type="button"
                        className={`flex h-full min-h-22 w-full min-w-0 cursor-pointer flex-col items-start justify-center gap-1.5 rounded-xl border bg-background py-4 ps-5 pe-11 text-start font-sans transition-colors duration-120 ease-standard hover:bg-surface ${tone.box}`}
                        onClick={() => pickStarter(false)}
                      >
                        <span className="flex items-center gap-2.5 text-base font-medium text-text">
                          <Icon size={16} className={tone.icon} />
                          {item.title}
                        </span>
                        <span className="w-full truncate text-sm text-subtext">{item.prompt}</span>
                      </button>
                      <Tooltip interactive content={m.chat_panel_starter_edit({ title: item.title })} className="absolute end-2.5 top-2.5">
                        <IconButton
                          size="small"
                          className="[&:hover:not(:disabled)]:bg-surface-bright"
                          aria-label={m.chat_panel_starter_edit({ title: item.title })}
                          onClick={() => pickStarter(true)}
                        >
                          <Pencil size={14} />
                        </IconButton>
                      </Tooltip>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        ) : (
          <div
            className="chat-thread flex-1 min-h-0 overflow-y-auto [overflow-anchor:none] [scrollbar-gutter:stable_both-edges]"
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
                <div ref={statusLineRef} className="text-base pt-0.5 px-1 pb-2">
                  <span className="tool-running-shimmer">{statusLine}</span>
                </div>
              )}
              {/* Below everything the turn shows until its agent reads them; each then moves to where it did. */}
              {pendingSent.length > 0 && (
                <div className="msg-steer-pending flex flex-col gap-4">
                  {pendingSent.map((item) => item.orx ? (
                    <ChatLinksContext key={item.id} value={chatLinks}>
                      <AgentMessageCard
                        part={{ id: item.id, type: "steer", text: item.text, orx: item.orx }}
                        runExperimentName={runExperimentName}
                        onOpenFile={openFileInSession}
                        onOpenRun={onOpenRun}
                      />
                    </ChatLinksContext>
                  ) : (
                    <SteerUserBubble
                      key={item.id}
                      text={item.text}
                      images={item.images}
                      annotations={item.annotations?.map((text, idx) => ({ id: `${item.id}-ann-${idx}`, text }))}
                      className="ms-auto w-fit max-w-[88%]"
                      bubbleClassName={USER_MESSAGE_BUBBLE_CLASS_NAME}
                    />
                  ))}
                  {unreadSteers.length > 0 || !sentBehindCompaction ? (
                    <span role="status" className="tool-running-shimmer -mt-3 ms-auto px-1 text-xs">{m.chat_steering()}</span>
                  ) : (
                    <div className="-mt-3 ms-auto flex items-center gap-2 px-1 text-xs">
                      <span role="status" className="tool-running-shimmer">{m.chat_sends_after_compacting()}</span>
                      <button
                        onClick={() => cancelQueued(sentBehindCompaction.id)}
                        aria-label={m.a11y_remove_queued_message({ text: sentBehindCompaction.text })}
                        className="p-0 border-0 text-muted bg-transparent cursor-pointer [&:hover]:text-text"
                      >
                        {m.chat_panel_remove()}
                      </button>
                    </div>
                  )}
                </div>
              )}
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
          {parked.length > 0 && (
            <div className="composer-queued flex flex-col gap-1 mb-2.5">
              {parked.map((q, index) => {
                const canStartPaused = paused && !usageLimit && !limitTimerStopped && !(limitTurn && !usageLimit);
                const canSendNow = q.dispatchState === "queued" && ((canSteerTurn && q.canSteer === true) || canStartPaused);
                const editing = editingQueued?.sessionId === activeId && editingQueued.id === q.id ? editingQueued : null;
                return (
                <div
                  key={q.id}
                  className="queued-chip flex flex-wrap items-center gap-x-2 gap-y-1 py-1.5 px-2.5 text-sm text-subtext bg-background border border-border rounded-sm"
                  title={q.error ? `${q.text}\n\n${q.error}` : q.text}
                >
                  {q.dispatchState === "blocked"
                    ? <TriangleAlert size={14} className="shrink-0 text-accent-amber" />
                    : <Clock size={14} className="shrink-0 text-muted" />}
                  {editing ? (
                    <>
                      <textarea
                        dir="auto"
                        autoFocus
                        rows={1}
                        aria-label={m.chat_edit_queued_message()}
                        value={editing.text}
                        onFocus={(event) => event.currentTarget.setSelectionRange(event.currentTarget.value.length, event.currentTarget.value.length)}
                        onChange={(event) => setEditingQueued({ ...editing, text: event.target.value })}
                        onBlur={commitQueuedEdit}
                        onKeyDown={(event) => {
                          if (event.key === "Enter" && !event.shiftKey && !isImeKey(event.nativeEvent)) {
                            event.preventDefault();
                            event.currentTarget.blur();
                          }
                        }}
                        className="min-w-0 flex-1 resize-none field-sizing-content max-h-40 rounded-sm border border-focus-border bg-background px-1.5 py-0.5 text-sm text-text outline-none"
                      />
                      <EscapeScope onEscape={() => setEditingQueued(null)} />
                    </>
                  ) : (
                    <span className="flex-1 overflow-hidden text-ellipsis whitespace-nowrap text-text">
                      {q.text}
                    </span>
                  )}
                  {q.dispatchState !== "blocked" && !canSendNow && !editing && (
                    <span className="shrink-0 text-sm text-muted">
                      {q.dispatchState === "retrying" ? queuedRetryLabel(q.nextRetryAt, queueClock)
                        : limitTimerStopped || (limitTurn && !usageLimit) ? m.chat_queued_waiting()
                        : usageLimit ? m.chat_queued_sends_at({ time: fmtClock(usageLimit.resetAt) })
                        : m.chat_queued()}
                    </span>
                  )}
                  {q.dispatchState === "blocked" ? (
                    <>
                      <button
                        onClick={() => retryQueued(q.id)}
                        aria-label={m.a11y_retry_queued_message({ text: q.text })}
                        className="shrink-0 px-1.5 py-0.5 border border-border rounded-sm text-sm text-text bg-background cursor-pointer [&:hover]:border-border-hover-strong"
                      >
                        {m.app_retry()}
                      </button>
                      <button
                        onClick={() => cancelQueued(q.id)}
                        aria-label={m.a11y_remove_queued_message({ text: q.text })}
                        className="shrink-0 px-1.5 py-0.5 border-0 text-sm text-muted bg-transparent cursor-pointer [&:hover]:text-text"
                      >
                        {m.chat_panel_remove()}
                      </button>
                      {index === firstBlockedQueueIndex && index < parked.length - 1 && (
                        <span className="basis-full ps-5 text-sm text-muted">
                          {m.chat_panel_later_queued_messages_will_wait_until_this_is()}
                        </span>
                      )}
                    </>
                  ) : (
                    editing ? null : <>
                      {activeId && q.dispatchState === "queued" && q.canEdit === true && (
                        <Tooltip interactive content={m.chat_edit_queued_message()}>
                          <button
                            type="button"
                            aria-label={m.a11y_edit_queued_message({ text: autoDir(q.text) })}
                            onClick={() => setEditingQueued({ sessionId: activeId, id: q.id, original: q.text, text: q.text })}
                            className="shrink-0 inline-flex items-center justify-center w-4 h-4 p-0 border-0 rounded-full text-muted bg-transparent cursor-pointer [&:hover]:text-text"
                          >
                            <Pencil size={12} />
                          </button>
                        </Tooltip>
                      )}
                      {canSendNow && (
                        <Button
                          type="button"
                          size="compact"
                          onClick={() => sendQueuedNow(q.id)}
                          aria-label={m.a11y_send_queued_now({ text: autoDir(q.text) })}
                        >
                          {m.chat_queued_send_now()}
                        </Button>
                      )}
                      <button
                        title={m.chat_panel_remove_queued_message()}
                        aria-label={m.chat_panel_remove_queued_message()}
                        onClick={() => cancelQueued(q.id)}
                        className="shrink-0 inline-flex items-center justify-center w-4 h-4 p-0 border-0 rounded-full text-muted cursor-pointer [&:hover]:bg-text [&:hover]:text-background"
                      >
                        <X size={12} />
                      </button>
                    </>
                  )}
                </div>
                );
              })}
            </div>
          )}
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
          <ComposerDemoHint
            composers={composers}
            projectId={projectId}
            stashKey={stashKey}
            demoHintId={demoHintId}
            dismissed={demoHintDismissed}
            onDismiss={() => {
              setDemoHintDismissed(true);
              composerRef.current?.focus();
            }}
          />
          {!embedded && !activeId && !launching && onImportProject && (() => {
            const currentMachineId = runtime.kind === "ssh" ? runtime.session.id : "local";
            const pickerGroup = (host: string | null, session: RemoteSessionInfo | null): MachineProjectGroup => {
              const key = host ?? "local";
              const id = session?.id ?? (host === null ? key : `host:${host}`);
              const index = pickerMachines.findIndex((machine) => machine.id === id);
              return {
                id,
                key,
                label: machineSelection.machineName(key),
                workspace: pickerMachines[index]?.workspace ?? null,
                session,
                connected: (host === null || (session !== null && usable(session.status))) && index >= 0,
                projects: pickerProjects[index]?.data ?? EMPTY_PROJECTS,
                activity: pickerActivity[index]?.data ?? [],
              };
            };
            const machineGroups = pickerMachines.length > 0 ? [
              pickerGroup(null, null),
              ...machineSelection.savedHosts.map((saved) =>
                pickerGroup(saved.host, machineSelection.sessions.find((entry) => entry.host === saved.host) ?? null)),
            ] : undefined;
            return (
              <ComposerProjectPicker
                projects={sidebarProjects}
                activity={projectActivity}
                projectId={projectId}
                projectName={projectName}
                draftName={newProject ?? undefined}
                onDraftNameChange={setNewProject}
                machineGroups={machineGroups}
                currentMachineId={currentMachineId}
                onNewProject={startNewProject}
                onImport={() => onImportProject(composers.stashOf(stashKey).draft)}
                onOpenSettings={(project) => showOn(currentMachineId, projectSettingsLocation(project.id))}
                onOpenMachineProjectSettings={(machineId, project) => showOn(machineId, projectSettingsLocation(project.id))}
                onSelect={startChatIn}
                onSelectMachineProject={(machineId, id) => {
                  pickerMachines.find((machine) => machine.id === machineId)?.workspace.events.requestNewChat(id);
                  showOn(machineId, taskLocation(id, null));
                }}
                onConnectMachine={async (host) => {
                  const session = machineSelection.sessions.find((entry) => entry.host === host) ?? null;
                  const shown = machineStatus(session).action ? session : await machineSelection.connectBackground(host);
                  if (machineStatus(shown).action) showRemoteHostDialog(workspace.dialogs, { shown });
                }}
                onSelectMachineForNewProject={(group) => {
                  if (group.id === currentMachineId) return;
                  if (group.connected && group.workspace) {
                    const target = group.workspace;
                    void mutCreateScratchProject.runAsHeadlessPromise(target, {}).then((created) => {
                      target.events.requestNewChat(created.id, true);
                      showOn(group.id, taskLocation(created.id, null));
                    }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
                  } else {
                    showRemoteHostDialog(workspace.dialogs, {
                      shown: group.session,
                      initialHost: group.key,
                      onConnected: (session, remoteWorkspace) => {
                        void mutCreateScratchProject.runAsHeadlessPromise(remoteWorkspace, {}).then((created) => {
                          remoteWorkspace.events.requestNewChat(created.id, true);
                          showOn(session.id, taskLocation(created.id, null));
                        }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
                      },
                    });
                  }
                }}
              />
            );
          })()}
          <RemoteConnectionStrip />
          {limitName && (
            <LimitBanner
              agent={autoDir(limitName)}
              resetAt={usageLimit?.resetAt ?? null}
              sessionId={activeId ?? undefined}
              stopped={limitTimerStopped && (!limitTurn || !!usageLimit)}
              queued={queued.length}
              plan={usageLimit?.model ? undefined : usage?.plans?.find(accountOf)}
              retry={limitRetry && {
                run: () => void recoverFailedTurn(limitRetry.turnId, limitRetry.action),
                busy: busy || recoveringTurnId !== null,
                recovering: recoveringTurnId === limitRetry.turnId,
              }}
              clear={!limitRetry && usageLimit ? {
                run: () => clearLimit.runWithOptions(workspace, usageLimit, {
                  onError: (error) => setSettingsError(m.chat_recover_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
                }),
                busy: clearLimit.isPending || agentSwitch.isPending,
              } : undefined}
            />
          )}
          {dockedSwarmProposal && (
            <SwarmProposalDock
              key={dockedSwarmProposal.partId}
              proposalKey={dockedSwarmProposal.key}
              proposal={dockedSwarmProposal.proposal}
              projectId={projectId}
              sourceSessionId={activeId}
              onOpenAgentSettings={() => onSelectMainView("agents")}
              onCancel={() => {
                for (const pending of pendingSwarmProposals) {
                  void respond({ promptId: pending.id, approve: false });
                }
              }}
              onLaunch={onLaunchSwarm ? (req) => {
                const promptIds = pendingSwarmProposals.map((pending) => pending.id);
                const approvedId = dockedSwarmProposal.partId;
                onLaunchSwarm({
                  ...req,
                  onCreated: () => {
                    for (const promptId of promptIds) {
                      void respond({ promptId, approve: promptId === approvedId });
                    }
                  },
                });
              } : undefined}
              onStarted={async (detail) => {
                for (const pending of pendingSwarmProposals) {
                  await respond({ promptId: pending.id, approve: pending.id === dockedSwarmProposal.partId });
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
          {pendingEnv && <EnvRequestDock key={pendingEnv.id} part={pendingEnv} projectId={projectId} onRespond={respond} />}
          {composerTop}
          <ChatComposer
            projectId={projectId}
            activeId={activeId}
            stashKey={stashKey}
            embedded={embedded}
            composerRef={composerRef}
            resetSkillMenuRef={resetSkillMenuRef}
            edit={edit}
            newProject={newProject}
            composerPrefill={composerPrefill}
            demoHintId={demoHintId}
            demoHintDismissed={demoHintDismissed}
            connection={connection}
            contentInert={contentInert}
            contentLoading={contentLoading}
            contentError={contentError}
            historyLoading={historyLoading}
            searchRegion={searchRegion}
            draggingFiles={draggingFiles}
            attachError={attachError}
            imageRefusedFor={imageRefusedFor}
            settingsError={settingsError}
            onAddFiles={addFiles}
            onAddDropped={addDropped}
            onComposerPaste={onComposerPaste}
            activeHarness={activeHarness}
            nativeSession={nativeSession}
            openSession={openSession}
            activeSession={activeSession}
            sessions={sessions}
            chatInfo={chatInfo}
            commands={commands}
            composerSelection={composerSelection}
            reasoning={reasoning}
            acpOptions={acpOptions}
            opts={opts}
            opencodeReviewModel={uiState?.opencodeReviewModel}
            agentName={agentName}
            composerSignIn={composerSignIn}
            noImageInputError={noImageInputError}
            canRun={canRun}
            busy={busy}
            paused={paused}
            resuming={resuming}
            switchingAgent={switchingAgent}
            recoveringTurnId={recoveringTurnId}
            billedPerToken={billedPerToken}
            researching={researching}
            lockAgentSettings={lockAgentSettings}
            hidePermissions={hidePermissions}
            confirmStop={confirmStop}
            modelPickerRequest={modelPickerRequest}
            runtime={runtime}
            planActive={planActive}
            sessionGoal={sessionGoal}
            cacheCold={cacheCold}
            fullContext={fullContext}
            onToggleFullContext={() => setFullContextSessionId(fullContext ? null : activeId)}
            onSelectModel={selectModel}
            onSelectPermission={setPermissionMode}
            onSelectReasoning={setReasoningLevel}
            onSelectMainView={onSelectMainView}
            onCompactSession={() => void compactSession()}
            onExitPlanMode={() => void exitPlanMode()}
            onSetGoal={(argument) => void setGoal(argument)}
            onRunComposerCommand={runComposerCommand}
            onSend={(options) => void send(options)}
            onRunShell={() => void runShell()}
            onStop={stop}
            onResume={() => void resume()}
            onStopNotifyingParent={stopNotifyingParent}
            onRunSetup={onRunSetup}
            setupPath={setupPath}
            hasPriorUserMessage={hasPriorUserMessage}
            dockedSwarmProposal={Boolean(dockedSwarmProposal)}
            questions={questions}
            askingNative={askingNative}
            askingSwarm={askingSwarm}
            asking={asking}
            activeSwarmPart={activeSwarmPart}
            activeSwarmQuestion={activeSwarmQuestion}
            activeSwarmQuestionIndex={activeSwarmQuestionIndex}
            activeSwarmDraftKey={activeSwarmDraftKey}
            openSwarmQuestionsCount={openSwarmQuestions.length}
            swarmMemberById={swarmMemberById}
            swarmQuestionBusy={swarmQuestionBusy}
            swarmQuestionsPaused={swarmQuestionsPaused}
            focusedPartId={focusedMessage?.partId}
            onInspectSwarmMember={swarmQuestions?.onInspectMember}
            onPickSwarmOption={pickSwarmOption}
            onSubmitSwarmAnswer={(answers, note) => void submitSwarmAnswer(answers, note)}
            onAskDirectorFromSwarmQuestion={() => void askDirectorFromSwarmQuestion()}
            composerLeading={composerLeading}
            litSources={litSources}
            sourcesLabel={sourcesLabel}
          />
        </div>
      </section>
      <EscapeScope enabled={activeSwarmQuestion !== null && Boolean(swarmQuestions?.onHide)} onEscape={() => swarmQuestions?.onHide?.()} />
    </>
  );
}

function ComposerDemoHint({
  composers,
  projectId,
  stashKey,
  demoHintId,
  dismissed,
  onDismiss,
}: {
  composers: ComposerState;
  projectId: string;
  stashKey: string;
  demoHintId: string;
  dismissed: boolean;
  onDismiss: () => void;
}) {
  const matchesDemoPrompt = useSyncExternalStore(
    composers.subscribe,
    () => projectId === DEMO_PROJECT_ID && composers.stashOf(stashKey).draft === DEMO_RUN_EXPERIMENT_PROMPT,
  );
  if (!matchesDemoPrompt || dismissed) return null;
  return (
    <div
      id={demoHintId}
      role="note"
      className={`composer-demo-hint ${COMPOSER_HINT_CLASS}`}
    >
      <span className="flex-1" dir="auto">
        <FlaskConical size={16} className="inline-block align-text-bottom me-2 text-subtext" />
        {m.chat_panel_demo_hint_body()}
      </span>
      <Tooltip interactive content={m.chat_panel_dismiss_demo_hint()}>
        <IconButton
          size="small"
          aria-label={m.chat_panel_dismiss_demo_hint()}
          onClick={onDismiss}
        >
          <X size={14} />
        </IconButton>
      </Tooltip>
    </div>
  );
}

function ChatComposer({
  projectId,
  activeId,
  stashKey,
  embedded,
  composerRef,
  resetSkillMenuRef,
  edit,
  newProject,
  composerPrefill,
  demoHintId,
  demoHintDismissed,
  connection,
  contentInert,
  contentLoading,
  contentError,
  historyLoading,
  searchRegion,
  draggingFiles,
  attachError,
  imageRefusedFor,
  settingsError,
  onAddFiles,
  onAddDropped,
  onComposerPaste,
  activeHarness,
  nativeSession,
  openSession,
  activeSession,
  sessions,
  chatInfo,
  commands,
  composerSelection,
  reasoning,
  acpOptions,
  opts,
  opencodeReviewModel,
  agentName,
  composerSignIn,
  noImageInputError,
  canRun,
  busy,
  paused,
  resuming,
  switchingAgent,
  recoveringTurnId,
  billedPerToken,
  researching,
  lockAgentSettings,
  hidePermissions,
  confirmStop,
  modelPickerRequest,
  runtime,
  planActive,
  sessionGoal,
  cacheCold,
  fullContext,
  onToggleFullContext,
  onSelectModel,
  onSelectPermission,
  onSelectReasoning,
  onSelectMainView,
  onCompactSession,
  onExitPlanMode,
  onSetGoal,
  onRunComposerCommand,
  onSend,
  onRunShell,
  onStop,
  onResume,
  onStopNotifyingParent,
  onRunSetup,
  setupPath,
  hasPriorUserMessage,
  dockedSwarmProposal,
  questions,
  askingNative,
  askingSwarm,
  asking,
  activeSwarmPart,
  activeSwarmQuestion,
  activeSwarmQuestionIndex,
  activeSwarmDraftKey,
  openSwarmQuestionsCount,
  swarmMemberById,
  swarmQuestionBusy,
  swarmQuestionsPaused,
  focusedPartId,
  onInspectSwarmMember,
  onPickSwarmOption,
  onSubmitSwarmAnswer,
  onAskDirectorFromSwarmQuestion,
  composerLeading,
  litSources,
  sourcesLabel,
}: {
  projectId: string;
  activeId: string | null;
  stashKey: string;
  embedded: boolean;
  composerRef: RefObject<ComposerEditorHandle | null>;
  resetSkillMenuRef: RefObject<() => void>;
  edit: (change: Partial<ComposerStash>) => void;
  newProject: string | null;
  composerPrefill: string | null;
  demoHintId: string;
  demoHintDismissed: boolean;
  connection: ReturnType<typeof useRemoteConnection>;
  contentInert: boolean;
  contentLoading: boolean;
  contentError: string | null;
  historyLoading: boolean;
  searchRegion: ReturnType<typeof commandRegion>;
  draggingFiles: boolean;
  attachError: string | null;
  imageRefusedFor: string | null;
  settingsError: string | null;
  onAddFiles: (files: File[]) => void;
  onAddDropped: (transfer: DataTransfer) => void;
  onComposerPaste: (e: ClipboardEvent) => void;
  activeHarness: ReturnType<typeof sessionAcpHarness>;
  nativeSession: ChatSession | null | undefined;
  openSession: ChatSession | undefined;
  activeSession: ChatSession | undefined;
  sessions: ChatSession[];
  chatInfo?: ChatLinks["chat"];
  commands: SkillInfo[];
  composerSelection: ModelSelection | null;
  reasoning: ReturnType<typeof reasoningFor>;
  acpOptions: ReturnType<typeof nativeOptions>;
  opts: NonNullable<ReturnType<typeof sessionAcpHarness>>["options"] | undefined;
  opencodeReviewModel?: string | null;
  agentName: string | undefined;
  composerSignIn: (() => void) | undefined;
  noImageInputError: string | null;
  canRun: boolean;
  busy: boolean;
  paused: boolean;
  resuming: boolean;
  switchingAgent: boolean;
  recoveringTurnId: string | null;
  billedPerToken: boolean;
  researching: boolean;
  lockAgentSettings: boolean;
  hidePermissions: boolean;
  confirmStop: boolean;
  modelPickerRequest: number;
  runtime: RuntimeInfo;
  planActive: boolean;
  sessionGoal: string;
  cacheCold: boolean;
  fullContext: boolean;
  onToggleFullContext: () => void;
  onSelectModel: (next: Partial<ModelSelection>) => void;
  onSelectPermission: (id: string) => void;
  onSelectReasoning: (id: string) => void;
  onSelectMainView: (view: "chat" | SettingsTab) => void;
  onCompactSession: () => void;
  onExitPlanMode: () => void;
  onSetGoal: (argument: string) => void;
  onRunComposerCommand: (name: ComposerCommandName, argument?: string) => boolean;
  onSend: (options?: { queue?: boolean }) => void;
  onRunShell: () => void;
  onStop: () => void;
  onResume: () => void;
  onStopNotifyingParent: (session: ChatSession) => void;
  onRunSetup?: (command: string, path: string) => void;
  setupPath: (command: string) => string | undefined;
  hasPriorUserMessage: boolean;
  dockedSwarmProposal: boolean;
  questions: ReturnType<typeof useQuestions>;
  askingNative: boolean;
  askingSwarm: boolean;
  asking: boolean;
  activeSwarmPart: ChatPart | null;
  activeSwarmQuestion: SwarmQuestion | null;
  activeSwarmQuestionIndex: number;
  activeSwarmDraftKey: string | null;
  openSwarmQuestionsCount: number;
  swarmMemberById: Map<string, SwarmMember>;
  swarmQuestionBusy: boolean;
  swarmQuestionsPaused: boolean;
  focusedPartId?: string;
  onInspectSwarmMember?: (member: SwarmMember) => void;
  onPickSwarmOption: (label: string) => void;
  onSubmitSwarmAnswer: (answers: string[], note: string) => void;
  onAskDirectorFromSwarmQuestion: () => void;
  composerLeading?: React.ReactNode;
  litSources: ReturnType<typeof useChatLitSources>;
  sourcesLabel: string;
}) {
  const workspace = useWorkspace();
  const { composers } = workspace;
  const { showConfirmDialog } = workspace.dialogs;
  const { getCodeTreeQuery, citedMessageQuery } = workspace.queries;
  const { owner } = useMachines();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const dataSources = usePopover();

  const { draft, attachments, annotations, missing, goal: goalArmed } = useSyncExternalStore(
    composers.subscribe,
    () => composers.stashOf(stashKey),
  );
  const activeSwarmDraft = useSyncExternalStore(
    composers.subscribe,
    () => composers.stashOf(activeSwarmDraftKey ?? ""),
  );

  useAnnotationHighlights(annotations, embedded ? SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME : CHAT_ANNOTATION_HIGHLIGHT_NAME);

  const [skillIdx, setSkillIdx] = useState(0);
  const [mentionIdx, setMentionIdx] = useState(0);
  const [skillMenuDismissed, setSkillMenuDismissed] = useState(false);
  const [composerCursor, setComposerCursor] = useState(0);
  resetSkillMenuRef.current = () => setSkillMenuDismissed(false);

  useEffect(() => {
    if (!composerPrefill) return undefined;
    if (!composers.stashOf(stashKey).draft) composers.edit(stashKey, { draft: composerPrefill });
    setSkillMenuDismissed(false);
    setComposerCursor(composerPrefill.length);
    return () => {
      if (composers.stashOf(stashKey).draft === composerPrefill) composers.edit(stashKey, { draft: "" });
    };
  }, [composers, stashKey, composerPrefill]);

  const cited = citedAttachments(draft, attachments, composers.uploads.get);
  const shellCommand = bashCommand(draft);
  const bashMode = shellCommand !== null;
  const slashContext = slashCommandContext(draft, composerCursor);
  const slashToken = slashContext?.query ?? null;
  const completions =
    slashToken === null
      ? []
      : commands.filter((command) => commandMatchesQuery(command, slashToken));
  const typingCommand =
    !bashMode &&
    slashToken !== null &&
    slashContext?.end === composerCursor &&
    completions.length > 0;
  const skillMatches =
    typingCommand && !skillMenuDismissed ? completions : [];
  const skillMenuOpen = skillMatches.length > 0;
  const selectableSkillIndices = skillMatches.flatMap((skill, index) => skill.disabled ? [] : [index]);
  const activeSkillIdx = selectableSkillIndices.includes(skillIdx) ? skillIdx : selectableSkillIndices[0] ?? -1;
  useEffect(() => setSkillIdx(0), [slashToken]);

  const mentionContext = bashMode ? null : fileMentionContext(draft, composerCursor);
  const mentionQuery = mentionContext?.end === composerCursor ? mentionContext.query : null;
  const mentionTree = useQuery({
    ...getCodeTreeQuery(projectId, activeId ? { sessionId: activeId } : {}),
    enabled: mentionQuery !== null || /(^|\s)@\S/.test(draft),
  });
  const mentionEntries = mentionTree.data?.entries;
  const mentionPool = useMemo(() => mentionCandidates(mentionEntries ?? []), [mentionEntries]);
  const libraryUserId = owner.queries.useOpenResearchAccount().data?.user?.id;
  const searchesBeyondFiles = mentionQuery !== null && !mentionQuery.includes("/");
  const paperSearch = useDebouncedValue(mentionQuery ?? "", 200);
  const mentionPapers = useQuery({
    queryKey: owner.workspaceKey("mentionPapers", libraryUserId, paperSearch),
    queryFn: ({ signal }) => owner.api.getAlphaXivPapers(null, null, paperSearch || undefined, signal),
    enabled: Boolean(libraryUserId) && searchesBeyondFiles,
    staleTime: 60_000,
    retry: false,
  }, owner.queryClient);
  const mentionMatches = useMemo((): MentionMatch[] => {
    if (mentionQuery === null || skillMenuDismissed) return [];
    const files = matchFileMentions(mentionPool, mentionQuery).map((match) => ({ kind: "file" as const, ...match }));
    if (!searchesBeyondFiles) return files;

    const needle = mentionQuery.toLowerCase();
    const papers = (mentionPapers.data?.papers ?? [])
      .slice(0, 3)
      .map((paper) => ({ kind: "paper" as const, paper }));
    const chats = sessions
      .filter((session) => session.id !== activeId && !session.archived)
      .map((session) => ({
        kind: "chat" as const,
        id: session.id,
        title: chatInfo?.(session.id)?.title ?? session.title ?? m.chat_untitled(),
        harness: session.harness,
      }))
      .filter((chat) => chat.title.toLowerCase().includes(needle))
      .slice(0, 3);
    return [...files.slice(0, papers.length + chats.length > 0 ? 4 : undefined), ...papers, ...chats];
  }, [mentionPool, mentionQuery, skillMenuDismissed, searchesBeyondFiles, mentionPapers.data, sessions, activeId, chatInfo]);
  const mentionMenuOpen = mentionMatches.length > 0;
  const mentionPaths = useMemo(() => new Set(mentionPool.map((candidate) => candidate.path)), [mentionPool]);
  const activeMentionIdx = Math.min(mentionIdx, Math.max(0, mentionMatches.length - 1));
  useEffect(() => setMentionIdx(0), [mentionQuery]);

  const selectedModel = activeHarness?.models.find((model) => model.id === composerSelection?.model);
  const composerEmpty = !bashMode && !draft.trim() && attachments.length === 0 && annotations.length === 0;
  const imageInputBlocked =
    !!noImageInputError && cited.attachments.some((a) => isPictureType(a.mediaType));
  const imageRefused = !!selectedModel && imageRefusedFor === selectedModel.id;
  const imageInputError = imageInputBlocked || imageRefused ? noImageInputError : null;

  const hasSwarmSkill = /(^|\s)\/swarm(?=\s|$)/i.test(draft);
  const hasLitReviewSkill = /(^|\s)\/lit-review(?=\s|$)/i.test(draft);
  const bareLitReview = /^\s*\/lit-review\s*$/i.test(draft);
  const steeringDelegate = Boolean(activeSession?.delegate?.notifies) && (draft.trim() !== "" || hasPriorUserMessage);
  const demoHintVisible = projectId === DEMO_PROJECT_ID && draft === DEMO_RUN_EXPERIMENT_PROMPT && !demoHintDismissed;
  const composerKey = questions.key ?? activeSwarmDraftKey ?? stashKey;
  const composerText = askingNative ? questions.answer.draft : askingSwarm ? activeSwarmDraft.draft : draft;
  const autoCompactOffered = cacheCold && !busy && !asking && !bashMode && !!activeHarness?.supportsCompaction;

  const knownCommand = useCallback((name: string) => {
    if (bashMode) return false;
    const resolved = resolveComposerCommand(name);
    const command = commands.find((candidate) => candidate.name === canonicalSkillName(resolved ?? name));
    if (command?.source !== "command") return !!command;
    if (resolved && takesArgument(resolved)) {
      return resolved === "plan" || draft.trim().toLowerCase().startsWith(`/${name}`);
    }
    return draft.trim().toLowerCase() === `/${name}`;
  }, [bashMode, commands, draft]);

  const draftRefs = useMemo(
    () => [...new Set(Array.from(draft.matchAll(CITED_ID), ([cited]) => cited).filter((cited) => cited.startsWith("msg_")))],
    [draft],
  );
  const combineCited = useCallback(
    (results: { data?: CitedMessage }[]) => new Map(results.flatMap((result, i) => (result.data ? [[draftRefs[i], result.data] as const] : []))),
    [draftRefs],
  );
  const citedInDraft = useQueries({ queries: draftRefs.map(citedMessageQuery), combine: combineCited });

  const chipSource = useMemo<ChipSource>(() => ({
    isCommand: knownCommand,
    message: (ref) => citedInDraft.get(ref),
    chat: (id) => chatInfo?.(id),
    skill: (name) => commands.find((command) => command.name === canonicalSkillName(name) && command.source !== "command"),
    isPath: (path) => !bashMode && mentionPaths.has(path),
    attachment: (id) => attachments.find((attachment) => attachment.id === id) ?? composers.uploads.get(id),
    uploads: composers.uploads,
  }), [knownCommand, commands, bashMode, mentionPaths, attachments, citedInDraft, chatInfo, composers.uploads]);

  function activateComposerCommand(name: ComposerCommandName, text: string, context: SlashCommandContext) {
    const next = removeSlashCommand(text, context);
    edit({ draft: next.text });
    setSkillMenuDismissed(true);
    if (onRunComposerCommand(name)) return;
    composerRef.current?.setText(next.text, next.cursor);
  }

  function pickSkill(skill: SkillInfo) {
    if (!slashContext || skill.disabled) return;
    if (
      skill.source === "command" && isComposerCommand(skill.name)
    ) {
      activateComposerCommand(skill.name, draft, slashContext);
      return;
    }
    const next = insertSlashCommand(draft, slashContext, skill.name.replace(/@u$/, "^").replace(/@p$/, "~"));
    composerRef.current?.setText(next.text, next.cursor);
  }

  function pickMention(match: MentionMatch) {
    if (!mentionContext) return;
    const next = match.kind === "file"
      ? insertFileMention(draft, mentionContext, match)
      : insertMentionToken(draft, mentionContext, match.kind === "paper" ? paperToken(match.paper) : match.id);
    composerRef.current?.setText(next.text, next.cursor);
  }

  function exitBashMode() {
    const next = withoutBashPrefix(draft);
    composerRef.current?.setText(next, next.length);
  }

  return (
    <>
          <div inert={connection !== null} className={`composer-frame flex flex-col min-h-0 rounded-xl bg-surface${connection ? " opacity-60" : ""}`} data-onboarding="composer">
            <div className={`composer-box relative flex flex-col min-h-0 rounded-xl border ${bashMode && !asking ? "border-accent-amber" : "border-border"} bg-background shadow-control-subtle`}>
              {draggingFiles && !asking && (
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
              {skillMenuOpen && !asking && (
                <SkillMenu
                  skills={skillMatches}
                  activeIndex={activeSkillIdx}
                  onPick={pickSkill}
                  onHover={setSkillIdx}
                />
              )}
              {mentionMenuOpen && !asking && (
                <MentionMenu
                  matches={mentionMatches}
                  activeIndex={activeMentionIdx}
                  onPick={pickMention}
                  onHover={setMentionIdx}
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
              {(imageInputError ?? attachError) && (
                <div className="composer-attach-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {imageInputError ?? attachError}
                </div>
              )}
              {missing.length > 0 && !asking && (
                <div className="flex items-center gap-2 pt-1.5 ps-3 pe-1.5 text-sm text-accent-red">
                  <span role="alert" className="min-w-0 flex-1 wrap-anywhere">
                    {m.chat_attach_again({ names: new Intl.ListFormat(getLocale()).format(missing.map(ltr)) })}
                  </span>
                  <Tooltip interactive content={m.chat_panel_dismiss_demo_hint()}>
                    <IconButton
                      size="small"
                      aria-label={m.chat_panel_dismiss_demo_hint()}
                      onClick={() => {
                        edit({ missing: [] });
                        composerRef.current?.focus();
                      }}
                    >
                      <X size={14} />
                    </IconButton>
                  </Tooltip>
                </div>
              )}
              {settingsError && (
                <div className="composer-settings-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {settingsError}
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
                  hotkeys={!contentInert && !contentLoading && !contentError && !historyLoading && connection === null
                    && (embedded ? searchRegion === "right" : searchRegion !== "right")}
                  searchTarget={focusedPartId === questions.part.id}
                  onPick={questions.pick}
                />
              ) : activeSwarmPart && activeSwarmQuestion && (() => {
                const askerMember = activeSwarmQuestion.askerMemberId
                  ? swarmMemberById.get(activeSwarmQuestion.askerMemberId)
                  : undefined;
                const subscriberCount = activeSwarmQuestion.subscriberMemberIds?.length ?? 0;
                const showTitleInHeader = activeSwarmQuestion.body.trim() !== activeSwarmQuestion.title.trim();
                const swarmHeader = (
                  <>
                    {askerMember && (
                      <button
                        type="button"
                        onClick={() => onInspectSwarmMember?.(askerMember)}
                        className="inline-flex shrink-0 cursor-pointer items-center gap-1 font-medium hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                      >
                        <AgentShapeMark shape={asAgentShape(askerMember.shape)} size={11} className={memberToneClasses(askerMember.tone).toneClass} />
                        <span className={memberToneClasses(askerMember.tone).toneClass}>@{autoDir(askerMember.name)}</span>
                      </button>
                    )}
                    {subscriberCount > 0 && (
                      <span className="shrink-0 text-xs text-muted">
                        {pluralMessage(subscriberCount, m.swarm_question_subscribers_one, m.swarm_question_subscribers_other)({ count: subscriberCount })}
                      </span>
                    )}
                    {askerMember && (
                      <span aria-hidden="true" className="text-muted">·</span>
                    )}
                    <span className="shrink-0 font-mono text-xs text-muted">{ltr(activeSwarmQuestion.id)}</span>
                    {showTitleInHeader && (
                      <>
                        <span aria-hidden="true" className="text-muted">·</span>
                        <span className="min-w-0 truncate">{autoDir(activeSwarmQuestion.title)}</span>
                      </>
                    )}
                  </>
                );
                const footnoteLines = [
                  activeSwarmQuestion.directorNote?.trim() || null,
                  activeSwarmQuestion.fallbackAction?.trim()
                    ? `${m.swarm_question_meanwhile()} ${activeSwarmQuestion.fallbackAction.trim()}`
                    : null,
                  swarmQuestionsPaused ? m.swarm_question_paused_hint() : null,
                ].filter((line): line is string => Boolean(line));
                return (
                  <QuestionDock
                    key={activeSwarmPart.id}
                    part={activeSwarmPart}
                    index={activeSwarmQuestionIndex}
                    total={openSwarmQuestionsCount}
                    picked={activeSwarmDraft.picked}
                    disabled={swarmQuestionBusy || swarmQuestionsPaused}
                    hotkeys={!contentInert && !contentLoading && !contentError && !historyLoading && connection === null
                      && (embedded ? searchRegion === "right" : searchRegion !== "right")}
                    hotkeyScope="dock"
                    searchTarget={false}
                    header={swarmHeader}
                    footnote={footnoteLines.length > 0 ? footnoteLines.join("\n") : undefined}
                    onPick={onPickSwarmOption}
                  />
                );
              })()}
              {/* The answer lines up with the question's text above it. */}
              <div className={`composer-input flex min-w-0 items-end ${asking ? "relative [--composer-pad-x:1rem]" : ""}`}>
                <ComposerEditor
                  ref={composerRef}
                  value={composerText}
                  describedBy={demoHintVisible ? demoHintId : undefined}
                  placeholder={
                    askingNative
                      ? questions.answer.picked.length > 0
                        ? m.chat_question_add_note()
                        : questions.part?.prompt?.options?.length
                          ? m.chat_question_custom_response()
                          : m.chat_question_your_answer()
                      : askingSwarm
                        ? m.swarm_question_composer_placeholder()
                      : dockedSwarmProposal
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
                  readOnly={questions.busy || swarmQuestionBusy}
                  chipSource={chipSource}
                  projectId={projectId}
                  draftKey={composerKey}
                  resizeKey={embedded ? "orx:composer-height:side" : "orx:composer-height"}
                  onFiles={asking ? () => {} : onAddDropped}
                  onPaste={asking ? () => {} : onComposerPaste}
                  onChange={(v, cursor, typed) => {
                    if (asking) {
                      if (v !== composerText) composers.edit(composerKey, { draft: v });
                      return;
                    }
                    setComposerCursor(cursor);
                    if (v === draft) return;
                    const completedCommand =
                      typed && cursor > 0 && /\s/.test(v[cursor - 1]) && bashCommand(v) === null
                        ? slashCommandContext(v, cursor - 1)
                        : null;
                    const completedName = completedCommand && resolveComposerCommand(completedCommand.query);
                    const restOfDraft = completedCommand
                      ? (v.slice(0, completedCommand.start) + v.slice(completedCommand.end)).trim()
                      : "";
                    if (
                      completedCommand && completedName
                      && (completedName === "plan" || completedName === "goal" || (!takesArgument(completedName) && !restOfDraft))
                      && commands.some((command) => command.name === completedName)
                    ) {
                      activateComposerCommand(completedName, v, completedCommand);
                      return;
                    }
                    edit({ draft: v });
                    setSkillMenuDismissed(false);
                  }}
                  onKeyDown={(e) => {
                    if (asking) return;
                    if (skillMenuOpen) {
                      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                        e.preventDefault();
                        const delta = e.key === "ArrowDown" ? 1 : -1;
                        if (activeSkillIdx >= 0) {
                          const index = selectableSkillIndices.indexOf(activeSkillIdx);
                          setSkillIdx(selectableSkillIndices[(index + delta + selectableSkillIndices.length) % selectableSkillIndices.length]);
                        }
                        return;
                      }
                      if ((e.key === "Tab" || e.key === "Enter") && activeSkillIdx >= 0) {
                        e.preventDefault();
                        pickSkill(skillMatches[activeSkillIdx]);
                        return;
                      }
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        e.preventDefault();
                        setSkillMenuDismissed(true);
                        return;
                      }
                    }
                    if (mentionMenuOpen) {
                      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                        e.preventDefault();
                        const delta = e.key === "ArrowDown" ? 1 : -1;
                        setMentionIdx(
                          (activeMentionIdx + delta + mentionMatches.length) % mentionMatches.length,
                        );
                        return;
                      }
                      if (
                        e.key === "Tab"
                        || (mentionQuery !== "" && matchesKeyboardEvent(e, "Enter"))
                      ) {
                        e.preventDefault();
                        pickMention(mentionMatches[activeMentionIdx]);
                        return;
                      }
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        e.preventDefault();
                        setSkillMenuDismissed(true);
                        return;
                      }
                    }
                  }}
                  onSubmit={(e) => {
                    if (askingNative) questions.next();
                    else if (askingSwarm) onAskDirectorFromSwarmQuestion();
                    else if (bashMode) onRunShell();
                    else onSend({ queue: matchesKeyboardEvent(e, "Mod+Enter") });
                  }}
                />
                <div className="flex shrink-0 items-center gap-1 p-1.5">
                  <input
                    ref={fileInputRef}
                    type="file"
                    multiple
                    hidden
                    onChange={(e) => {
                      onAddFiles(Array.from(e.target.files ?? []));
                      e.target.value = ""; // let the same file be re-picked
                    }}
                  />
                  {autoCompactOffered && (
                    <Tooltip interactive content={fullContext ? m.chat_full_context_tooltip() : m.chat_auto_compact_tooltip()}>
                      <Button
                        type="button"
                        role="switch"
                        aria-checked={!fullContext}
                        variant={fullContext ? "default" : "warning"}
                        className="rounded-full"
                        onClick={onToggleFullContext}
                      >
                        <Minimize2 size={16} />
                        {fullContext ? m.chat_full_context() : m.chat_auto_compact()}
                      </Button>
                    </Tooltip>
                  )}
                  {!asking && (
                    <Tooltip interactive content={m.chat_panel_attach_files()}>
                      <IconButton
                        type="button"
                        className="composer-attach"
                        aria-label={m.chat_panel_attach_files()}
                        onClick={() => fileInputRef.current?.click()}
                      >
                        <Paperclip size={16} />
                      </IconButton>
                    </Tooltip>
                  )}
                  {askingNative ? (
                    <>
                      <Tooltip interactive content={m.chat_question_skip()}>
                        <IconButton type="button" variant="filled" aria-label={m.chat_question_skip()} disabled={questions.busy} onClick={questions.skip}>
                          <X size={16} />
                        </IconButton>
                      </Tooltip>
                      {/* Stays put on the first question: Skip must not slide under a second click. */}
                      {questions.total > 1 && (
                        <Tooltip interactive content={m.chat_question_back()}>
                          <IconButton type="button" variant="filled" aria-label={m.chat_question_back()} disabled={questions.busy || questions.index === 0} onClick={questions.back}>
                            <ChevronLeft size={16} className="rtl:rotate-180" />
                          </IconButton>
                        </Tooltip>
                      )}
                      <Button type="button" variant="primary" className="min-w-20" disabled={questions.busy || !questions.answered} onClick={questions.next}>
                        {questions.last ? m.chat_panel_submit() : m.chat_question_next()}
                      </Button>
                    </>
                  ) : askingSwarm ? (
                    <>
                      <Button
                        type="button"
                        variant="default"
                        className="px-2.5"
                        disabled={swarmQuestionBusy || swarmQuestionsPaused || (activeSwarmDraft.picked.length === 0 && activeSwarmDraft.draft.trim() === "")}
                        onClick={() => onSubmitSwarmAnswer(activeSwarmDraft.picked, activeSwarmDraft.draft)}
                      >
                        {m.swarm_question_submit_to_swarm()}
                      </Button>
                      <Button
                        type="button"
                        variant="primary"
                        className="px-2.5"
                        disabled={swarmQuestionBusy || activeSwarmDraft.draft.trim() === ""}
                        onClick={onAskDirectorFromSwarmQuestion}
                      >
                        {m.swarm_question_ask_director()}
                      </Button>
                    </>
                  ) : busy || (researching && composerEmpty) ? (
                    <Tooltip interactive content={m.chat_panel_stop()}>
                      <IconButton
                        className="send-btn"
                        variant="filled"
                        aria-label={m.chat_panel_stop()}
                        onClick={() => {
                          if (!busy) {
                            if (activeId) mutStopResearch.run(workspace, activeId);
                            return;
                          }
                          if (!confirmStop) {
                            onStop();
                            return;
                          }
                          const name = activeSession?.title?.trim() || "agent";
                          showConfirmDialog({
                            title: m.swarm_member_stop_confirm_title({ name: autoDir(name) }),
                            description: m.swarm_member_stop_confirm_description(),
                            confirmLabel: m.swarm_member_stop_confirm_action(),
                            destructive: true,
                            onCancel: "close",
                            onConfirm: () => onStop(),
                          });
                        }}
                      >
                        <Square size={14} className="fill-current text-subtext" />
                      </IconButton>
                    </Tooltip>
                  ) : paused && composerEmpty ? (
                    <Tooltip interactive content={m.chat_panel_resume()}>
                      <IconButton
                        className="send-btn"
                        variant="primary"
                        aria-label={m.chat_panel_resume()}
                        onClick={onResume}
                        disabled={switchingAgent || !canRun || resuming}
                      >
                        <Play size={16} className="fill-current" />
                      </IconButton>
                    </Tooltip>
                  ) : (
                    <Tooltip interactive content={bashMode ? m.chat_panel_run() : m.chat_panel_send()}>
                      <IconButton
                        className={`send-btn ${demoHintVisible && activeHarness?.agentReady ? "ring-2 ring-primary ring-offset-2 ring-offset-background" : ""}`}
                        variant="primary"
                        aria-label={bashMode ? m.chat_panel_run() : m.chat_panel_send()}
                        onClick={() => (bashMode ? onRunShell() : onSend())}
                        disabled={
                          bashMode
                            ? switchingAgent || !shellCommand || (!activeId && !activeHarness?.agentReady)
                            : switchingAgent || !canRun ||
                              ((!draft.trim() || bareLitReview) && annotations.length === 0)
                        }
                      >
                        <CornerDownLeft size={16} />
                      </IconButton>
                    </Tooltip>
                  )}
                </div>
              </div>
            </div>
            <div className="composer-actions @container flex min-w-0 items-center gap-1 px-1.5 py-1">
              {composerLeading && (
                <div className="inline-flex shrink-0 items-center pe-1 me-0.5 border-e border-border-variant">
                  {composerLeading}
                </div>
              )}
              <div className="option-picker relative inline-flex shrink-0" ref={dataSources.ref}>
                <Tooltip interactive content={sourcesLabel}>
                  <IconButton
                    type="button"
                    size="small"
                    className={`composer-bare ${BAR_BUTTON}`}
                    aria-label={sourcesLabel}
                    aria-haspopup="dialog"
                    aria-expanded={dataSources.open}
                    onClick={() => dataSources.setOpen((open) => !open)}
                  >
                    <span className="relative inline-flex">
                      <LibraryBig size={16} />
                      {litSources.sources?.differs && <span aria-hidden="true" className="absolute -end-1 -top-1 size-1.5 rounded-full bg-accent-blue" />}
                    </span>
                  </IconButton>
                </Tooltip>
                {dataSources.open && (
                  <div className="composer-sources-menu absolute bottom-[calc(100%_+_8px)] start-0 z-50 flex min-w-55 flex-col gap-1 rounded-lg border border-border bg-background p-2 shadow-dropdown">
                    <ChatLitSources {...litSources} />
                  </div>
                )}
              </div>
              <LibraryPicker
                className={`composer-bare ${BAR_BUTTON}`}
                onAdd={(papers) => window.requestAnimationFrame(() => {
                  composerRef.current?.focus();
                  composerRef.current?.insertToken(papers.map(paperToken).join(" "));
                })}
              />
              {!embedded && !activeId && (
                <>
                  <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />
                  <Tooltip interactive content={m.swarm_composer_button_tooltip()}>
                    <Button
                      type="button"
                      size="small"
                      variant="ghost"
                      active={hasSwarmSkill || dockedSwarmProposal}
                      aria-pressed={hasSwarmSkill || dockedSwarmProposal}
                      className={BAR_BUTTON}
                      onClick={() => {
                        if (hasSwarmSkill) {
                          const next = draft.replace(/(^|\s)\/swarm(?=\s|$)\s*/i, "$1").trimStart();
                          composerRef.current?.setText(next, next.length);
                        } else if (bareLitReview) {
                          composerRef.current?.setText("/swarm ", "/swarm ".length);
                        } else {
                          const trimmed = draft.trimStart();
                          const next = trimmed ? `/swarm ${trimmed}` : "/swarm ";
                          composerRef.current?.setText(next, trimmed ? next.length : "/swarm ".length);
                        }
                        composerRef.current?.focus();
                      }}
                    >
                      <SwarmIcon size={15} />
                      <span className="@max-2xl:sr-only">{m.swarm_mode_label()}</span>
                    </Button>
                  </Tooltip>
                  <Tooltip interactive content={m.lit_review_composer_button_tooltip()}>
                    <Button
                      type="button"
                      size="small"
                      variant="ghost"
                      active={hasLitReviewSkill}
                      aria-pressed={hasLitReviewSkill}
                      className={BAR_BUTTON}
                      onClick={() => {
                        if (hasLitReviewSkill) {
                          const next = draft.replace(/(^|\s)\/lit-review(?=\s|$)\s*/i, "$1").trimStart();
                          composerRef.current?.setText(next, next.length);
                        } else if (/^\s*\/swarm\s*$/i.test(draft)) {
                          composerRef.current?.setText("/lit-review ", "/lit-review ".length);
                        } else {
                          const trimmed = draft.trimStart();
                          const next = trimmed ? `/lit-review ${trimmed}` : "/lit-review ";
                          composerRef.current?.setText(next, trimmed ? next.length : "/lit-review ".length);
                        }
                        composerRef.current?.focus();
                      }}
                    >
                      <BookOpen size={15} strokeWidth={1.75} aria-hidden="true" />
                      <span className="@max-2xl:sr-only">{m.lit_review_mode_label()}</span>
                    </Button>
                  </Tooltip>
                </>
              )}
              {steeringDelegate && activeSession && (
                <Tooltip interactive content={m.chat_notify_parent()}>
                  <IconButton
                    type="button"
                    size="small"
                    className={BAR_BUTTON}
                    aria-label={m.chat_notify_parent()}
                    aria-pressed
                    active
                    onClick={() => onStopNotifyingParent(activeSession)}
                  >
                    <Bell size={16} />
                  </IconButton>
                </Tooltip>
              )}
              {researching && billedPerToken && (
                <PerTokenWarning />
              )}
              {(sessionGoal || goalArmed) && (
                <Tooltip interactive content={goalArmed ? m.goal_command_description() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}>
                  <Button
                    type="button"
                    size="small"
                    variant="purple"
                    active
                    className="group max-w-60"
                    aria-label={goalArmed ? m.chat_panel_goal() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}
                    onClick={() => {
                      edit({ goal: false });
                      if (sessionGoal) onSetGoal("clear");
                    }}
                  >
                    <span className="relative size-4" aria-hidden="true">
                      <Goal className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
                      <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
                    </span>
                    <span className="truncate">{m.chat_panel_goal()}</span>
                  </Button>
                </Tooltip>
              )}
              {planActive && (
                <Tooltip interactive content={m.chat_panel_exit_plan_mode()}>
                  <Button
                    type="button"
                    size="small"
                    variant="amber"
                    active
                    className="group"
                    aria-label={m.chat_panel_exit_plan_mode()}
                    onClick={onExitPlanMode}
                  >
                    <span className="relative size-4" aria-hidden="true">
                      <Lightbulb className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
                      <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
                    </span>
                    <span>{m.chat_panel_plan()}</span>
                  </Button>
                </Tooltip>
              )}
              {bashMode && (
                <Tooltip interactive content={m.chat_panel_exit_bash_mode()}>
                  <Button
                    type="button"
                    size="small"
                    variant="ghost"
                    active
                    className={`group ${BAR_BUTTON}`}
                    aria-label={m.chat_panel_exit_bash_mode()}
                    onClick={exitBashMode}
                  >
                    <span className="relative size-4" aria-hidden="true">
                      <SquareTerminal className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
                      <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
                    </span>
                    <span>{m.chat_panel_bash()}</span>
                  </Button>
                </Tooltip>
              )}
              <div className="min-w-0 flex-1" />
              <div className="flex min-w-0 items-center gap-0.5">
                <ModelPicker
                  sessionHarness={nativeSession?.harness.startsWith("acp:") ? activeHarness : undefined}
                  value={composerSelection}
                  onSelect={onSelectModel}
                  onOpenSettings={() => onSelectMainView("agents")}
                  permissionChoices={hidePermissions ? [] : (activeHarness?.agentReady ? withAutoReviewer(opts?.permissionModes ?? [], activeHarness, opencodeReviewModel, composerSelection?.model) : [])}
                  defaultPermissionId={opts?.defaultPermissionMode ?? null}
                  onSelectPermission={onSelectPermission}
                  reasoningChoices={activeHarness?.agentReady ? reasoning.choices : []}
                  defaultReasoningId={reasoning.defaultId}
                  onSelectReasoning={onSelectReasoning}
                  disabled={switchingAgent || lockAgentSettings}
                  openRequest={modelPickerRequest}
                  canNudge={!embedded && !contentInert && !lockAgentSettings}
                  nativeOptions={openSession?.harness.startsWith("acp:") ? acpOptions.filter((option) => option.category !== "model") : []}
                  onSelectNativeOption={(optionId, value) => {
                    if (!openSession) return;
                    mutSetChatConfiguration.run(workspace, openSession, optionId, value);
                  }}
                />
                <UsageMenu
                  usage={openSession?.contextUsage ?? undefined}
                  busy={busy}
                  harness={composerSelection?.harness}
                  profile={composerSelection?.profile}
                  sessionId={openSession?.id ?? null}
                  remote={runtime.kind === "ssh"}
                  onCompact={activeHarness?.supportsCompaction && openSession ? onCompactSession : undefined}
                />
              </div>
            </div>
          </div>
      <EscapeScope enabled={dataSources.open} onEscape={() => dataSources.setOpen(false)} />
      <EscapeScope enabled={!asking && (skillMenuOpen || mentionMenuOpen)} onEscape={() => setSkillMenuDismissed(true)} />
    </>
  );
}

const BAR_BUTTON = "[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted";

const COMPOSER_HINT_CLASS =
  "flex items-center gap-2.5 mb-2.5 py-2 ps-3.5 pe-2 rounded-lg border border-border bg-surface text-text text-sm leading-normal";
const EMPTY_SKILLS: SkillInfo[] = [];
