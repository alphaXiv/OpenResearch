import type { LogSeek } from "../logWindow";
import { useMachines } from "../machineSelection";
import { downloadFile } from "../download";
import { flushSync } from "react-dom";
import {
  Fragment,
  useContext,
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
  type SetStateAction,
} from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useWorkspace, WorkspaceContext } from "../workspace";

import { Dialog } from "@base-ui/react/dialog";
import { EscapeScope } from "./EscapeScope";
import { commandRegion, subscribeCommandRegion } from "../keyboardRegion";
import { ChatSearch } from "./ChatSearch";
import { chatSearchRanges } from "../chatSearch";
import { ComposerProjectPicker } from "./ComposerProjectPicker";
import { LibraryPicker } from "./LibraryPicker";
import { PendingProjectMove, projectLabel, showCreateProject } from "./NoProject";
import { mutCreateScratchProject } from "../queries/projects";
import { mutSetChatLitSources } from "../queries/settings";
import { AgentMessageCard } from "./AgentMessageCard";
import { delegateAncestors, delegateModelLabel, delegateStatus, delegatesOf } from "../delegates";
import { taskLocation } from "../workspaceState";
import { DONE_PREVIEW_HEIGHT, UNNAMED_GROUP, fitSidebarRows, sidebarGroup, sidebarRowHeight, type RailSection, type SidebarMachine, type SidebarRow } from "../sidebarLayout";
import { useVirtualizer, defaultRangeExtractor } from "@tanstack/react-virtual";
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
  mutRetryQueuedMessage,
  mutRunShellCommand,
  mutSelectChatBranch,
  mutSetChatConfiguration,
  mutSteerQueuedMessage,
  sortsAfter,
  useSidebarLists,
} from "../queries/chat";
import { useMutate } from "@clo/react-mutation";

import { nativeOptions, sessionAcpHarness } from "../acp";
import { deriveComposerSelection, harnessDisplayName, harnessKey, selectionHarness, withAutoReviewer } from "../modelSelection";
import { useAgentSignIn } from "./HarnessSetupDialog";

import { RemoteConnectionStrip, usable, useRemoteConnection } from "../RemoteRuntime";

import { LOCAL_PREFIX, optimisticUserMessage } from "../queries/chatState";
import { CancelledError, useQueries, useQuery } from "@tanstack/react-query";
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
import { copyToClipboard } from "../clipboard";
import { readClipboardImage } from "../clipboardImage";
import { autoDir, fmtBytes, fmtClock, ltr } from "../i18n";
import {
  ArrowDown,
  Bell,
  BookOpen,
  ChevronLeft,
  ChevronRight,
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
  Search,
  SquareTerminal,
  TriangleAlert,
  Trash2,
  X,
} from "lucide-react";

import { BrandMark } from "./Wordmark";
import { chatStatus, chatStatusWorking } from "../chatStatus";
import {
  type ChatSessionPatch,
  DEMO_FIGURE_SESSION_ID,
  DEMO_LITERATURE_SESSION_ID,
  DEMO_EXPERIMENT_LABELS,
  DEMO_PROJECT_ID,
  DEMO_RUN_EXPERIMENT_PROMPT,
  DEMO_SEEDED_LEAF_IDS,
  fmtNumber,
  harnessModelLabel,
  reasoningFor,
  RejectedResponseError,
  type FirstActionSurface,
  type ChatImageAttachment,
  type ChatMessage,
  type ChatSession,
  type SidebarChatCursor,
  type CitedMessage,
  type ChatSearchHit,
  type Project,
  type PromptAnswer,
  type RuntimeInfo,
  type Run,
  type NativeChat,
  type SkillInfo,
  type StarterPrompt,
} from "../api";
import { getLocale } from "../paraglide/runtime.js";
import { activePath } from "../transcriptTree";
import {
  hasPendingInput,
  streamTailIsText,
  streamTailTool,
  lastResponseText,
  transcriptFileName,
  transcriptMarkdown,
} from "../chatRendering";

import {
  queuedRetryLabel,
  recoveryAction as parseRecoveryAction,
  recoveryTurnOptions,
} from "../chatRecovery";
import {
  attachmentToken,
  isPictureType,
  citedAttachments,
  composerStashContent,
  mergeFailedComposer,
  EMPTY_COMPOSER_STASH,
  nextAttachmentId,
  type ComposerAnnotation,
  type ComposerAttachment,
  type ComposerStash,
} from "../composerStash";
import type { OpenTranscriptTarget } from "../worklog/ActivityLabel";
import { pluralMessage } from "./ResearchCards";
import { ChatLitSources, useChatLitSources } from "./LitSourcesPicker";
import type { LitSource } from "./LitSourceLogo";
import { ChatImageScope } from "./Md";
import { ChatLinksContext, type ChatLinks } from "./ChatLinks";
import { CITED_ID } from "../agentMessages";
import { PlanStrip } from "./PlanStrip";
import { useComposerFocus } from "./useComposerFocus";
import { RunBanner } from "./run/RunBanner";
import { BackgroundTaskBanner } from "./BackgroundTaskBanner";
import { StatusReport } from "./StatusReport";
import { LimitBanner } from "./LimitBanner";
import { sessionLeadRun } from "../runMonitor/model";
import type { ShownRun } from "../runMonitor/types";
import { SettingsHeader, harnessSetupPath, type SettingsTab } from "./SettingsPage";
import { SkillMenu } from "./SkillMenu";
import { MentionMenu, type MentionMatch } from "./MentionMenu";
import { useDebouncedValue } from "./NewProjectForm";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "./ComposerEditor";
import { StatusStrip } from "./StatusStrip";
import { SidebarToggle } from "./Header";
import {
  defaultSelection,
  harnessLabel,
  ModelPicker,
  usePopover,
  type ModelSelection,
} from "./ModelPicker";
import { useModelName } from "./pickerAgents";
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
import { loadReadDemoSessions, markDemoSessionRead } from "../demoSessionState";
import type { TabOpenIntent } from "../tabPreview";
import { Button, IconButton, LoadingRow, showAlert, Spinner, Tooltip } from "./ui";
import { QuestionDock, useQuestions } from "./QuestionDock";
import { PaperTitle } from "./PaperTitle";
import {
  useTranscriptSelection,
  useAnnotationHighlights,
  ComposerAnnotations,
  type SelectionAction,
} from "./chat/Annotations";
import { isSignInFailure, findPartById, type FailureInput, type FailureActions } from "./chat/ToolRows";
import { USER_MESSAGE_BUBBLE_CLASS_NAME } from "./chat/AssistantTurn";
import { shellExchangePart } from "./chat/Message";
import { firstPendingPermission, Transcript, type DelegateRow, type FocusedMessage } from "./chat/Transcript";
import {
  SIDEBAR_GROUPINGS,
  WORKING_PLACES,
  SidebarViewMenu,
  TitleReveal,
  SidebarProjectCard,
  MachineStatusRow,
  SidebarSessionRow,
  EMPTY_HARNESSES,
  type SessionFilter,
  type SidebarGrouping,
  type WorkingPlace,
  type CardHover,
  type SidebarActions,
} from "./chat/SidebarRows";

/** Below this context, rereading a cold chat costs less than compacting it; matches the server's floor. */
const COLD_COMPACT_MIN_TOKENS = 200_000;
const CHAT_ANNOTATION_HIGHLIGHT_NAME = "chat-annotations";
const SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME = "side-chat-annotations";

/** Absent outside a secure context, which the DOM types leave out. */
const secureClipboard = (): Pick<Clipboard, "read"> | undefined => navigator.clipboard;

/** Rises a send from the composer, re-measured every frame because the pin and late row measurements keep moving it. */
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
        // The frame the message lands in has not painted yet, so the last painted spot is where content glides from.
        from = settled;
        if (now < giveUpAt) frame = requestAnimationFrame(step);
        else stop();
        return;
      }
      start = now;
      found.fading?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 250, delay: 350, easing: "ease", fill: "backwards" });
    }
    // A fast reply can drop the status line mid-rise, and the server's copy replaces the sent row; both keep rising.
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

// --- chat state --------------------------------------------------------------

const NO_MESSAGES: ChatMessage[] = [];
const EMPTY_SESSIONS: ChatSession[] = [];
const EMPTY_RUNS: ShownRun[] = [];
const EMPTY_PROJECTS: Project[] = [];
const runsIndexes = new WeakMap<readonly ShownRun[], Map<string, ShownRun[]>>();
/** The shown runs by chat, kept per list so rows given a chat's runs skip renders while the list is unchanged. */
function runsBySessionOf(shownRuns: readonly ShownRun[]) {
  let bySession = runsIndexes.get(shownRuns);
  if (bySession) return bySession;
  bySession = new Map<string, ShownRun[]>();
  for (const item of shownRuns) bySession.set(item.sessionId, [...bySession.get(item.sessionId) ?? [], item]);
  runsIndexes.set(shownRuns, bySession);
  return bySession;
}
const EMPTY_DELEGATES: DelegateRow[] = [];
const EMPTY_RECOVERY_OVERRIDES = {};

// Transcripts remount per chat and side chats per tab switch; a request is handled once, not once per mount.
let openedSearchNonce: number | undefined;
/** The opened request whose plan or subagent tab may replace the side pane that searched for it. */
let handedOffSearchNonce: number | undefined;

// --- session rail ------------------------------------------------------------

/** A chat the inbox lists, with the machine it is on; null for the sidebar's own. */
type InboxChat = { machine: SidebarMachine | null; project: Project; session: ChatSession };

/** Whether the rail's current filter shows a session in this archived state. */
const matchesFilter = (filter: SessionFilter, archived: boolean) =>
  filter === "all" ? true : filter === "archived" ? archived : !archived;

/** How long the reveal flag stays set: the 700ms sweep plus slack. After this
 * a remount (scrolling the rail, switching sessions) shows a static title. */
const TITLE_REVEAL_CLEAR_MS = 1000;

const RAIL_MOVE_MS = 380;
/** Whether a rail layout holds chats yet, rather than only its loading or empty state. */
const railSettled = (layout: Map<string, { row: SidebarRow }>) => [...layout.values()].some(({ row }) => "session" in row);
const RAIL_FADE_MS = 180;
/** Eases in gently, then settles on a long tail. */
const RAIL_CURVE = [0.47, 0.44, 0, 1] as const;
const RAIL_EASE = `cubic-bezier(${RAIL_CURVE.join(", ")})`;

/** `RAIL_EASE` at time `t`, to sample what a row overlaps along the way. */
function railEase(t: number) {
  const [x1, y1, x2, y2] = RAIL_CURVE;
  const at = (a: number, b: number, s: number) => 3 * a * s * (1 - s) ** 2 + 3 * b * s ** 2 * (1 - s) + s ** 3;
  let low = 0;
  let high = 1;
  for (let i = 0; i < 24; i++) {
    const mid = (low + high) / 2;
    if (at(x1, x2, mid) < t) low = mid;
    else high = mid;
  }
  return at(y1, y2, (low + high) / 2);
}

/** Reads again from the page that failed, or the whole list when its first read did. */
const retryList = (query: { isFetchNextPageError: boolean; fetchNextPage: () => Promise<unknown>; refetch: () => Promise<unknown> }) => {
  void (query.isFetchNextPageError ? query.fetchNextPage() : query.refetch());
};

const projectSettingsLocation = (projectId: string) => `/projects/${encodeURIComponent(projectId)}/settings/project`;

// --- panel -------------------------------------------------------------------

// The four starter prompts progress starting point → gap → baseline → experiment.
const STARTER_ICONS = [BookOpen, Search, SquareTerminal, FlaskConical];
// Shown for a blank project when prompts tailored to its researcher aren't available.
const blankStarterPrompts = (): StarterPrompt[] => [
  { title: m.chat_panel_starter_blank_1_title(), prompt: m.chat_panel_starter_blank_1_prompt() },
  { title: m.chat_panel_starter_blank_2_title(), prompt: m.chat_panel_starter_blank_2_prompt() },
  { title: m.chat_panel_starter_blank_3_title(), prompt: m.chat_panel_starter_blank_3_prompt() },
  { title: m.chat_panel_starter_blank_4_title(), prompt: m.chat_panel_starter_blank_4_prompt() },
];
// One outline colour per step so the four boxes read as distinct choices.
const STARTER_TONES = [
  { box: "border-accent-blue/45", icon: "text-accent-blue" },
  { box: "border-accent-green/45", icon: "text-accent-green" },
  { box: "border-accent-amber/45", icon: "text-accent-amber" },
  { box: "border-accent-purple/45", icon: "text-accent-purple" },
];
const STARTER_GRID_CLASS =
  "mt-7 grid w-full max-w-readable grid-cols-1 gap-3 sm:grid-cols-2";

/** An empty picture or PDF would fail the agent's read, and can break its session. */
const isEmptyMedia = (file: File) => file.size === 0 && (isPictureType(file.type) || file.type === "application/pdf");

/** A file as a data URL; a picture is also decoded, so its chip shows at full size the moment it mounts. */
function readAttachment(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const { result } = reader;
      if (typeof result !== "string") { reject(new Error(`unexpected read result for ${file.name}`)); return; }
      // An empty file reads as a bare `data:`; the send path needs the comma before its (empty) base64.
      if (!result.includes(",")) { resolve(`data:${file.type || "application/octet-stream"};base64,`); return; }
      if (!isPictureType(file.type)) { resolve(result); return; }
      const preview = new Image();
      preview.src = result;
      // A failed decode still attaches; the chip shows whatever the browser can.
      preview.decode().catch(() => {}).finally(() => resolve(result));
    };
    reader.onerror = () => reject(reader.error ?? new Error(`could not read ${file.name}`));
    reader.readAsDataURL(file);
  });
}

export function ChatPanel({
  projectId,
  projectName,
  contentLoading = false,
  contentError = null,
  onRetryContent,
  railHeader,
  railWidth,
  onResizeRail,
  railOpen,
  mobileRail = false,
  onCloseMobileRail,
  contentInert = false,
  onShowRail,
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
  sideParentSessionId,
  onOpenSideChat,
  onOpenDelegate,
  onRunSetup,
  children,
}: {
  projectId: string;
  projectName: string;
  contentLoading?: boolean;
  contentError?: string | null;
  onRetryContent?: () => void;
  /** Brand and project creation controls at the top of the rail. */
  railHeader?: React.ReactNode;
  railWidth?: number;
  onResizeRail?: (event: React.PointerEvent) => void;
  /** Whether the agents rail is showing (collapsed via its own header icon). */
  railOpen: boolean;
  mobileRail?: boolean;
  onCloseMobileRail?: () => void;
  contentInert?: boolean;
  /** Reopen the rail (from the chat header's sidebar icon). */
  onShowRail: () => void;
  /** Opens the form to start the project from a paper, a folder or an .orx file, keeping the unsent `draft`. */
  onImportProject?: (draft: string) => void;
  /** Run a harness setup command (`path` is its setup route) in the right panel's terminal tab. */
  onRunSetup?: (command: string, path: string) => void;
  /** Settings sections replace chat; Artifacts remains a right-panel tool. */
  mainView: "chat" | SettingsTab;
  onSelectMainView: (view: "chat" | SettingsTab) => void;
  /** Open a project file in the right pane (chat tool rows are clickable).
   * `sessionId` is the chat session the click came from, so relative paths
   * can resolve against that session's worktree. */
  onOpenFile?: (
    path: string,
    sessionId: string | undefined,
    line: number | undefined,
    exp: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  /** Open a run's logs in the right pane (agent-emitted `<run>` evidence chips), at `seek` when given.
   * Run ids are globally unique, so no session context is needed. */
  onOpenRun?: (runId: string, intent: TabOpenIntent, seek?: LogSeek) => void;
  onOpenRunPage?: (run: Run, intent: TabOpenIntent) => void;
  /** Resolve a run to the experiment name shown on tool activity links. */
  runExperimentName?: (runId: string) => string;
  /** A chat in this project, or undefined for one elsewhere. */
  chatInfo?: ChatLinks["chat"];
  /** Open the chat a message an agent cited lives in, at that message. */
  onOpenMessage?: (cited: string) => void;
  /** A message to scroll to and mark once its chat is on screen. */
  focusedMessage?: FocusedMessage | null;
  onOpenSearchHit: (hit: ChatSearchHit, query: string) => void;
  onClearSearch: () => void;
  /** Open an experiment overview, where its notes are displayed. */
  onOpenExperiment?: OpenTranscriptTarget;
  /** Resolve an experiment id to the name shown on tool activity links. */
  experimentName?: (experimentId: string) => string;
  /** Open a plan's markdown as a right-pane tab (plan strip / plan cards). */
  onOpenPlan?: (
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent,
  ) => void;
  /** Open a sub-agent's transcript as a right-pane tab (spawn-row "view").
   * `sessionId` is the chat session; `spawnPartId` locates the spawn part. */
  onOpenSubagent?: (
    sessionId: string,
    spawnPartId: string,
    label: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  runtime: RuntimeInfo;
  /** Requests composer focus on change; a nonzero value also focuses on mount. */
  composerFocusNonce?: number;
  /** Find-box state owned by the parent so its toolbar can open it; side chats own theirs. */
  find?: readonly [number | null, Dispatch<SetStateAction<number | null>>];
  /** Demo run currently executing, for the monitor-it hint above the composer. */
  activeSessionId: string | null;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void;
  /** Database-backed selection used to seed new chat sessions. */
  preferredAgent: ModelSelection | null;
  /** Opens the main draft to start `agent`, which it starts with over the project's. */
  onPreferredAgentChange: (selection: ModelSelection) => Promise<void>;
  /** A second instance hosting a side chat in the right pane: no rail, and
   * global shortcuts act on it only while focus is inside it. */
  embedded?: boolean;
  sideParentSessionId?: string;
  /** Branch a side chat off `parentSessionId`; a question, if given, is its first message. */
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  /** Open a chat this one delegated to. */
  onOpenDelegate?: (sessionId: string) => void;
  /** Middle-pane content when a settings section is active. */
  children?: React.ReactNode;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const { showCustomDialog, showConfirmDialog } = useWorkspace().dialogs;

  const { captureUiEvent, sendChatMessage, getChatSubmission, getChatSession, patchChatSession } = useWorkspace().api;
  const {
    listProjectsQuery,
    listProjectActivityQuery,
    listChatSessionsQuery,
    listSidebarChatSessionsQuery,
    listChatShownRunsQuery,
    getHarnessesQuery,
    getUiStateQuery,
    getSkillsQuery,
    getHarnessSetupCommandsQuery,
    getCodeTreeQuery,
    getChatMessagesQuery,
    getProjectStarterPromptsQuery,
    citedMessageQuery,
    getUsageQuery,
  } = useWorkspace().queries;
  const machineSelection = useMachines();
  // The alphaXiv account and library belong to the machine the app runs on.
  const { owner } = machineSelection;
  const { setScopedQueryData, queryClient, isCurrentScope, deletedSessionIds } = useWorkspace();
  const workspace = useWorkspace();
  const router = useRouter();
  const preloadSettingsTab = useCallback((tab: SettingsTab) => {
    void router.preloadRoute({
      to: "/projects/$projectId/settings/$tab",
      params: { projectId, tab },
    }).catch(() => {});
  }, [router, projectId]);
  const preloadSettings = useCallback(() => preloadSettingsTab("settings"), [preloadSettingsTab]);
  const { useChatState, serialize: queueSessionMutation } = workspace.chat;
  const patchSession = (session: Pick<ChatSession, "id" | "projectId">, changes: ChatSessionPatch) =>
    mutPatchChatSession.runAsHeadlessPromise(workspace, session, changes, {});
  const agentSwitch = useMutate(mutPatchChatSession);
  // Covers a switch still waiting behind another write to the session, not only the request itself.
  const switchingAgent = agentSwitch.isOptimisticData;
  const { composers } = useWorkspace();
  const { composerStashes, mountedComposers } = composers;
  const { onChatEvent } = useWorkspace().events;
  const { removeSession: removeCachedSession } = useWorkspace().invalidation;

  const navigate = useNavigate();
  const { data: sidebarProjects = [], isSuccess: projectsLoaded } = useQuery({ ...listProjectsQuery(), enabled: !embedded });
  const { data: projectActivity = [] } = useQuery({ ...listProjectActivityQuery(), enabled: !embedded });
  // Null until chosen: the inbox for someone new, the project list they knew for someone who used orx before it.
  const [storedGrouping] = useState<string | null>(() => {
    try {
      const stored = localStorage.getItem("sidebar-grouping");
      // Someone already on the inbox needs no introduction to it.
      if (stored && stored !== "projects" && !localStorage.getItem("sidebar-inbox-intro")) localStorage.setItem("sidebar-inbox-intro", "seen");
      return stored;
    } catch { return "inbox"; }
  });
  const [sidebarGrouping, setSidebarGrouping] = useState<SidebarGrouping>(() =>
    storedGrouping === null ? "projects" : SIDEBAR_GROUPINGS.find((mode) => mode === storedGrouping) ?? "inbox");
  const [groupingChosen, setGroupingChosen] = useState(storedGrouping !== null);
  const [workingPlace, setWorkingPlace] = useState<WorkingPlace>(() => {
    try { return WORKING_PLACES.find((place) => place === localStorage.getItem("sidebar-working-place")) ?? "above"; }
    catch { return "above"; }
  });
  const [collapsedInbox, setCollapsedInbox] = useState<string[]>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem("sidebar-inbox-collapsed") ?? '["done"]');
      return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
    } catch { return []; }
  });
  const machineSuffix = runtime.kind === "ssh" ? `:${encodeURIComponent(runtime.session.host)}` : "";
  const pinnedProjectsKey = `sidebar-pinned-projects${machineSuffix}`;
  const collapsedProjectsKey = `sidebar-collapsed-projects${machineSuffix}`;
  const [pinnedProjects, setPinnedProjects] = useState<string[]>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem(pinnedProjectsKey) ?? "[]");
      return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
    } catch { return []; }
  });
  const [collapsedProjects, setCollapsedProjects] = useState<string[]>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem(collapsedProjectsKey) ?? "[]");
      return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
    } catch { return []; }
  });
  const [sessionFilter, setSessionFilter] = useState<SessionFilter>("active");
  const [sidebarExpandedAll, setSidebarExpandedAll] = useState(false);
  const railBodyRef = useRef<HTMLDivElement>(null);
  const cardHover = useRef<CardHover>({ warmUntil: 0, aim: null });
  const [railHeight, setRailHeight] = useState(0);
  const [focusedSidebarRow, setFocusedSidebarRow] = useState<string | null>(null);
  const [chatLimits, setChatLimits] = useState<Record<string, number>>({});
  const sidebarExpanded = sidebarExpandedAll || Object.keys(chatLimits).length > 0;
  const setRailBody = useCallback((body: HTMLDivElement | null) => {
    railBodyRef.current = body;
    if (!body || embedded) return;
    const resize = () => setRailHeight(body.clientHeight);
    const observer = new ResizeObserver(resize);
    observer.observe(body);
    resize();
    return () => { observer.disconnect(); railBodyRef.current = null; };
  }, [embedded]);
  const recentActivity = new Map(projectActivity.map((activity) => [activity.projectId, activity.lastActivityAt]));
  const byRecency = (a: Project, b: Project) => Math.max(recentActivity.get(b.id) ?? 0, b.updatedAt) - Math.max(recentActivity.get(a.id) ?? 0, a.updatedAt);
  const currentProject = sidebarProjects.find((project) => project.id === projectId);
  // A project nobody named holds one chat, so it lists as a plain chat above the projects, newest first.
  const chatCounts = new Map(projectActivity.map((activity) => [activity.projectId, activity.totalAgents]));
  const unnamedProjects = sidebarProjects.filter((project) => project.unnamed && (project.id === projectId || chatCounts.get(project.id))).sort(byRecency);
  const sortedProjects = sidebarProjects.filter((project) => !project.unnamed)
    .sort((a, b) => Number(pinnedProjects.includes(b.id)) - Number(pinnedProjects.includes(a.id)) || byRecency(a, b));
  const candidateLimit = sidebarGrouping !== "projects" || sidebarExpanded ? sortedProjects.length : Math.max(1, Math.ceil(railHeight / 36));
  let shownProjects = sortedProjects.slice(0, candidateLimit);
  if (currentProject && !currentProject.unnamed && !shownProjects.includes(currentProject)) {
    shownProjects = [...shownProjects.slice(0, candidateLimit - 1), currentProject];
  }
  const unnamedLimit = chatLimits[UNNAMED_GROUP] ?? 6;
  const shownUnnamed = unnamedProjects.slice(0, unnamedLimit);
  if (currentProject?.unnamed && !shownUnnamed.includes(currentProject)) shownUnnamed.push(currentProject);
  const queriedProjects = sidebarGrouping === "projects" ? [...shownUnnamed, ...shownProjects] : [];
  const projectSessionsQueries = useQueries({
    queries: queriedProjects.map((project) => ({
      ...listChatSessionsQuery(project.id),
      enabled: !embedded,
    })),
  });
  // The inbox lists the chats of every machine in the window; each other machine's rows read and write through its own workspace.
  const otherMachines = !embedded && sidebarGrouping === "inbox"
    ? machineSelection.machines.filter((machine) => machine.workspace !== workspace) : [];
  // A remote's gateway serves nothing until it connects; reading earlier would leave a failure to retry by hand.
  const reachable = otherMachines.map((machine) => !machine.session || usable(machine.session.status));
  /** Whether the list at this index of every machine's lists, this computer's first, can be read now. */
  const listReachable = (index: number) => index === 0 || reachable[index - 1];
  const otherProjects = useQueries({ queries: otherMachines.map((machine, index) => ({ ...machine.workspace.queries.listProjectsQuery(), enabled: reachable[index] })) });
  const otherShownRuns = useQueries({ queries: otherMachines.map((machine, index) => ({ ...machine.workspace.queries.listChatShownRunsQuery(), enabled: reachable[index] })) });
  const openLists = useSidebarLists([
    { workspace, enabled: !embedded && sidebarGrouping !== "projects" },
    ...otherMachines.map((machine, index) => ({ workspace: machine.workspace, enabled: reachable[index] })),
  ], "active");
  const flatSessions = openLists[0];
  useEffect(() => {
    if (groupingChosen || !projectsLoaded) return;
    // A project older than a day was made before this choice existed; onboarding's, and its demo seeded hours back, are newer.
    const returning = sidebarProjects.some((project) => project.createdAt < Date.now() - 24 * 60 * 60 * 1000);
    const grouping = returning ? "projects" : "inbox";
    try { localStorage.setItem("sidebar-grouping", grouping); } catch {}
    setSidebarGrouping(grouping);
    setGroupingChosen(true);
  }, [groupingChosen, projectsLoaded, sidebarProjects]);
  const doneExpanded = sidebarGrouping === "inbox" && !collapsedInbox.includes("done");
  // Done is a place to look something up, not a view to stay in: opening a chat or clicking away closes it.
  const closeDone = useCallback(() => setCollapsedInbox((collapsed) => {
    if (collapsed.includes("done")) return collapsed;
    const next = [...collapsed, "done"];
    try { localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(next)); } catch {}
    return next;
  }), []);
  useEffect(() => {
    if (!doneExpanded) return;
    const away = (event: PointerEvent) => {
      if (event.target instanceof Element && event.target.closest("[data-done-area], [role=menu], [role=dialog], [data-session-hover-card]")) return;
      closeDone();
    };
    document.addEventListener("pointerdown", away, true);
    return () => document.removeEventListener("pointerdown", away, true);
  }, [doneExpanded, closeDone]);
  const doneLists = useSidebarLists([workspace, ...otherMachines.map((machine) => machine.workspace)].map((listed, index) => ({
    workspace: listed,
    // Folded, Done loads only for its count, which a server sending `totals` already gives.
    enabled: !embedded && sidebarGrouping === "inbox" && listReachable(index) && (doneExpanded || openLists[index].isSuccess && !openLists[index].data.pages.at(0)?.totals),
  })), "archived");
  const sidebarMachines = otherMachines.map((machine, index): SidebarMachine => {
    const list = openLists[index + 1];
    const done = doneLists[index + 1];
    const failed = list.error ?? done.error ?? otherProjects[index].error;
    return {
      id: machine.id,
      workspace: machine.workspace,
      host: machine.session?.host ?? null,
      status: machine.session?.status ?? null,
      projects: otherProjects[index].data ?? EMPTY_PROJECTS,
      runsBySession: runsBySessionOf(otherShownRuns[index].data?.runs ?? EMPTY_RUNS),
      error: failed?.message ?? null,
      retry: () => {
        retryList(list);
        if (done.error) retryList(done);
        void otherProjects[index].refetch();
      },
    };
  });
  const prefetchDone = () => {
    [workspace, ...otherMachines.map((machine) => machine.workspace)].forEach((listed, index) => {
      if (listReachable(index)) void queryClient.prefetchInfiniteQuery(listed.queries.listSidebarChatSessionsQuery("archived"));
    });
  };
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
  // Session rows keep their identity across unrelated updates, so the memoized
  // transcript only re-renders when one of its delegates or their status changes.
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
  const [draft, setDraft] = useState("");
  const [demoHintDismissed, setDemoHintDismissed] = useState(false);
  const [annotations, setAnnotations] = useState<ComposerAnnotation[]>([]);
  const [unconfirmedSend, setUnconfirmedSend] = useState<string | null>(null);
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
  const [goalScope, setGoalScope] = useState<typeof composerScopeRef.current | null>(null);
  const goalArmed = goalScope === composerScopeRef.current;
  // Pasted/dropped/uploaded attachments waiting in the composer, as data URLs.
  const [attachments, setAttachments] = useState<ComposerAttachment[]>([]);
  const cited = citedAttachments(draft, attachments);
  const [attachError, setAttachError] = useState<string | null>(null);
  const [imageRefusedFor, setImageRefusedFor] = useState<string | null>(null);
  // Unsent composer content belongs to the scope it was typed in — stash on
  // the way out, restore on return, so a draft can't bleed into another chat.
  const stashScope = `${sessionsOptions.queryKey[1]}:`;
  const stashKey = stashScope + (embedded
    ? activeId ? `side:${activeId}` : `${projectId}:side:${sideParentSessionId ?? "new"}`
    : activeId ?? `${projectId}:new`);
  const pendingClientTurn = useRef<ComposerStash["pendingClientTurn"]>(null);
  const pendingScope = useRef<string | null>(null);
  const composerLiveRef = useRef(EMPTY_COMPOSER_STASH);
  composerLiveRef.current = { draft, attachments, annotations, unconfirmedSend, pendingClientTurn: pendingClientTurn.current };
  // On offer until the user has sent anything in the demo: a send either adds
  // a session or moves a recorded session's leaf off its seeded message. The
  // nudge anchors to the first scope that had it — seeding it in every scope
  // would read as the draft bleeding across chats. A new project's seeded
  // prompt (an openresearch:// reproduce link) is offered the same way until it has a chat.
  const seededPrompt = !embedded && sessionsLoaded && sessions.length === 0 ? composers.composerSeed(projectId) : null;
  const composerPrefillOffer =
    projectId === DEMO_PROJECT_ID && !embedded &&
      sessions.length > 0 &&
      sessions.every((session) => session.sideParentSessionId || DEMO_SEEDED_LEAF_IDS[session.id] === session.activeLeafId)
      ? DEMO_RUN_EXPERIMENT_PROMPT
      : seededPrompt;
  // Per project, so a seeded project's anchor can't block the demo's.
  const prefillScopesRef = useRef(new Map<string, string>());
  const canAnchorPrefill = activeId !== null || seededPrompt !== null;
  if (composerPrefillOffer !== null && !prefillScopesRef.current.has(projectId) && canAnchorPrefill) {
    prefillScopesRef.current.set(projectId, stashKey);
  }
  useEffect(() => {
    if (sessions.length > 0) composers.forgetComposerSeed(projectId);
  }, [composers, projectId, sessions.length]);
  const composerPrefill = stashKey === prefillScopesRef.current.get(projectId) ? composerPrefillOffer : null;
  const stashOwner = { queryKey: sessionsOptions.queryKey, activeId, sideParentSessionId };
  const stashOwnerRef = useRef(stashOwner);
  stashOwnerRef.current = stashOwner;
  // Layout effect: the restore must land before paint or the outgoing chat's
  // draft flashes for a frame inside the incoming one.
  useLayoutEffect(() => {
    const owner = stashOwnerRef.current;
    const restored = composerStashes.get(stashKey) ?? EMPTY_COMPOSER_STASH;
    // StrictMode double-invokes: the cleanup must see the restored value, not
    // the pre-restore render's.
    composerLiveRef.current = restored;
    pendingClientTurn.current = restored.pendingClientTurn;
    pendingScope.current = stashKey;
    setDraft(restored.draft);
    setAttachments(restored.attachments);
    setAnnotations(restored.annotations);
    setUnconfirmedSend(restored.unconfirmedSend);
    setImageRefusedFor(null);
    const restoreFailed = (failed: ComposerStash) => {
      composerLiveRef.current = mergeFailedComposer(composerLiveRef.current, failed);
      pendingClientTurn.current = composerLiveRef.current.pendingClientTurn;
      setDraft((current) => mergeFailedComposer({ ...EMPTY_COMPOSER_STASH, draft: current }, failed).draft);
      setAttachments((current) => mergeFailedComposer({ ...EMPTY_COMPOSER_STASH, attachments: current }, failed).attachments);
      setAnnotations((current) => mergeFailedComposer({ ...EMPTY_COMPOSER_STASH, annotations: current }, failed).annotations);
      if (failed.unconfirmedSend !== null) setUnconfirmedSend((current) => current ?? failed.unconfirmedSend);
    };
    mountedComposers.set(stashKey, restoreFailed);
    return () => {
      if (mountedComposers.get(stashKey) === restoreFailed) mountedComposers.delete(stashKey);
      if (!isCurrentScope(owner.queryKey) || (owner.activeId && deletedSessionIds.has(owner.activeId))
        || (owner.sideParentSessionId && deletedSessionIds.has(owner.sideParentSessionId))) return;
      const stashed = composerStashContent(composerLiveRef.current, composerPrefill);
      if (stashed) composerStashes.set(stashKey, stashed);
      else composerStashes.delete(stashKey);
    };
  }, [stashKey, composerPrefill, composerStashes, mountedComposers, isCurrentScope, deletedSessionIds]);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const settingsMutationSeq = useRef(0);
  const planMutationSeq = useRef(0);
  const [planModeOverride, setPlanModeOverride] = useState<boolean | null>(null);
  const planModeOverrideRef = useRef<boolean | null>(null);
  const queuedPlanOverrideSeen = useRef(false);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const shownRuns = useQuery(listChatShownRunsQuery()).data?.runs ?? EMPTY_RUNS;
  // A run that leaves the shown list ended and was answered; the sidebar's own record of each chat's last run catches up.
  const shownRunIds = useRef(new Set<string>());
  useEffect(() => {
    const ids = new Set(shownRuns.map((item) => `${item.sessionId} ${item.run.id}`));
    const left = [...shownRunIds.current].some((id) => !ids.has(id));
    shownRunIds.current = ids;
    if (left) void queryClient.invalidateQueries({ queryKey: listSidebarChatSessionsQuery("active").queryKey });
  }, [shownRuns, queryClient, listSidebarChatSessionsQuery]);
  const runsBySession = runsBySessionOf(shownRuns);
  const [state, dispatch, historyQuery] = useChatState(projectId, mainView === "chat" ? activeId : null);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(getHarnessesQuery());
  const modelName = useModelName();
  const [selection, setSelection] = useState<ModelSelection | null>(preferredAgent);
  useEffect(() => setSelection(preferredAgent), [preferredAgent]);
  const preferredAgentRef = useRef(preferredAgent);
  preferredAgentRef.current = preferredAgent;
  // A new draft starts from the agent it was given, whatever an open chat was switched to.
  useEffect(() => { if (activeId === null) setSelection(preferredAgentRef.current); }, [activeId]);
  // Unsent composer tweaks (model/mode/reasoning) for the *open* session — the
  // session's harness is fixed, so these override only its mutable settings and
  // are applied (and persisted server-side) on the next send. Cleared when the
  // active session changes. Distinct from `selection`, which is the sticky
  // global preference that seeds *new* sessions.
  const [sessionOverride, setSessionOverride] = useState<Partial<ModelSelection>>({});
  const [recoveryOverrides, setRecoveryOverrides] = useState<
    Partial<ModelSelection> & { planMode?: boolean }
  >(EMPTY_RECOVERY_OVERRIDES);
  const [recoveringTurnId, setRecoveringTurnId] = useState<string | null>(null);
  const recoveringTurnRef = useRef(false);
  const activeLeafRef = useRef<string | null>(null);
  const preparingSend = useRef(false);
  /** A new chat's first message, shown from send until its session can hold it. */
  const [launch, setLaunch] = useState<{ projectId: string; sessionId: string | null; reached?: boolean; left?: boolean; message: ChatMessage } | null>(null);
  // Sessions whose title was just replaced by a harness-generated one, mapped
  // to a nonce that bumps per reveal so a second retitle remounts the spans and
  // replays the animation instead of sitting on a finished one.
  const [titleReveals, setTitleReveals] = useState<Map<string, number>>(new Map());
  // Last title seen per session id. The SSE subscription is keyed on projectId
  // alone, so its closure can't read `sessions`; this ref is what tells an
  // incoming title from the one already on screen.
  const seenTitles = useRef(new Map<string, string | null>());
  // Tombstones: a turn finishing in the same instant as a delete can emit its
  // final chat.session upsert *after* chat.session.deleted; ignoring upserts
  // for known-deleted ids keeps the ghost row from coming back.
  // Render-fresh mirror of `sessions` for callbacks memoized on projectId
  // alone (syncSessionList snapshots it before fetching).
  const threadRef = useRef<HTMLDivElement>(null);
  const localFind = useState<number | null>(null);
  const [findRequest, setFindRequest] = find ?? localFind;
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
  // A hit can open in the other chat pane, which highlights it until this box closes or unmounts,
  // unless this pane gave way to the plan or subagent tab that still shows the hit.
  useLayoutEffect(() => {
    if (findOpen) return () => { if (!unmounting.current || handedOffSearchNonce !== openedSearchNonce) onClearSearch(); };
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
  const dataSources = usePopover();
  const [litDraft, setLitDraft] = useState<{ projectId: string; disabled: LitSource[] | null }>({ projectId, disabled: null });
  const draftLitSources = litDraft.projectId === projectId ? litDraft.disabled : null;
  const litSources = useChatLitSources(projectId, activeId, sideParentSessionId ?? null, draftLitSources, (disabled) => setLitDraft({ projectId, disabled }));
  const sourcesLabel = litSources.sources?.differs ? m.lit_sources_changed_label() : m.chat_panel_data_sources();
  const addTranscriptSelection = useCallback((selection: Pick<SelectionAction, "text" | "range">) => {
    setAnnotations((current) => [
      ...current,
      { id: `annotation-${crypto.randomUUID()}`, ...selection },
    ]);
    composerRef.current?.focus();
  }, []);
  const transcriptSelection = useTranscriptSelection(threadInnerRef, addTranscriptSelection);
  const { dismiss: dismissTranscriptSelection } = transcriptSelection;
  const cancelResume = useCallback(() => resumeCancelRef.current?.(), []);
  useAnnotationHighlights(annotations, embedded ? SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME : CHAT_ANNOTATION_HIGHLIGHT_NAME);

  useEffect(() => {
    cancelResume();
    dismissTranscriptSelection();
    return cancelResume;
  }, [activeId, projectId, dismissTranscriptSelection, cancelResume]);

  // Slash-skills: menu state is derived from the draft — open while the token
  // under the caret is an unfinished `/command` (no whitespace yet) with
  // matches, wherever in the message it was typed.

  const [skillIdx, setSkillIdx] = useState(0);
  const [mentionIdx, setMentionIdx] = useState(0);
  const [skillMenuDismissed, setSkillMenuDismissed] = useState(false);
  const [modelPickerRequest, setModelPickerRequest] = useState(0);
  const [composerCursor, setComposerCursor] = useState(0);

  // Only reachable while the menu is open, which needs a live slash context.
  function pickSkill(skill: SkillInfo) {
    if (!slashContext || skill.disabled) return;
    if (
      skill.source === "command" && isComposerCommand(skill.name)
    ) {
      activateComposerCommand(skill.name, draft, slashContext);
      return;
    }
    // The command replaces the `/query` token in place, so the chip lands where
    // it was typed and the rest of the message stays untouched.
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

  /** Queue files (upload button, clipboard paste, or drag-drop) as composer
   * attachments, which the harness reads off disk by path, cited in the draft at the caret. */
  function addFiles(
    files: File[],
    target?: { scope: typeof composerScopeRef.current; stashKey: string },
  ) {
    // Per-file and total caps keep the base64-inflated (~33%) request body
    // under the backend's 64 MiB limit — a single 30 MiB file or a batch summing
    // to 40 MiB both stay clear once encoded.
    const MAX_BYTES = 30 * 1024 * 1024;
    const TOTAL_BYTES = 40 * 1024 * 1024;
    setAttachError(null);
    setImageRefusedFor(null);
    let total = cited.attachments.reduce((n, a) => n + a.size, 0);
    const scope = target?.scope ?? composerScopeRef.current;
    const attachmentStashKey = target?.stashKey ?? stashKey;
    const accepted: File[] = [];
    for (const file of files) {
      if (isEmptyMedia(file)) {
        setAttachError(m.chat_attachment_empty({ name: ltr(file.name) }));
        continue;
      }
      if (noImageInputError && isPictureType(file.type)) {
        setImageRefusedFor(selectedModel?.id ?? null);
        continue;
      }
      if (file.size > MAX_BYTES) {
        setAttachError(m.chat_attachment_too_large({ name: ltr(file.name), size: fmtBytes(MAX_BYTES) }));
        continue;
      }
      if (total + file.size > TOTAL_BYTES) {
        setAttachError(m.chat_attachments_total_too_large({ size: fmtBytes(TOTAL_BYTES) }));
        continue;
      }
      total += file.size;
      accepted.push(file);
    }
    // Read together, inserted in drop order once all are ready, so decoding images can't reorder them.
    void Promise.allSettled(accepted.map(readAttachment)).then((results) => {
      if (!isCurrentScope(sessionsOptions.queryKey)) return;
      results.forEach((result, index) => {
        const file = accepted[index];
        if (result.status === "rejected") {
          setAttachError(m.chat_attachment_unreadable({ name: ltr(file.name) }));
          return;
        }
        const attachment = {
          id: nextAttachmentId(),
          dataUrl: result.value,
          mediaType: file.type || "application/octet-stream",
          name: file.name,
          size: file.size,
        };
        // The read is async — if the composer moved on, the file belongs to
        // the scope it was pasted into, not whatever chat is now showing.
        if (composerMountedRef.current && composerScopeRef.current.projectId === scope.projectId && composerScopeRef.current.activeId === scope.activeId && composerScopeRef.current.mainView === scope.mainView) {
          setAttachments((cur) => [...cur, attachment]);
          composerRef.current?.insertToken(attachmentToken(attachment));
          return;
        }
        const stash = composerStashes.get(attachmentStashKey) ?? EMPTY_COMPOSER_STASH;
        composerStashes.set(attachmentStashKey, {
          ...stash,
          draft: [stash.draft, attachmentToken(attachment)].filter(Boolean).join(" "),
          attachments: [...stash.attachments, attachment],
        });
      });
    });
  }

  /** Attach a drop's files; a folder can't be read as one, so it gets its own message. */
  function addDropped(transfer: DataTransfer) {
    const files: File[] = [];
    const folders: string[] = [];
    for (const item of Array.from(transfer.items)) {
      if (item.kind !== "file") continue;
      // Not every webview implements entries; without one, a folder fails its read and says so.
      const entry = typeof item.webkitGetAsEntry === "function" ? item.webkitGetAsEntry() : null;
      const file = item.getAsFile();
      if (entry?.isDirectory) folders.push(entry.name);
      else if (file) files.push(file);
    }
    addFiles(files);
    // After addFiles, so a size refusal from the same drop isn't hidden behind it.
    if (folders.length > 0) setAttachError((current) => current ?? m.chat_attachment_folder({ name: ltr(folders[0]) }));
  }

  const dropFiles = useRef<(transfer: DataTransfer) => void>(() => {});
  dropFiles.current = addDropped;
  const acceptsDrops = useRef<() => boolean>(() => false);
  acceptsDrops.current = () =>
    !asking && connection === null && !contentInert && composerRef.current !== null
    // A modal's backdrop has no dialog role, so check for an open modal rather than the target.
    && document.querySelector('[role=dialog][aria-modal="true"], [role=alertdialog]') === null;
  const [draggingFiles, setDraggingFiles] = useState(false);
  // A file dropped in this panel, or for the main chat anywhere outside a side chat or dialog, joins its composer.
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
    // On the document, so these run before the window-wide guard in main.tsx.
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

  // The selection the composer displays and edits:
  //  * with a session open — that session's stored settings, with any unsent
  //    picker tweaks layered on. The harness is the session's, not the global.
  //  * with no session — the sticky global preference (seeds a new session).
  const savedSelection = selection ?? defaultSelection(harnesses);
  const retryOptions = (pendingScope.current === stashKey
    ? pendingClientTurn.current
    : composerStashes.get(stashKey)?.pendingClientTurn)?.options;
  // Another agent picked during a turn waits here for the message that takes the chat over.
  const pendingAgent = openSession && sessionOverride.harness !== undefined
    && (sessionOverride.harness !== openSession.harness || (sessionOverride.profile ?? null) !== (openSession.profile ?? null))
    ? sessionOverride as ModelSelection
    : null;
  const rawSelection: ModelSelection | null = pendingAgent ?? (openSession
    ? {
      harness: openSession.harness,
      profile: openSession.profile ?? null,
      model: sessionOverride.model !== undefined ? sessionOverride.model
        : retryOptions?.model !== undefined ? retryOptions.model : openSession.model,
      serviceTier: sessionOverride.serviceTier !== undefined ? sessionOverride.serviceTier
        : retryOptions?.serviceTier !== undefined ? retryOptions.serviceTier : openSession.serviceTier,
      permissionMode: sessionOverride.permissionMode ?? (retryOptions?.permissionMode !== undefined
        ? retryOptions.permissionMode : openSession.permissionMode),
      reasoningLevel: sessionOverride.reasoningLevel ?? (retryOptions?.reasoningLevel !== undefined
        ? retryOptions.reasoningLevel : openSession.reasoningLevel),
    }
    : savedSelection
      ? { ...savedSelection, ...sessionOverride }
      : null);
  const { data: skills = EMPTY_SKILLS } = useQuery(getSkillsQuery(rawSelection?.harness, projectId));
  const { data: uiState } = useQuery(getUiStateQuery());
  const catalogHarness = selectionHarness(harnesses, rawSelection);
  // A pending pick is a whole selection of its own; the running session's native options aren't its.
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
    // The setup route refuses a Claude login its auth state rules out.
    if (activeHarness.id === "claude-code" && command === setup?.login && !activeHarness.loginEligible) return undefined;
    return harnessSetupPath(activeHarness, setup, command);
  };
  const commands = useMemo(
    () => commandsForHarness(skills, planActivation, activeHarness?.supportsCompaction),
    [skills, planActivation, activeHarness?.supportsCompaction],
  );
  // `!` at the start of the draft is a shell command, not a message (Claude
  // Code's bash mode); the slash menu stays shut over paths like `!ls /tmp`.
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
  // `@path` mentions list the checkout the agent works in; the text is sent as typed.
  const mentionContext = bashMode ? null : fileMentionContext(draft, composerCursor);
  const mentionQuery = mentionContext?.end === composerCursor ? mentionContext.query : null;
  const mentionTree = useQuery({
    ...getCodeTreeQuery(projectId, activeId ? { sessionId: activeId } : {}),
    // Also loaded for `@path` tokens already in the draft, which chip only when the path exists.
    enabled: mentionQuery !== null || /(^|\s)@\S/.test(draft),
  });
  const mentionEntries = mentionTree.data?.entries;
  const mentionPool = useMemo(() => mentionCandidates(mentionEntries ?? []), [mentionEntries]);
  const libraryUserId = owner.queries.useOpenResearchAccount().data?.user?.id;
  // A `/` in the query browses the checkout, so papers and chats sit that out.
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
    // Room for every section above the fold.
    return [...files.slice(0, papers.length + chats.length > 0 ? 4 : undefined), ...papers, ...chats];
  }, [mentionPool, mentionQuery, skillMenuDismissed, searchesBeyondFiles, mentionPapers.data, sessions, activeId, chatInfo]);
  const mentionMenuOpen = mentionMatches.length > 0;
  const mentionPaths = useMemo(() => new Set(mentionPool.map((candidate) => candidate.path)), [mentionPool]);
  const activeMentionIdx = Math.min(mentionIdx, Math.max(0, mentionMatches.length - 1));
  useEffect(() => setMentionIdx(0), [mentionQuery]);
  // Reconcile the selected model's settings, including stale saved preferences.
  const composerSelection = deriveComposerSelection(acpModel && rawSelection ? { ...rawSelection, model: acpModel.currentValue } : rawSelection, activeHarness);
  // Reasoning choices follow the *selected model*, not just the harness — an
  // OpenCode model with no `variants` hides the picker entirely, and Codex's
  // top tiers appear only on the models that accept them.
  const reasoning = reasoningFor(activeHarness, composerSelection?.model);
  const selectedModel = activeHarness?.models.find((model) => model.id === composerSelection?.model);
  // A new chat starts only on a model its agent lists; a side chat runs its parent's.
  const canRun = !!activeHarness?.agentReady && (!!activeId || !!sideParentSessionId || !!selectedModel);
  // OpenCode reports a text-only model's image Read as both success and error, so refuse up front.
  const noImageInputError = selectedModel?.imageInput === false
    ? m.chat_model_no_image_input({ model: ltr(harnessModelLabel(selectedModel)) })
    : null;
  const imageInputBlocked =
    !!noImageInputError && cited.attachments.some((a) => isPictureType(a.mediaType));
  const imageRefused = !!selectedModel && imageRefusedFor === selectedModel.id;
  const imageInputError = imageInputBlocked || imageRefused ? noImageInputError : null;
  useEffect(() => setImageRefusedFor(null), [selectedModel?.id]);

  // Editing the pickers: every change updates the sticky global preference —
  // the config a "New session" composer opens with is whatever the user chose
  // LAST, whether they chose it on an empty composer or inside a session. With
  // a session open the change additionally lands as that session's unsent
  // tweak (applied on the next send).
  //
  // The session override is *merged*, never replaced. It has to be: the pickers
  // build their `next` by spreading `composerSelection`, whose reasoning level
  // is a reconciled value rather than the session's stored one. Replacing would
  // let a change on one axis pin a reconciled value on another — picking a
  // permission mode would write a reasoning level the user never chose, and the
  // next send would persist it over their real setting.
  const invalidatePendingRetry = () => {
    if (pendingClientTurn.current) pendingClientTurn.current.invalidated = true;
    pendingClientTurn.current = null;
    composerLiveRef.current = { ...composerLiveRef.current, pendingClientTurn: null };
  };
  const selectModel = (next: Partial<ModelSelection>) => {
    const otherAgent = next.harness !== undefined && (next.harness !== openSession?.harness || (next.profile ?? null) !== (openSession.profile ?? null));
    if (openSession && composerSelection && otherAgent) {
      // A remote below dashboard protocol 9 has no takeover route.
      if (busy && runtime.kind === "ssh" && (runtime.session.dashboardProtocol ?? 0) < 9) {
        setSettingsError(m.chat_takeover_needs_update());
        return;
      }
      const agent = { ...composerSelection, ...next };
      const scope = stashKey;
      invalidatePendingRetry();
      setSettingsError(null);
      setSelection(agent);
      void onPreferredAgentChange(agent).catch(() => {});
      if (busy) {
        setSessionOverride(agent);
        return;
      }
      agentSwitch.runWithOptions(workspace, openSession, { agent }, {
        onSuccessData: () => {
          if (pendingScope.current !== scope) return;
          setSessionOverride({});
          setRecoveryOverrides({});
        },
        onError: (error) => {
          if (pendingScope.current === scope) setSettingsError(error instanceof Error ? error.message : m.chat_switch_agent_failed());
        },
      });
      return;
    }
    if (openSession?.harness.startsWith("acp:") && acpModel && next.model) {
      if (next.model !== acpModel.currentValue) invalidatePendingRetry();
      mutSetChatConfiguration.run(workspace, openSession, acpModel.id, next.model);
      return;
    }
    if (!composerSelection) return;
    const merged = { ...composerSelection, ...next };
    const changed: Partial<ModelSelection> = {};
    if (next.model !== undefined && next.model !== composerSelection.model) changed.model = next.model;
    if (
      next.serviceTier !== undefined &&
      next.serviceTier !== composerSelection.serviceTier
    )
      changed.serviceTier = next.serviceTier;
    if (
      next.permissionMode !== undefined &&
      next.permissionMode !== composerSelection.permissionMode
    )
      changed.permissionMode = next.permissionMode;
    if (
      next.reasoningLevel !== undefined &&
      next.reasoningLevel !== composerSelection.reasoningLevel
    )
      changed.reasoningLevel = next.reasoningLevel;
    if (Object.keys(changed).length) invalidatePendingRetry();
    setRecoveryOverrides((current) => ({ ...current, ...changed }));
    setSelection(merged);
    void onPreferredAgentChange(merged).catch(() => {});
    if (openSession) {
      setSessionOverride((cur) => ({ ...cur, ...next }));
    } else if (next.harness && (next.harness !== composerSelection.harness || (next.profile ?? null) !== (composerSelection.profile ?? null))) {
      setSessionOverride({});
    }
  };
  const setPermissionMode = (id: string) => withFullAccess(id === "bypassPermissions", () => applyPermissionMode(id));
  const applyPermissionMode = (id: string) => {
    // The running session keeps its own mode until the pick takes over.
    if (pendingAgent) {
      setSessionOverride((current) => ({ ...current, permissionMode: id }));
      return;
    }
    // Plan is session-scoped. Claude exposes it in the permission dropdown,
    // but it must not become the saved default for future sessions.
    if (id === "plan" && activeHarness?.id === "claude-code") {
      if (composerSelection?.permissionMode !== id) invalidatePendingRetry();
      setRecoveryOverrides((current) => ({ ...current, permissionMode: id }));
      setSessionOverride((current) => ({ ...current, permissionMode: id }));
    } else {
      setSessionOverride((current) => {
        const next = { ...current };
        delete next.permissionMode;
        return next;
      });
      selectModel({ permissionMode: id });
    }
    if (!openSession) return;
    const mutation = ++settingsMutationSeq.current;
    const clearOverride = () =>
      setSessionOverride((current) => {
        const next = { ...current };
        delete next.permissionMode;
        return next;
      });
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
  /** Runs `then` once Claude may bypass permissions: as root that first needs the user's confirmation, kept per machine. */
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
      ? planModeOverride ?? retryOptions?.planMode ?? openSession?.planMode ?? false
      : false;
  useEffect(() => {
    if (planModeOverride === null || openSession?.planMode !== planModeOverride) return;
    planModeOverrideRef.current = null;
    setPlanModeOverride(null);
  }, [openSession?.planMode, planModeOverride]);

  async function setIndependentPlanMode(planMode: boolean) {
    if (planMode !== planActive) invalidatePendingRetry();
    if (acpMode && openSession) {
      const next = planMode ? "plan" : acpMode.choices.find((choice) => choice.id !== "plan")?.id;
      if (!next) throw new Error(m.chat_toggle_plan_failed());
      await mutSetChatConfiguration.runAsHeadlessPromise(workspace, openSession, acpMode.id, next, {});
      return;
    }
    setRecoveryOverrides((current) => ({ ...current, planMode }));
    planModeOverrideRef.current = planMode;
    setPlanModeOverride(planMode);
    if (!openSession) return;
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
    if (!openSession) return;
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

  /** Returns whether the command took focus for itself (a picker or dialog). */
  function runComposerCommand(name: ComposerCommandName, argument = ""): boolean {
    switch (name) {
      case "plan":
        void togglePlanMode();
        return false;
      case "new":
        // In a side chat, a new chat is another side chat off the same parent.
        if (embedded) {
          const parent = openSession?.sideParentSessionId ?? sideParentSessionId;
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
              setSessionFilter("all");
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
        setGoalScope(composerScopeRef.current);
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
    }
  }

  function openSide(question: string) {
    if (embedded) showAlert(m.side_chat_nested(), "info");
    else if (!openSession || !onOpenSideChat) showAlert(m.side_chat_needs_a_chat(), "info");
    else onOpenSideChat(openSession.id, question);
  }

  /** Adopt a chat from an agent's own CLI into this project, then open it. */
  async function importChat(chat: NativeChat) {
    setSettingsError(null);
    const visit = projectVisitRef.current;
    try {
      const session = await mutImportNativeChat.runAsHeadlessPromise(workspace, projectId, chat, {});
      if (projectVisitRef.current !== visit) return;
      setSessions((current) => [session, ...current.filter((row) => row.id !== session.id)]);
      setSessionFilter("all");
      onActiveSessionChange(session.id, { projectId: session.projectId });
    } catch (err) {
      if (projectVisitRef.current !== visit) return;
      setSettingsError(m.chat_import_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  /** `/goal <text>` sets, `/goal clear` clears, and a bare `/goal` reports what
   * the agent is currently working toward. */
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
    // Declaring the goal before the first message is the natural moment for it,
    // so an empty composer gets a session rather than losing the goal.
    if (!sessionId) {
      if (!canRun || !composerSelection) {
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        sessionId = (await openNewSession(
          composerSelection,
          effectiveCommandPlanMode(planActivation, undefined, planModeOverrideRef.current),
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

  /** Compaction runs in the backend; its progress is the transcript row it
   * publishes over SSE, so only a failure needs a toast. */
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
    // Compacting unarchives the session, so the archived filter would hide it.
    if (sessionFilter === "archived") setSessionFilter("active");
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

  function activateComposerCommand(name: ComposerCommandName, text: string, context: SlashCommandContext) {
    const next = removeSlashCommand(text, context);
    setDraft(next.text);
    setSkillMenuDismissed(true);
    if (runComposerCommand(name)) return;
    composerRef.current?.setText(next.text, next.cursor);
  }

  /** Drop every trace of a session — the local row, the open-thread selection,
   * and the cached transcript. Used on delete (ours or another dashboard's). */
  const forgetSession = useCallback((sessionId: string) => {
    removeCachedSession(sessionId);
    composerStashes.delete(`${stashScope}${sessionId}`);
    composerStashes.delete(`${stashScope}side:${sessionId}`);
    if (prefillScopesRef.current.get(projectId) === `${stashScope}${sessionId}`) prefillScopesRef.current.delete(projectId);
    if (composerScopeRef.current.projectId === projectId
      && composerScopeRef.current.activeId === sessionId
      && composerScopeRef.current.mainView === "chat") {
      // The session is gone — its composer dies with it. Cleared in the same
      // batch as the navigation so the stash cleanup can't resurrect the key.
      setDraft("");
      setAttachments([]);
      setAnnotations([]);
      onActiveSessionChangeRef.current(null, { replace: true });
    }
    workspace.unread.forget(sessionId);
    seenTitles.current.delete(sessionId);
  }, [removeCachedSession, composerStashes, stashScope, projectId, workspace.unread]);

  // Reconcile deletions and title animations after missed session events.
  const syncSessionList = useCallback(async (force = false): Promise<ChatSession[] | null> => {
    // Snapshot BEFORE the fetch: a session created while the request is in
    // flight is absent from the response but also absent here, so it can
    // never be mistaken for deleted (forgetSession tombstones — a false
    // positive would kill a live session for good).
    const visit = projectVisitRef.current;
    if (visit.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return null;
    const before = (queryClient.getQueryData(sessionsOptions.queryKey) ?? []).map((s) => s.id);
    try {
      const response = await queryClient.fetchQuery({ ...sessionsOptions, ...(force ? { staleTime: 0 } : {}) });
      if (projectVisitRef.current !== visit || !isCurrentScope(sessionsOptions.queryKey)) return null;
      const list = response.filter((s) => !deletedSessionIds.has(s.id));
      const ids = new Set(list.map((s) => s.id));
      for (const id of before) if (!ids.has(id)) forgetSession(id);
      seenTitles.current = new Map(list.map((s) => [s.id, s.title]));
      return list;
    } catch {
      return null;
    }
  }, [projectId, isCurrentScope, sessionsOptions, queryClient, deletedSessionIds, forgetSession]);

  const reseedSession = useCallback(
    async (sessionId: string) => {
      if (projectVisitRef.current.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return;
      await Promise.all([
        queryClient.fetchQuery({ ...getChatMessagesQuery(sessionId), staleTime: 0 }),
        syncSessionList(true),
      ]).catch(() => {});
    },
    [projectId, isCurrentScope, sessionsOptions.queryKey, queryClient, getChatMessagesQuery, syncSessionList],
  );

  // Reset everything when the project changes.
  useEffect(() => {
    if (projectId === DEMO_PROJECT_ID) {
      const readDemoSessions = loadReadDemoSessions();
      workspace.unread.mark([DEMO_FIGURE_SESSION_ID, DEMO_LITERATURE_SESSION_ID].filter((sessionId) => !readDemoSessions.has(sessionId)));
    }
    setDemoHintDismissed(false);
    setTitleReveals(new Map());
    seenTitles.current = new Map();
    void syncSessionList();
    const visit = projectVisitRef.current;
    return () => {
      if (projectVisitRef.current === visit) projectVisitRef.current = { projectId };
    };
  }, [projectId, syncSessionList, workspace.unread]);

  useEffect(() => {
    return onChatEvent((ev) => {
      switch (ev.type) {
        case "session": {
          if (ev.session.id === composerScopeRef.current.activeId && ev.session.projectId !== projectId) {
            onActiveSessionChangeRef.current(ev.session.id, { projectId: ev.session.projectId, replace: true });
            return;
          }
          if (ev.session.projectId !== projectId) return;
          if (deletedSessionIds.has(ev.session.id)) return;
          // A generated title landing on a session already on screen is the
          // auto-title arriving — reveal it. A session we've never seen is
          // skipped on purpose: a list load or a newly created row must not
          // animate a title that was simply always there.
          const known = seenTitles.current.has(ev.session.id);
          const changed = seenTitles.current.get(ev.session.id) !== ev.session.title;
          seenTitles.current.set(ev.session.id, ev.session.title);
          if (known && changed && ev.session.titleSource === "generated") {
            setTitleReveals((cur) => {
              const next = new Map(cur);
              next.set(ev.session.id, (cur.get(ev.session.id) ?? 0) + 1);
              return next;
            });
            // Drop the flag once the sweep is over so later remounts don't replay it.
            window.setTimeout(() => {
              setTitleReveals((cur) => {
                if (!cur.has(ev.session.id)) return cur;
                const next = new Map(cur);
                next.delete(ev.session.id);
                return next;
              });
            }, TITLE_REVEAL_CLEAR_MS);
          }
          break;
        }
        case "sessionDeleted":
          forgetSession(ev.sessionId);
          break;
      }
    });
  }, [projectId, onChatEvent, deletedSessionIds, forgetSession]);

  useEffect(() => onChatEvent((event) => {
    if (event.type === "reconnected") void syncSessionList(true);
  }), [onChatEvent, syncSessionList]);

  // Every fork stays loaded; only the branch on screen drives the transcript,
  // the streaming tail, and the pending-permission lookup.
  const allMessages = activeId ? (state.messagesBySession[activeId] ?? NO_MESSAGES) : NO_MESSAGES;
  const activeLeafId = activeId ? (state.activeLeafBySession[activeId] ?? null) : null;
  activeLeafRef.current = activeLeafId;
  const messages = useMemo(() => activePath(allMessages, activeLeafId), [allMessages, activeLeafId]);
  const viewedSessionId = mainView === "chat" ? activeId : null;
  useEffect(() => {
    if (embedded) return;
    workspace.unread.view(viewedSessionId);
    return () => workspace.unread.view(null);
  }, [embedded, viewedSessionId, workspace.unread]);

  const busy = activeId ? state.busySessions.has(activeId) : false;

  // The agent's last model response warmed its prompt cache; past the lifetime it reported,
  // the next message would reread the whole chat at full price, so the composer offers to compact first.
  const contextUsage = openSession?.contextUsage;
  const cacheWarmUntil = (contextUsage?.usedTokens ?? 0) >= COLD_COMPACT_MIN_TOKENS
    && contextUsage?.cacheTtlSecs && contextUsage.cacheWarmedAt
    ? contextUsage.cacheWarmedAt + contextUsage.cacheTtlSecs * 1000
    : null;
  const [cacheCold, setCacheCold] = useState(false);
  useEffect(() => {
    const wait = cacheWarmUntil === null ? null : cacheWarmUntil - Date.now();
    setCacheCold(wait !== null && wait <= 0);
    if (wait === null || wait <= 0) return;
    const timer = window.setTimeout(() => setCacheCold(true), wait);
    return () => window.clearTimeout(timer);
  }, [cacheWarmUntil]);
  const [fullContextSessionId, setFullContextSessionId] = useState<string | null>(null);
  const fullContext = fullContextSessionId === activeId;

  const canFork = !busy && !!activeHarness?.agentReady;
  const hasPendingTailTool = busy && streamTailTool(messages) != null;
  const hasStreamingText = busy && streamTailIsText(messages);
  // Messages the user parked behind the running turn (oldest first), and steers
  // its agent has not read yet. Populated by chat.queued events and the seed
  // snapshot; a parked one runs when its turn ends.
  const queueItems = activeId ? state.queuedBySession[activeId] : undefined;
  const [queued, unreadSteers] = useMemo(() => {
    const items = queueItems ?? [];
    return [
      items.filter((item) => item.dispatchState !== "steering"),
      items.filter((item) => item.dispatchState === "steering"),
    ];
  }, [queueItems]);

  const hasRetryingQueue = queued.some((item) => item.dispatchState === "retrying");
  const nextQueueRetryAt = queued.reduce<number | null>((latest, item) => {
    if (item.dispatchState !== "retrying" || typeof item.nextRetryAt !== "number") return latest;
    return latest === null ? item.nextRetryAt : Math.min(latest, item.nextRetryAt);
  }, null);
  const [queueClock, setQueueClock] = useState(() => Date.now());
  useEffect(() => {
    if (!hasRetryingQueue || nextQueueRetryAt === null) return;
    setQueueClock(Date.now());
    if (nextQueueRetryAt <= Date.now()) return;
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
  // Async questions can await an answer while the agent continues working.
  const awaitingInput = busy && messages.some((message) => message.parts.some(
    (part) => part.type === "prompt" && part.prompt && !part.prompt.resolved && part.prompt.nativeId,
  ));
  const pendingQuestions = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved && (!part.prompt.nativeId || busy),
  )), [messages, busy]);
  const activeSession = openSession;
  const ancestors = embedded || !onOpenDelegate ? [] : delegateAncestors(sessions, activeSession);
  // Once the user writes in a delegate, whether it still reports to its parent is theirs to decide.
  const steeringDelegate = Boolean(activeSession?.delegate?.notifies) && (draft.trim() !== ""
    || messages.some((message) => message.parts.some((part) =>
      (part.type === "steer" || (message.role === "user" && part.type === "text")) && Boolean(part.text) && !part.orx)));
  // Nonce while the open session's title is mid-reveal; undefined = static.
  const activeTitleReveal = activeSession ? titleReveals.get(activeSession.id) : undefined;

  // Shell exchanges don't start a new agent turn or resolve its pending plan.
  const pendingPlan = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i--) {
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

  const knownCommand = useCallback((name: string) => {
    if (bashMode) return false;
    const resolved = resolveComposerCommand(name);
    const command = commands.find((candidate) => candidate.name === canonicalSkillName(resolved ?? name));
    if (!command || command.source !== "command") return !!command;
    // Chip a command only where it would run: plan composes with a prompt, the
    // rest are whole-message commands and are otherwise ordinary prose.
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
    attachment: (id) => attachments.find((attachment) => attachment.id === id),
  }), [knownCommand, commands, bashMode, mentionPaths, attachments, citedInDraft, chatInfo]);

  /** Sent messages keep any command token as prose — it was never intercepted. */
  const transcriptSkills = useMemo(
    () => commands.filter((command) => command.source !== "command"),
    [commands],
  );
  // A submitted plan revision, until its replacement card arrives: hides the
  // outgoing card's strip so it never sits there looking actionable while
  // the model rewrites the plan (the transcript's Working… spinner is the
  // feedback). Cleared when the session's turn ends or a DIFFERENT plan card
  // shows up in the same session — pendingPlan derives from the ACTIVE
  // session, so the replaced check must not fire on a session switch.
  const [revising, setRevising] = useState<{ sessionId: string; promptId: string } | null>(null);
  const revisingPlan = revising && revising.sessionId === activeId ? revising : null;
  useEffect(() => {
    if (!revising) return;
    const stillBusy = state.busySessions.has(revising.sessionId);
    const replaced =
      revising.sessionId === activeId && pendingPlan && pendingPlan.promptId !== revising.promptId;
    if (!stillBusy || replaced) setRevising(null);
  }, [revising, pendingPlan, state.busySessions, activeId]);

  const pendingPermission = useMemo(() => firstPendingPermission(messages), [messages]);
  // Held prompts must be answered before steering the running turn.
  const canSteerTurn =
    busy &&
    !!activeHarness?.supportsSteering &&
    !!activeHarness.agentReady &&
    !pendingPlan &&
    !awaitingInput &&
    !pendingPermission;
  // Enter hands the message to the running turn. Attachments still park (only
  // a full turn builds their on-disk preamble).
  const steering =
    canSteerTurn &&
    cited.attachments.length === 0 &&
    annotations.length === 0;

  // Plan opens are stamped with the session like file opens are. Memoized
  // (along with openFileInSession and respond below) so the memoized Message
  // rows don't all re-render on every streaming tick.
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

  // File opens resolve against the active session's worktree — the agent runs
  // there, so that's where its paths point.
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

  // Drop any unsent composer tweak when switching sessions, so it never bleeds
  // from one session's pickers onto another's. A hidden machine's effects rerun
  // when it is shown again, so only a real session change resets them.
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
    setSessionOverride({});
    setSettingsError(null);
  }, [activeId]);

  // A launch belongs to its new-chat route until the created chat's route takes over, and ends once the user leaves either.
  const launchHere = mainView === "chat" && launch?.projectId === projectId
    && (activeId === launch.sessionId || (activeId === null && !launch.reached));
  if (launch && !launch.left && !launchHere) setLaunch({ ...launch, left: true });
  else if (launch?.sessionId && !launch.reached && activeId === launch.sessionId) setLaunch({ ...launch, reached: true });
  const launching = launch && !launch.left && launchHere ? launch : null;
  const launchingMessage = launching?.message;
  const launchMessages = useMemo(() => launchingMessage ? [launchingMessage] : null, [launchingMessage]);
  // A chat's first turn sets up its checkout before the agent says anything.
  const firstTurnStarting = launching !== null || (busy && allMessages.length === 1);
  const statusLine = firstTurnStarting ? (activeSession?.sideParentSessionId || sideParentSessionId ? m.chat_starting() : m.chat_setting_up_worktree())
    : busy && !awaitingInput && !hasPendingTailTool && !hasStreamingText ? m.chat_thinking() : null;
  const statusLineRef = useRef<HTMLDivElement>(null);
  /** Finds the message a send just added, and keeps finding it as the server's copy replaces the local one. */
  const sentTail = () => {
    let sent: string | null = null;
    return (started: boolean) => {
      const bubble = [...threadInnerRef.current?.querySelectorAll(".msg-user") ?? []].at(-1);
      const row = bubble?.closest<HTMLElement>("[data-message-id]");
      if (!bubble || !row) return null;
      // Only the local copy starts a rise; after that, only a row with the same text, never another chat's prompt.
      if (started ? bubble.textContent !== sent : !row.dataset.messageId?.startsWith(LOCAL_PREFIX)) return null;
      sent = bubble.textContent;
      const status = statusLineRef.current;
      return { rising: status ? [row, status] : [row], fading: status };
    };
  };

  // Opening a session or returning from settings starts pinned at the latest messages.
  const threadMounted = launching !== null || (mainView === "chat" && (messages.length > 0 || busy));

  // Keyed by project so a switch never shows another project's prompts; a
  // harness or model switch keeps them, and only a failed harness is retried.
  const starterHarness = composerSelection?.harness ?? null;
  const starterModel = composerSelection?.model ?? null;
  const historyError = !historyQuery.data ? historyQuery.error : null;
  // A chat without a project has no project to suggest a start from.
  const starterVisible = mainView === "chat" && !embedded && !threadMounted && !contentLoading && !contentError && !historyLoading && !historyError && !currentProject?.scratch;
  // A new project stays one after the user names it, until it has a chat or they open another; any other empty project is an ordinary one.
  const newProjectId = useRef<string | undefined>(undefined);
  if (currentProject?.unnamed) newProjectId.current = currentProject.id;
  else if (activeId || newProjectId.current !== currentProject?.id) newProjectId.current = undefined;
  const draftProject = !embedded && !activeId && !launching && currentProject?.scratch && newProjectId.current === currentProject.id && (sessionsLoaded ? sessions.length === 0 : currentProject.unnamed) ? currentProject : undefined;
  const starterQuery = useQuery({
    ...getProjectStarterPromptsQuery(projectId, starterHarness ?? "claude-code", starterModel, getLocale(), composerSelection?.profile ?? null),
    enabled: starterVisible && starterHarness !== null,
    subscribed: starterVisible && starterHarness !== null,
  });
  const starterPrompts = !starterVisible ? null
    : starterQuery.data?.blank ? blankStarterPrompts()
      : (starterQuery.data?.prompts ?? null);
  const starterLoading = starterVisible && starterHarness !== null && starterQuery.isPending;
  // The demo project is the only surface that isn't a user-created project.
  const telemetrySurface: FirstActionSurface =
    projectId === DEMO_PROJECT_ID ? "demo" : "project";
  const applyStarterPrompt = (prompt: string) => {
    setSkillMenuDismissed(false);
    composerRef.current?.setText(prompt, prompt.length);
  };
  // Seeds without taking focus; focus may still belong to the welcome dialog.
  // Declared after the stash-restore effect so `current` below is the scope's
  // just-restored draft.
  useEffect(() => {
    if (!composerPrefill) return;
    setDraft((current) => current || composerPrefill);
    setSkillMenuDismissed(false);
    setComposerCursor(composerPrefill.length);
  }, [composerPrefill]);
  const requestNewChatFocus = useComposerFocus(
    composerRef,
    composerFocusNonce,
    mainView === "chat" && !contentLoading && !contentError && !historyLoading,
    projectId,
    activeId,
  );
  const demoHintId = useId();
  const unconfirmedSendId = useId();
  const demoHintVisible =
    projectId === DEMO_PROJECT_ID && draft === DEMO_RUN_EXPERIMENT_PROMPT && !demoHintDismissed;
  const updateTranscriptBottom = useCallback((el: HTMLDivElement) => {
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = distance < 60;
    // Wheels, keys, focus moves and screen readers scroll unannounced; only the virtualizer's own scrolls are recorded.
    const programmatic = programmaticScroll.current !== null && Math.abs(el.scrollTop - programmaticScroll.current) <= 1;
    const movedUp = el.scrollTop < lastTranscriptTop.current;
    // Chromium can reset the offset while the pane resizes; that is no user scroll, and the resize re-pins.
    const size = `${el.clientWidth}x${el.clientHeight}`;
    const resized = lastTranscriptSize.current !== "" && size !== lastTranscriptSize.current;
    programmaticScroll.current = null;
    lastTranscriptTop.current = el.scrollTop;
    lastTranscriptSize.current = size;
    // Trackpads scroll a pixel at a time, so any upward scroll lets go before the next resize re-pins it.
    if (!programmatic && !resized) stickToBottom.current = distance <= 1 || (atBottom && !movedUp);
    setTranscriptAtBottom(atBottom);
  }, []);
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
    if (!el || !inner) return;
    // Virtual rows anchor their own growth; viewport and footer changes need the same pin.
    const observer = new ResizeObserver(() => {
      if (stickToBottom.current) scrollToEndRef.current?.();
      // Disclosure animation must not re-pin while its first frames remain near the bottom.
      else setTranscriptAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 60);
    });
    observer.observe(el);
    observer.observe(inner);
    return () => observer.disconnect();
  }, [threadMounted]);

  const scrollToTranscriptBottom = useCallback((event: ReactMouseEvent<HTMLButtonElement>) => {
    event.currentTarget.blur();
    pinTranscriptToBottom();
  }, [pinTranscriptToBottom]);

  /** `queue` (the ⌘/Ctrl+Enter chord) parks the message even on a harness that steers. */
  async function send({ queue = false, starter, takeoverConfirmed = false }: { queue?: boolean; starter?: string; takeoverConfirmed?: boolean } = {}) {
    if (switchingAgent) return;
    // Slash tokens stay in the wire form: the server resolves every selected
    // skill and supplies this exact message as their shared request context.
    const originalText = (starter ?? draft).trim();
    const composerCommand = starter === undefined
      ? parseComposerCommand(originalText, planActivation)
      : null;
    const goalCommand = composerCommand?.name === "goal";
    if (goalCommand && !composerCommand.prompt) {
      setDraft("");
      setSkillMenuDismissed(false);
      setGoalScope(composerScopeRef.current);
      return;
    }
    if ((goalCommand || goalArmed)
      && /^(clear|none|off)$/i.test(goalCommand ? composerCommand.prompt : originalText)) {
      setDraft("");
      setGoalScope(null);
      await setGoal("clear");
      return;
    }
    if (composerCommand && composerCommand.name !== "plan" && !goalCommand) {
      setDraft(takesArgument(composerCommand.name) ? "" : composerCommand.prompt);
      setSkillMenuDismissed(false);
      runComposerCommand(composerCommand.name, composerCommand.prompt);
      return;
    }
    if (imageInputBlocked) return;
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
        onConfirm: () => void send({ queue, starter, takeoverConfirmed: true }),
      });
      return;
    }
    const planRequested = composerCommand?.name === "plan";
    const goalRequested = (goalCommand || goalArmed);
    const toggledPlanMode = !planActive;
    const independentPlanMode = effectiveCommandPlanMode(
      acpMode ? undefined : planActivation,
      planRequested ? toggledPlanMode : undefined,
      planModeOverrideRef.current,
    );
    const planPermissionMode = planRequested && activeHarness?.id === "claude-code"
      ? toggledPlanMode ? "plan" : "auto"
      : undefined;
    // Attachments travel in the order the text cites them.
    const sending = citedAttachments(composerCommand ? composerCommand.prompt : originalText, attachments);
    const { text } = sending;
    const pending = sending.attachments;
    const attachmentsAtSend = attachments;
    const pendingAnnotations = annotations;
    const wireAnnotations = pendingAnnotations.map((annotation) => ({
      text: annotation.text,
    }));
    const turnSignature = JSON.stringify({
      text,
      goal: goalRequested ? text : undefined,
      plan: planRequested,
      images: pending.map((attachment) => ({
        mediaType: attachment.mediaType,
        name: attachment.name,
        dataUrl: attachment.dataUrl,
      })),
      annotations: wireAnnotations,
    });
    const retry = pendingClientTurn.current?.signature === turnSignature ? pendingClientTurn.current : null;
    const sourceProjectId = projectId;
    const sourceView = mainView;
    let sourceSessionId = activeId;
    let sourceStashKey = stashKey;
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return composerMountedRef.current && isCurrentScope(sessionsOptions.queryKey) && current.projectId === sourceProjectId
        && current.activeId === sourceSessionId
        && current.mainView === sourceView;
    };
    let failedTurn: ComposerStash["pendingClientTurn"] = null;
    const restoreComposer = (unconfirmedSend: string | null = null) => {
      if (!isCurrentScope(sessionsOptions.queryKey)
        || (sourceSessionId && deletedSessionIds.has(sourceSessionId))
        || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
      const restore = mountedComposers.get(sourceStashKey);
      const failed = {
        draft: goalArmed && !goalCommand && (!restore || !inSourceScope()) ? `/goal ${starter ?? draft}` : starter ?? draft,
        attachments: pending,
        annotations: pendingAnnotations.map(({ range: _range, ...annotation }) => annotation),
        unconfirmedSend,
        pendingClientTurn: unconfirmedSend === null || failedTurn?.invalidated ? null : failedTurn,
      };
      if (restore) {
        restore(failed);
        if (goalRequested && inSourceScope()) setGoalScope(composerScopeRef.current);
      } else {
        const merged = mergeFailedComposer(composerStashes.get(sourceStashKey) ?? EMPTY_COMPOSER_STASH, failed);
        const stashed = composerStashContent(merged, null);
        if (stashed) composerStashes.set(sourceStashKey, stashed);
      }
    };
    if (planRequested && !text && pending.length === 0 && pendingAnnotations.length === 0) {
      composerLiveRef.current = { ...composerLiveRef.current, draft: "" };
      setDraft("");
      setSkillMenuDismissed(false);
      try {
        if (activeHarness?.id === "claude-code") {
          setPermissionMode(toggledPlanMode ? "plan" : "auto");
        } else if (planActivation === "command") {
          await setIndependentPlanMode(toggledPlanMode);
        } else {
          throw new Error(m.chat_selected_harness_unavailable());
        }
      } catch {
        setSettingsError(m.chat_toggle_plan_failed());
        restoreComposer();
      }
      return;
    }
    if (planRequested && acpMode && !retry) {
      try {
        await setIndependentPlanMode(toggledPlanMode);
      } catch {
        if (inSourceScope()) setSettingsError(m.chat_toggle_plan_failed());
        return;
      }
    }
    const effective = composerSelection
      ? {
        ...composerSelection,
        ...(planPermissionMode ? { permissionMode: planPermissionMode } : {}),
      }
      : null;
    if (planPermissionMode && !retry) setPermissionMode(planPermissionMode);
    let planCommandMutation: number | null = null;
    const previousPlanModeOverride = planModeOverrideRef.current;
    if (planRequested && !acpMode && planActivation === "command" && !retry) {
      planCommandMutation = ++planMutationSeq.current;
      planModeOverrideRef.current = toggledPlanMode;
      setPlanModeOverride(toggledPlanMode);
    }
    const clearFailedPlanCommand = () => {
      if (!inSourceScope() || planCommandMutation === null
        || planMutationSeq.current !== planCommandMutation) return;
      planModeOverrideRef.current = previousPlanModeOverride;
      setPlanModeOverride(previousPlanModeOverride);
    };
    if ((!text && pending.length === 0 && pendingAnnotations.length === 0) || (goalRequested && !text)) return;
    const persistMessageGoal = async (sessionId: string) => {
      if (!goalRequested) return;
      const session = await patchChatSession(sessionId, { goal: text });
      setSessions((current) => current.map((candidate) => candidate.id === session.id ? session : candidate));
    };
    const clientTurnId = retry?.id ?? `ct_${crypto.randomUUID()}`;
    const takeover = openSession && effective && (effective.harness !== openSession.harness
      || (effective.profile ?? null) !== (openSession.profile ?? null)) ? effective : undefined;
    const mode = retry ? retry.mode : busy && steering && !queue && !takeover && !planRequested && !goalRequested ? "steer" : null;
    // The compaction holds the turn, so the message parks behind it and runs on the compacted chat.
    const compactFirst = autoCompactOffered && !fullContext && !retry && !takeover;
    const turnOpts = retry?.options ?? (effective ? {
      agent: takeover,
      model: effective.model,
      serviceTier: effective.serviceTier,
      permissionMode: effective.permissionMode,
      // A persisted plan toggle must reach the running turn's settings check.
      planMode: busy && planActivation === "command" ? (independentPlanMode ?? openSession?.planMode) : independentPlanMode,
      reasoningLevel: effective.reasoningLevel,
    } : {});
    pendingClientTurn.current = { signature: turnSignature, id: clientTurnId, mode, options: turnOpts };
    failedTurn = pendingClientTurn.current;
    const finishSentMessage = () => {
      if (inSourceScope()) {
        if (turnOpts.agent) setSessionOverride({});
        setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
        setFullContextSessionId(null);
        if (retry) {
          setUnconfirmedSend(null);
          composerLiveRef.current = { ...composerLiveRef.current, unconfirmedSend: null };
        }
        if (goalRequested) setGoalScope(null);
      }
      if (pendingClientTurn.current?.id === clientTurnId) {
        pendingClientTurn.current = null;
        if (inSourceScope() && composerLiveRef.current.pendingClientTurn?.id === clientTurnId) {
          composerLiveRef.current = { ...composerLiveRef.current, pendingClientTurn: null };
        }
      }
    };
    const clearComposer = () => {
      const live = composerLiveRef.current;
      composerLiveRef.current = {
        ...live,
        draft: live.draft === draft ? "" : live.draft,
        attachments: live.attachments === attachmentsAtSend ? [] : live.attachments,
        annotations: live.annotations === pendingAnnotations ? [] : live.annotations,
      };
      setDraft((current) => current === draft ? "" : current);
      setAttachments((current) => current === attachmentsAtSend ? [] : current);
      setAnnotations((current) => current === pendingAnnotations ? [] : current);
      setAttachError(null);
      setImageRefusedFor(null);
    };
    if (busy || turnOpts.agent || compactFirst) {
      // A turn is already running. Steering hands the message to it now, and
      // the delivered text comes back inline on the assistant message. Parking
      // (no steering support, or the queue chord) instead runs it when the turn
      // ends: the server enqueues it and echoes chat.queued to render the chip
      // — no optimistic transcript bubble, since it hasn't run yet. A takeover
      // parks at the head of the queue and stops the turn.
      if (!activeId || !activeHarness?.agentReady) {
        clearFailedPlanCommand();
        return;
      }
      const sid = activeId;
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
      clearComposer();
      // A takeover keeps its pick until the server takes it, so a retry goes to the same agent.
      if (inSourceScope() && !turnOpts.agent) setSessionOverride({});
      const images: ChatImageAttachment[] = pending.map((a) => ({
        mediaType: a.mediaType,
        dataBase64: a.dataUrl.slice(a.dataUrl.indexOf(",") + 1),
        name: a.name,
      }));
      let submitted = false as boolean;
      try {
        const sendBusy = async () => {
          if (compactFirst) {
            const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, sid, {});
            dispatch({ type: "upsertMessage", sessionId: sid, message, onlyIfMissing: true });
            // Compacting unarchives the session, so the archived filter would hide it.
            if (inSourceScope() && sessionFilter === "archived") setSessionFilter("active");
          }
          await persistMessageGoal(sid);
          submitted = true;
          return sendChatMessage(
            sid,
            text,
            turnOpts,
            images.length ? images : undefined,
            wireAnnotations,
            clientTurnId,
            mode ?? undefined,
          );
        };
        const response = await queueSessionMutation(sendBusy);
        if (response.turn?.existing) await reseedSession(sid);
        finishSentMessage();
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        const unconfirmed = submitted && !(err instanceof RejectedResponseError);
        if (unconfirmed) {
          const accepted = await getChatSubmission(sid, clientTurnId).then((result) => result.accepted).catch(() => false);
          if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
            || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
          if (accepted) {
            finishSentMessage();
            await reseedSession(sid).catch(() => {});
            return;
          }
        }
        clearFailedPlanCommand();
        restoreComposer(unconfirmed ? msg : null);
        if (isCurrentScope(sessionsOptions.queryKey) && !deletedSessionIds.has(sid)
          && (!sideParentSessionId || !deletedSessionIds.has(sideParentSessionId)) && !unconfirmed) {
          dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(msg) }) });
        }
      }
      return;
    }
    if (!canRun) {
      clearFailedPlanCommand();
      if (activeHarness?.agentReady) setModelPickerRequest((request) => request + 1);
      return;
    }
    // `composerSelection` already resolves to the open session's settings (+ any
    // unsent tweak) or, for a new session, the global preference.
    if (!effective) {
      clearFailedPlanCommand();
      return;
    }
    let sid = activeId;
    let submitted = false as boolean;
    try {
      // Clear before the first await — once the scope can move, a stash
      // cleanup must never see the sent text still in the composer. Failure
      // paths below restore it via restoreComposer().
      clearComposer();
      preparingSend.current = true;
      try {
        if (!sid) {
          riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
          const launchMessage = optimisticUserMessage({
            text: text || m.chat_asked_about_selection(),
            attachments: pending.map((a) => ({ url: a.dataUrl, mediaType: a.mediaType, name: a.name })),
            annotations: pendingAnnotations,
          }, null);
          setLaunch({ projectId, sessionId: null, message: launchMessage });
          const session = await openNewSession(effective, independentPlanMode, launchMessage);
          sid = session.id;
          sourceSessionId = session.id;
          sourceStashKey = `${stashScope}${embedded ? `side:${session.id}` : session.id}`;
        }
        if (!isCurrentScope(sessionsOptions.queryKey)) return;
        const historySid = sid;
        const history = getChatMessagesQuery(historySid);
        // Join pending repair even when it has published an intermediate snapshot. A live invalidation
        // (e.g. SSE reconnect) can cancel the joined read; retrying joins its replacement or reads the cache.
        const awaitHistory = (): Promise<unknown> => queryClient.fetchQuery({
          ...history,
          ...(queryClient.getQueryState(history.queryKey)?.fetchStatus === "fetching" ? { staleTime: 0 } : {}),
        }).catch((cause: unknown) => {
          if (cause instanceof CancelledError && isCurrentScope(sessionsOptions.queryKey) && !deletedSessionIds.has(historySid)) return awaitHistory();
          throw cause;
        });
        await awaitHistory();
      } finally {
        preparingSend.current = false;
        // Same tick as the optimistic message below, so the handoff never paints between them.
        setLaunch(null);
      }
      if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
        || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
      if (!(retry && mode === "steer")) {
        if (activeId !== null && inSourceScope()) riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
        dispatch({
          type: "optimisticUser",
          sessionId: sid,
          text: text || m.chat_asked_about_selection(),
          attachments: pending.map((a) => ({ url: a.dataUrl, mediaType: a.mediaType, name: a.name })),
          annotations: pendingAnnotations,
        });
        dispatch({ type: "busy", sessionId: sid, busy: true });
      }
      if (inSourceScope()) pinTranscriptToBottom();
      // The session being sent to is never archived after this turn (new ones
      // start active; existing ones are unarchived server-side by activity) —
      // leave the Archived-only view so its row stays visible.
      if (inSourceScope() && sessionFilter === "archived") setSessionFilter("active");
      // A takeover parked above, so `effective.harness` is the target session's
      // and these overrides are valid — the backend persists them as the
      // session's sticky settings. Clear the unsent tweak now.
      if (inSourceScope()) setSessionOverride({});
      const images: ChatImageAttachment[] = pending.map((a) => ({
        mediaType: a.mediaType,
        dataBase64: a.dataUrl.slice(a.dataUrl.indexOf(",") + 1),
        name: a.name,
      }));
      const targetSessionId = sid;
      if (!targetSessionId) throw new Error(m.chat_session_not_created());
      const sendTurn = async () => {
        await persistMessageGoal(targetSessionId);
        submitted = true;
        return sendChatMessage(
          targetSessionId,
          text,
          turnOpts,
          images.length ? images : undefined,
          wireAnnotations,
          clientTurnId,
          mode ?? undefined,
        );
      };
      const response = await queueSessionMutation(sendTurn);
      if (response.turn?.existing) await reseedSession(targetSessionId);
      finishSentMessage();
    } catch (err) {
      if (!isCurrentScope(sessionsOptions.queryKey)) return;
      if (!sid) {
        restoreComposer();
        clearFailedPlanCommand();
        const msg = err instanceof Error ? err.message : String(err);
        showAlert(m.chat_message_not_sent({ error: ltr(msg) }), "error");
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)) return;
      const unconfirmed = submitted && !(err instanceof RejectedResponseError);
      if (unconfirmed) {
        const accepted = await getChatSubmission(sid, clientTurnId).then((result) => result.accepted).catch(() => false);
        if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
          || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
        if (accepted) {
          finishSentMessage();
          await reseedSession(sid).catch(() => {});
          return;
        }
      }
      restoreComposer(unconfirmed ? msg : null);
      clearFailedPlanCommand();
      if (submitted) await reseedSession(sid).catch(() => {});
      else dispatch({ type: "busy", sessionId: sid, busy: false });
      if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
        || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
      if (!unconfirmed) dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(msg) }) });
    }
  }

  /** Create the session a first message (or `!` command) lands in and open it. */
  async function openNewSession(selection: ModelSelection, planMode: boolean | undefined, launchMessage?: ChatMessage) {
    const scope = composerScopeRef.current;
    const visit = projectVisitRef.current;
    const session = sideParentSessionId
      ? await mutOpenSideChat.runAsHeadlessPromise(workspace, sideParentSessionId, selection, {})
      : await mutCreateChatSession.runAsHeadlessPromise(workspace, projectId, selection.harness, {
        profile: selection.profile,
        model: selection.model,
        serviceTier: selection.serviceTier,
        permissionMode: selection.permissionMode,
        planMode,
        reasoningLevel: selection.reasoningLevel,
        disabledLitSources: draftLitSources ?? undefined,
      }, {});
    setLitDraft({ projectId, disabled: null });
    if (sideParentSessionId && draftLitSources !== null) {
      await mutSetChatLitSources.runAsHeadlessPromise(workspace, session.id, draftLitSources, {});
    }
    // A chat without a project can land in a scratch project of its own.
    const here = session.projectId === projectId;
    if (here && isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit) {
      setSessions((cur) => [session, ...cur.filter((row) => row.id !== session.id)]);
      if (!queryClient.getQueryData(sessionsOptions.queryKey)) void syncSessionList(true);
    }
    if (isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit && composerScopeRef.current === scope) {
      // Synchronous, so no frame shows the new route without the launch it continues.
      if (launchMessage) flushSync(() => setLaunch((current) => current?.message === launchMessage ? { ...current, sessionId: session.id } : current));
      onActiveSessionChangeRef.current(session.id, { replace: true, projectId: session.projectId, launching: Boolean(launchMessage) });
      composerScopeRef.current = { ...scope, activeId: session.id };
    }
    return session;
  }

  function exitBashMode() {
    const next = withoutBashPrefix(draft);
    composerRef.current?.setText(next, next.length);
  }

  /** Enter in bash mode: run the command where the agent works and show the
   * exchange on the branch. A new chat gets its session first, as send() does. */
  async function runShell() {
    if (switchingAgent) return;
    const command = shellCommand;
    if (!command) return;
    setSettingsError(null);
    if (busy) {
      setSettingsError(m.chat_bash_busy());
      return;
    }
    const originalDraft = draft;
    const sourceScope = composerScopeRef.current;
    let sourceSessionId = activeId;
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return current.projectId === sourceScope.projectId
        && current.activeId === sourceSessionId
        && current.mainView === sourceScope.mainView;
    };
    const restoreDraft = () => {
      if (!inSourceScope()) return;
      setDraft((value) => value || originalDraft);
    };
    setDraft("");
    setSkillMenuDismissed(false);
    let sid = activeId;
    if (!sid) {
      if (!canRun || !composerSelection) {
        restoreDraft();
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        const planMode = effectiveCommandPlanMode(
          planActivation,
          undefined,
          planModeOverrideRef.current,
        );
        sid = (await openNewSession(composerSelection, planMode)).id;
        sourceSessionId = sid;
        if (inSourceScope()) setSessionOverride({});
      } catch (err) {
        restoreDraft();
        const detail = err instanceof Error ? err.message : String(err);
        if (inSourceScope()) setSettingsError(m.chat_bash_failed({ error: ltr(detail) }));
        return;
      }
    }
    if (inSourceScope() && sessionFilter === "archived") setSessionFilter("active");
    const localId = `${LOCAL_PREFIX}shell-${Date.now()}`;
    dispatch({ type: "localShell", sessionId: sid, id: localId, command });
    if (inSourceScope()) pinTranscriptToBottom();
    try {
      const { message } = await mutRunShellCommand.runAsHeadlessPromise(workspace, sid, command, {});
      dispatch({ type: "upsertMessage", sessionId: sid, message });
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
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
    mutInterruptChat.runWithOptions(workspace, activeId, {
      onError: (error) => setSettingsError(m.chat_stop_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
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
  const usage = useQuery(getUsageQuery()).data;
  const accountOf = (entry: { harness: string; profile?: string | null }) =>
    activeHarness && entry.harness === activeHarness.id && (entry.profile ?? null) === (activeHarness.profile?.id ?? null);
  const usageLimit = usage?.limits?.find(accountOf);
  const limitTimerStopped = openSession?.limitTimerStopped ?? false;

  // A compaction holds the turn slot, so the message sent during it waits only on that and reads like a steer.
  // A finished one still counts until the queue drains, unless a usage limit holds the queue.
  const compaction = messages.at(-1)?.parts.find((part) => part.tool === "compacted")?.state?.status;
  const compacting = compaction === "running" || (compaction === "completed" && !usageLimit && !limitTimerStopped);
  const sentBehindCompaction = compacting && queued[0] && (queued[0].dispatchState ?? "queued") === "queued" ? queued[0] : null;
  const parked = sentBehindCompaction ? queued.slice(1) : queued;
  const pendingSent = sentBehindCompaction ? [sentBehindCompaction, ...unreadSteers] : unreadSteers;
  const firstBlockedQueueIndex = parked.findIndex((item) => item.dispatchState === "blocked");

  const composerSignedOut = activeHarness?.authState === "needsLogin" && (activeHarness.id !== "claude-code" || Boolean(activeHarness.profile) || activeHarness.loginEligible);
  const signedOutTurn = composerSignedOut && messages.at(-1)?.parts.find((part) => part.id === "turn-recovery" && isSignInFailure(part));
  const signInTurn = signedOutTurn ? signedOutTurn.state?.input : undefined;
  const signInRecovery = parseRecoveryAction(signInTurn?.recoveryAction);
  // Without a sign-in here, the composer keeps the agent's note and its command.
  const composerSignIn = composerSignedOut ? signIn(activeHarness, () => {
    if (signInTurn?.turnId && (signInRecovery === "retry" || signInRecovery === "continue")) {
      void recoverFailedTurn(signInTurn.turnId, signInRecovery);
    }
  }) : undefined;
  /** The agent or account a failure ran on; a failure saved before it was named is the chat's own. */
  const failedAgent = (input: FailureInput) => input.harness
    ? selectionHarness(harnesses, { harness: input.harness, profile: input.profile ?? null }) ?? (input.harness === activeHarness?.id ? activeHarness : undefined)
    : activeHarness;
  const failureActions: FailureActions | undefined = activeHarness && {
    agent: failedAgent,
    fix: (cause, input) => {
      if (cause === "sign_in") {
        const agent = failedAgent(input);
        const action = parseRecoveryAction(input.recoveryAction);
        // A ready agent may still hold the token the turn saw rejected, so Sign in stays beside Retry.
        if (agent && harnessKey(agent) === harnessKey(activeHarness) && composerSignIn) return undefined;
        return signIn(agent, () => { if (input.turnId && (action === "retry" || action === "continue")) void recoverFailedTurn(input.turnId, action); });
      }
      if (cause === "model_unavailable") return () => setModelPickerRequest((request) => request + 1);
      if (cause === "context_full" && activeHarness.supportsCompaction) return () => void compactSession();
      return undefined;
    },
  };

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

  /** Show a different fork. The server descends to that branch's newest tip and
   * echoes the real leaf back over chat.branch. */
  const selectBranch = useCallback(
    (leafId: string) => {
      // Moving the branch pointer out from under a running turn would land that
      // turn's reply on whichever branch the pointer stopped at.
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
    if (focusedMessage?.sessionId !== activeId || !focusedMessage.partId) return;
    const message = allMessages.find((message) => message.id === focusedMessage.messageId);
    return message && findPartById(message.parts, focusedMessage.partId);
  }, [focusedMessage, activeId, allMessages]);
  /** Deliver a card answer; resolves `false` when delivery failed (so a
   * caller can e.g. restore a consumed draft). Stable per session so the
   * memoized Message rows don't re-render on unrelated state changes. */
  const allMessagesRef = useRef(allMessages);
  allMessagesRef.current = allMessages;
  const respond = useCallback(
    (answer: PromptAnswer): Promise<boolean> => {
      if (!activeId) return Promise.resolve(false);
      const deliver = () => mutRespondChat.runAsHeadlessPromise(workspace, { id: activeId, projectId }, answer, {}).then(() => true, (error: unknown) => {
        showAlert(error instanceof Error ? error.message : String(error), "error");
        return false;
      });
      // An end-turn Claude approval resumes under bypass permissions.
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

  const questions = useQuestions(activeId, pendingQuestions, respond);
  const asking = questions.part !== null;
  const autoCompactOffered = cacheCold && !busy && !asking && !bashMode && !!activeHarness?.supportsCompaction;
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
    if (!focusedMessage?.query || !focusedMessage.partId || focusedMessage.sessionId !== activeId) return;
    const root = threadRef.current?.closest(".chat-pane")?.querySelector<HTMLElement>(`.chat-prompt-questions [data-part-id="${CSS.escape(focusedMessage.partId)}"]`);
    if (!root || !("highlights" in CSS) || typeof Highlight === "undefined") return;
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

  function steerQueued(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutSteerQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_steer_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  useHotkey("Escape", () => {
    if (commandRegion() !== (embedded ? "right" : "left")) return;
    stop();
    composerRef.current?.focus();
  }, { enabled: busy && mainView === "chat", preventDefault: true, stopPropagation: false, conflictBehavior: "allow" });

  function setArchived(session: ChatSession, archived: boolean, working: boolean, machine: SidebarMachine | null = null) {
    const target = machine?.workspace ?? workspace;
    if (!archived || !working) {
      mutPatchChatSession.run(target, session, { archived });
      return;
    }
    showConfirmDialog({
      title: m.chat_inbox_stop_done_title(),
      description: m.chat_inbox_stop_done_description(),
      confirmLabel: m.chat_inbox_stop_done_confirm(),
      destructive: true,
      onCancel: "close",
      onConfirm: async () => {
        await mutPatchChatSession.runAsHeadlessPromise(target, session, "stop-and-archive", {});
      },
    });
  }

  function stopNotifyingParent(session: ChatSession) {
    mutPatchChatSession.run(workspace, session, { notifyParent: false });
  }

  function rename(session: ChatSession, title: string, machine: SidebarMachine | null = null) {
    mutPatchChatSession.run(machine?.workspace ?? workspace, session, { title });
  }

  function removeSession(session: ChatSession, machine: SidebarMachine | null = null) {
    const target = machine?.workspace ?? workspace;
    const title = session.title?.trim() || m.chat_untitled();
    const unnamed = (machine?.projects ?? sidebarProjects).find((project) => project.id === session.projectId)?.unnamed;
    const siblings = queryClient.getQueryData(target.queries.listChatSessionsQuery(session.projectId).queryKey)?.filter((row) => row.id !== session.id && !row.sideParentSessionId);
    // The last chat of an unnamed project takes the project with it.
    const lastOfUnnamed = unnamed && !siblings?.length;
    showConfirmDialog({
      title: m.chat_panel_delete(),
      description: lastOfUnnamed
        ? m.chat_delete_scratch_session_confirm({ title: autoDir(title) })
        : m.chat_delete_session_confirm({ title: autoDir(title) }),
      confirmLabel: m.chat_panel_delete(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => {
        const active = !machine && session.id === activeId;
        if (active && !lastOfUnnamed) onActiveSessionChangeRef.current(null, { replace: true });
        mutDeleteChatSession.runWithOptions(target, session, { onSuccessData: () => {
          // Another machine's chat leaves its caches through that machine's own `chat.session.deleted`.
          if (!machine) forgetSession(session.id);
          if (!lastOfUnnamed) return;
          target.setScopedQueryData(target.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          target.invalidation.removeProject(session.projectId);
          if (active) void navigate({ to: "/projects", replace: true });
        } });
      },
    });
  }

  const startProjectTask = useCallback(() => {
    setSessionFilter("active");
    requestNewChatFocus(projectId);
    onActiveSessionChange(null);
  }, [onActiveSessionChange, projectId, requestNewChatFocus]);
  /** A new chat without a project gets a scratch project of its own. */
  const startScratchChat = useCallback(async () => {
    try {
      const project = await mutCreateScratchProject.runAsHeadlessPromise(workspace, {});
      setSessionFilter("active");
      requestNewChatFocus(project.id);
      onActiveSessionChange(null, { projectId: project.id });
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  }, [onActiveSessionChange, workspace, requestNewChatFocus]);
  /** A new chat in `target`; an unnamed project holds one chat, so it gets a new project instead. */
  const startChatIn = useCallback((target: string) => {
    if (sidebarProjects.find((project) => project.id === target)?.unnamed) return void startScratchChat();
    setSessionFilter("active");
    requestNewChatFocus(target);
    onActiveSessionChange(null, { projectId: target });
  }, [onActiveSessionChange, sidebarProjects, startScratchChat, requestNewChatFocus]);
  /** The sidebar's New chat goes where work happened last. */
  const startNewTask = useCallback(async () => {
    try {
      const activity = await queryClient.fetchQuery({ ...listProjectActivityQuery(), staleTime: 0 });
      const latest = activity.reduce<(typeof activity)[number] | undefined>((current, item) =>
        !current || item.lastActivityAt > current.lastActivityAt ? item : current, undefined);
      startChatIn(latest?.projectId ?? projectId);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  }, [projectId, startChatIn, queryClient, listProjectActivityQuery]);

  const openSpawnedSession = useCallback(
    async (sessionId: string) => {
      const visit = projectVisitRef.current;
      const scope = composerScopeRef.current;
      try {
        const session = await getChatSession(sessionId);
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        setSessionFilter("all");
        onActiveSessionChange(sessionId, { projectId: session.projectId });
      } catch (error) {
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        showAlert(error instanceof Error ? error.message : String(error), "error");
      }
    },
    [onActiveSessionChange, getChatSession],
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

  const sessionWaiting = (session: ChatSession) => session.id === activeId && historyQuery.data
    ? hasPendingInput(messages, busy) : session.awaitingInput === true;
  const sessionBusy = (project: Project, session: ChatSession) => project.id === projectId ? state.busySessions.has(session.id) : session.busy;
  const sidebarRowKey = (row: SidebarRow) => row.kind === "chat" ? row.session.id
    : row.kind === "inbox" || row.kind === "done" ? row.machine ? `${row.machine.id}\0${row.session.id}` : row.session.id
    : row.kind === "machine" ? `machine:${row.machine.id}`
    : row.kind === "section" ? `section:${row.section}` : row.kind === "spacer" ? row.kind
    : row.kind === "status" ? `status:${row.project.id}:${row.empty ?? ""}` : `${row.kind}:${sidebarGroup(row.project)}`;
  const sidebarRows: SidebarRow[] = [];
  const projectSessions = (project: Project) => project.id === projectId ? sessions : projectSessionsQueries[queriedProjects.indexOf(project)].data ?? EMPTY_SESSIONS;
  if (sidebarGrouping === "projects") {
    shownUnnamed
      .flatMap((project) => projectSessions(project).map((session) => ({ project, session })))
      .filter(({ session }) => !session.sideParentSessionId && !session.delegate && (matchesFilter(sessionFilter, session.archived) || session.id === activeId))
      .sort((a, b) => b.session.updatedAt - a.session.updatedAt)
      .forEach(({ project, session }) => sidebarRows.push({ kind: "chat", project, session }));
    if (unnamedProjects.length > 6) sidebarRows.push({ kind: "more", project: unnamedProjects[0] });
    shownUnnamed.forEach((project) => {
      const query = projectSessionsQueries[queriedProjects.indexOf(project)];
      if (query.error && !projectSessions(project).length) sidebarRows.push({ kind: "status", project, pending: false, error: true, retry: () => void query.refetch() });
    });
  }
  if (sidebarGrouping === "projects") shownProjects.forEach((project) => {
    const group = sidebarGroup(project);
    const query = projectSessionsQueries[queriedProjects.indexOf(project)];
    const matching = projectSessions(project)
      .filter((session) => !session.sideParentSessionId && !session.delegate && (matchesFilter(sessionFilter, session.archived) || session.id === activeId))
      .sort((a, b) => b.updatedAt - a.updatedAt);
    const chatLimit = chatLimits[group] ?? 6;
    let visible = matching.slice(0, chatLimit);
    const selected = matching.find((session) => session.id === activeId);
    if (selected && !visible.some((session) => session.id === activeId)) visible = [...visible.slice(0, chatLimit - 1), selected];
    const collapsed = collapsedProjects.includes(group);
    sidebarRows.push({ kind: "project", project, collapsed, busy: collapsed && matching.some((session) => sessionBusy(project, session) && !sessionWaiting(session)) });
    if (collapsed) return;
    visible.forEach((session) => sidebarRows.push({ kind: "chat", project, session }));
    if (matching.length > 6) sidebarRows.push({ kind: "more", project });
    if (!visible.length) sidebarRows.push({ kind: "status", project, pending: query.isPending, error: Boolean(query.error), retry: () => void query.refetch() });
  });
  const chatBusy = ({ machine, project, session }: InboxChat) => machine ? session.busy : sessionBusy(project, session);
  const chatWaiting = ({ machine, session }: InboxChat) => machine ? session.awaitingInput === true : sessionWaiting(session);
  const chatRuns = ({ machine, session }: InboxChat) => (machine?.runsBySession ?? runsBySession).get(session.id) ?? EMPTY_RUNS;
  const atWork = (chat: InboxChat) => chatStatusWorking(chatStatus(chat.session, chatBusy(chat), chatWaiting(chat), chatRuns(chat)));
  /** Every open chat not at work on every machine, read whole from the servers in the inbox's order; throws when a page can't be read. */
  const inboxChats = async () => {
    const lists = await Promise.all([null, ...sidebarMachines.filter((_, index) => reachable[index])].map(async (machine) => {
      const read: ChatSession[] = [];
      let next: SidebarChatCursor | null = null;
      do {
        const page = await (machine?.workspace ?? workspace).queries.readSidebarChatPage("active", next, new AbortController().signal);
        read.push(...page.sessions);
        next = page.next;
      } while (next);
      const fetched = new Set(read.map((session) => session.id));
      return listedChats(read, false, machine).filter((chat) => fetched.has(chat.session.id) && !atWork(chat));
    }));
    return lists.flat().sort((a, b) => b.session.updatedAt - a.session.updatedAt);
  };
  const markBelowDone = async (session: ChatSession, machine: SidebarMachine | null) => {
    const chats = await inboxChats().catch((error: unknown) => {
      showAlert(m.chat_inbox_mark_below_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }), "error");
      return null;
    });
    const at = chats?.findIndex((chat) => chat.machine?.id === machine?.id && chat.session.id === session.id) ?? -1;
    if (at >= 0) chats!.slice(at + 1).forEach((chat) => setArchived(chat.session, true, false, chat.machine));
  };
  const idleChats = async () => {
    const cutoff = Date.now() - 3 * 24 * 60 * 60 * 1000;
    return (await inboxChats()).filter((chat) => chat.session.updatedAt < cutoff);
  };
  const cleanupScanning = useRef(false);
  // The first time the inbox shows, chats left alone for days can go straight to Done.
  const offerInboxCleanup = async () => {
    if (cleanupScanning.current) return;
    try {
      if (localStorage.getItem("sidebar-inbox-intro") === "seen") return;
      // Pending until a scan succeeds, so a failed one is tried again on the next switch.
      localStorage.setItem("sidebar-inbox-intro", "pending");
    } catch { return; }
    // Best-effort: a scan that fails asks again on the next switch.
    cleanupScanning.current = true;
    const stale = await idleChats().catch(() => null).finally(() => { cleanupScanning.current = false; });
    if (!stale) return;
    try { localStorage.setItem("sidebar-inbox-intro", "seen"); } catch {}
    if (!stale.length) return;
    const count = fmtNumber(stale.length);
    showConfirmDialog({
      title: m.sidebar_inbox_intro_title(),
      description: pluralMessage(stale.length, m.sidebar_inbox_intro_body_one, m.sidebar_inbox_intro_body_other)({ count }),
      confirmLabel: m.sidebar_inbox_intro_confirm({ count }),
      cancelLabel: m.sidebar_inbox_intro_keep(),
      onCancel: "close",
      // Read again from the newest render: a chat that resumed while the dialog was open stays put.
      onConfirm: () => sidebarActions.current.markIdleDone(),
    });
  };
  const listedChats = (listed: readonly ChatSession[], archived: boolean | null, machine: SidebarMachine | null = null): InboxChat[] => {
    const byId = new Map(listed.map((session) => [session.id, session]));
    const selected = machine ? undefined : sessions.find((session) => session.id === activeId);
    if (selected && !selected.delegate && !byId.has(selected.id) && (archived === null || selected.archived === archived)) byId.set(selected.id, selected);
    const deleted = (machine?.workspace ?? workspace).deletedSessionIds;
    const projects = machine?.projects ?? sidebarProjects;
    return [...byId.values()].filter((session) => !deleted.has(session.id)).sort((a, b) => b.updatedAt - a.updatedAt).flatMap((session) => {
      const project = projects.find((project) => project.id === session.projectId);
      return project ? [{ machine, project, session }] : [];
    });
  };
  /**
   * Every machine's chats in one list, newest first. A machine with pages left could still hold a chat newer than
   * one another machine loaded, so the list stops at the newest of their cursors, keeping the chat on screen and
   * those at work, which a server lists first however old.
   */
  const machinesChats = (lists: typeof openLists, archived: boolean) => {
    const chats = lists.flatMap((list, index) =>
      listedChats(list.data?.pages.flatMap((page) => page.sessions) ?? EMPTY_SESSIONS, archived, index ? sidebarMachines[index - 1] : null));
    const cursors = lists.flatMap((list, index) => listReachable(index) ? list.data?.pages.at(-1)?.next ?? [] : []);
    const frontier = cursors.length ? cursors.reduce((newest, cursor) => sortsAfter(newest, cursor) ? cursor : newest) : null;
    const shown = frontier ? chats.filter((chat) => (!chat.machine && chat.session.id === activeId) || chat.session.busy || atWork(chat) || !sortsAfter(chat.session, frontier)) : chats;
    return shown.sort((a, b) => b.session.updatedAt - a.session.updatedAt);
  };
  const statusProject = currentProject ?? sidebarProjects.at(0);
  const pushListStatus = (query: typeof flatSessions, empty: boolean, emptyText?: string) => {
    if (statusProject && (empty || query.isFetchingNextPage || query.isError)) {
      sidebarRows.push({ kind: "status", project: statusProject, pending: query.isPending || query.isFetchingNextPage, error: query.isError, empty: emptyText,
        retry: () => retryList(query) });
    }
  };
  // Rows before this index hold at the rail's top while it is short; the rest, at least Done, hold at its foot.
  let inboxEnd = 0;
  // Paging the open chats only needs to keep up with the rows above this index.
  let openEnd = 0;
  if (sidebarGrouping === "inbox") {
    const open = machinesChats(openLists, false);
    const working = open.filter(atWork);
    // Newest first by creation, so streaming updates don't reshuffle what's running.
    working.sort((a, b) => b.session.createdAt - a.session.createdAt);
    const waiting = open.filter((chat) => !working.includes(chat));

    const pushSection = (section: "inbox" | "working", chats: typeof open, count = chats.length) => {
      const collapsed = collapsedInbox.includes(section);
      sidebarRows.push({ kind: "section", section, collapsed, count });
      if (!collapsed) chats.forEach((chat) => sidebarRows.push({ kind: "inbox", section, ...chat, run: sessionLeadRun(chatRuns(chat), chat.session.id, chat.session.lastRun) }));
      return collapsed;
    };
    const pushWorking = () => { if (working.length) pushSection("working", working); };
    const pushWaiting = () => {
      // The loaded pages reach only as far as the rail has scrolled; the server counts the rest.
      const totals = openLists.map((list) => list.data?.pages[0]?.total);
      const openTotal = totals.every((total) => total !== undefined) ? totals.reduce((sum, total) => sum + total, 0) : undefined;
      const count = openTotal === undefined ? waiting.length : Math.max(waiting.length, openTotal - working.length);
      if (!pushSection("inbox", waiting, count)) pushListStatus(flatSessions, !open.length);
      openEnd = sidebarRows.length;
    };

    for (const machine of sidebarMachines) {
      if (machine.error || (machine.status !== null && !usable(machine.status))) sidebarRows.push({ kind: "machine", machine });
    }
    if (workingPlace === "above") pushWorking();
    pushWaiting();
    if (workingPlace === "below") pushWorking();
    inboxEnd = sidebarRows.length;
    if (workingPlace === "bottom") pushWorking();
    const doneCount = doneLists.reduce((sum, list, index) => {
      const archived = list.data?.pages;
      return sum + (openLists[index].data?.pages[0]?.totals?.archived ?? archived?.[0]?.total ?? archived?.flatMap((page) => page.sessions).length ?? 0);
    }, 0);
    sidebarRows.push({ kind: "section", section: "done", collapsed: !doneExpanded, count: doneCount });
    const doneStart = sidebarRows.length;
    if (doneExpanded) {
      const done = machinesChats(doneLists, true);
      done.forEach((chat) => sidebarRows.push({ kind: "done", ...chat }));
      pushListStatus(doneLists[0], !done.length, m.chat_inbox_done_empty());
    }

    // Mid-archive a chat is briefly in both lists; it stays where it was until the other list catches up.
    const seen = new Set<string>();
    const unique = sidebarRows.filter((row) => !("session" in row) || (!seen.has(sidebarRowKey(row)) && Boolean(seen.add(sidebarRowKey(row)))));
    sidebarRows.splice(0, sidebarRows.length, ...unique);

    // Holds Working and a preview of Done at the rail's foot while the inbox is short; scrolling closes the gap first.
    const heightOf = (rows: SidebarRow[]) => rows.reduce((total, row) => total + sidebarRowHeight(row), 0);
    const height = heightOf(sidebarRows.slice(0, doneStart)) + Math.min(heightOf(sidebarRows.slice(doneStart)), DONE_PREVIEW_HEIGHT);
    if (height < railHeight) sidebarRows.splice(inboxEnd, 0, { kind: "spacer", height: railHeight - height });
  }
  const sidebarScrollable = sidebarGrouping !== "projects" || sidebarExpanded;
  const inboxPinned = sidebarScrollable && sidebarRows[inboxEnd]?.kind === "spacer";
  const initialRows = fitSidebarRows(sidebarRows, railHeight, activeId);
  const hasHiddenProjects = initialRows.length < sidebarRows.length || shownProjects.length < sortedProjects.length;
  const defaultRows = sidebarGrouping === "projects" && hasHiddenProjects
    ? fitSidebarRows(sidebarRows, Math.max(0, railHeight - 38), activeId) : initialRows;
  const showProjectMore = sidebarGrouping === "projects" && !sidebarExpanded && hasHiddenProjects;
  const defaultRowsHeight = defaultRows.reduce((height, row) => height + sidebarRowHeight(row), 0);
  const sidebarVirtualizer = useVirtualizer({
    useFlushSync: false,
    count: sidebarRows.length,
    getScrollElement: () => railBodyRef.current,
    getItemKey: (index) => sidebarRowKey(sidebarRows[index]),
    estimateSize: (index) => sidebarRowHeight(sidebarRows[index]),
    overscan: 5,
    rangeExtractor: (range) => {
      // Pinned inbox rows and section headers stay on screen wherever the list is scrolled.
      const pinned = sidebarRows.flatMap((row, index) => row.kind === "section" || (inboxPinned && index < inboxEnd) ? [index] : []);
      const indexes = [...new Set([...pinned, ...railFlightIndexes, ...defaultRangeExtractor(range)])].sort((a, b) => a - b);
      const focused = sidebarRows.findIndex((row) => sidebarRowKey(row) === focusedSidebarRow);
      return focused < 0 || indexes.includes(focused) ? indexes : [...indexes, focused].sort((a, b) => a - b);
    },
    enabled: sidebarScrollable && railOpen && !embedded,
  });

  let railTop = 0;
  const railTops = sidebarRows.map((row) => (railTop += sidebarRowHeight(row)) - sidebarRowHeight(row));
  // Rows glide between places, fade in when new and fade out where they were when gone.
  const railLayout = new Map(sidebarRows.map((row, index) => [sidebarRowKey(row), { row, top: railTops[index] }]));
  const railCommitted = useRef<{ grouping: SidebarGrouping; layout: typeof railLayout; scrollTop: number } | null>(null);
  const railGhosts = useRef(new Map<string, { row: SidebarRow; top: number }>());
  const [, setRailGhostsSettled] = useState(0);
  const railReducedMotion = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const railSameList = railCommitted.current?.grouping === sidebarGrouping && sidebarScrollable && !railReducedMotion;
  if (!railSameList) railGhosts.current.clear();
  // A row leaving the screen stays mounted until it has slid out of view.
  const railFlight = useRef(new Map<string, number>());
  // Where a row that left and came back in a later update was last drawn, to slide from.
  const railReturns = useRef(new Map<string, number>());
  const now = performance.now();
  for (const [key, until] of railFlight.current) if (until < now) railFlight.current.delete(key);
  for (const [key, ghost] of railGhosts.current) {
    if (!railLayout.has(key)) continue;
    railGhosts.current.delete(key);
    railReturns.current.set(key, ghost.top);
    railFlight.current.set(key, now + RAIL_MOVE_MS);
  }
  // The first rows to load appear in place, so nothing they replace is left to fade out.
  if (railSameList && railSettled(railCommitted.current!.layout)) {
    const viewTop = sidebarVirtualizer.scrollOffset ?? 0;
    for (const [key, was] of railCommitted.current?.layout ?? []) {
      const onScreen = was.top < viewTop + railHeight && was.top + sidebarRowHeight(was.row) > viewTop;
      if (!onScreen || was.row.kind === "spacer") continue;
      const next = railLayout.get(key);
      if (!next) railGhosts.current.set(key, was);
      else if (next.top !== was.top) railFlight.current.set(key, now + RAIL_MOVE_MS);
    }
  }
  const railFlightIndexes = sidebarRows.flatMap((row, index) => railFlight.current.has(sidebarRowKey(row)) ? [index] : []);
  const sidebarVirtualItems = sidebarVirtualizer.getVirtualItems();

  // A section just opened scrolls into view far enough to show its first rows.
  const railReveal = useRef<RailSection | null>(null);
  // Where each row was last drawn at rest, from the top of the rail's viewport.
  const railRest = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const previous = railCommitted.current;
    const body = railBodyRef.current;
    railCommitted.current = { grouping: sidebarGrouping, layout: railLayout, scrollTop: body?.scrollTop ?? 0 };
    if (!body) return;

    const reveal = railReveal.current;
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === reveal);
    if (reveal && start >= 0) {
      railReveal.current = null;
      let end = start;
      while (end + 1 < sidebarRows.length && sidebarRows[end + 1].kind !== "section") end++;
      const sectionTop = railTops[start];
      const shown = Math.min(railTops[end] + sidebarRowHeight(sidebarRows[end]), sectionTop + sidebarRowHeight(sidebarRows[start]) + DONE_PREVIEW_HEIGHT);
      const target = Math.min(sectionTop, shown + railStickyBottom(reveal) - body.clientHeight);
      if (target > body.scrollTop) body.scrollTo({ top: target, behavior: railReducedMotion ? "instant" : "smooth" });
    }

    // Rows are measured where they are drawn, so a row held by `sticky` moves from where it sits, not from its slot in the list.
    const viewTop = body.getBoundingClientRect().top;
    syncRailPins();
    const pinned = [...railPins.current?.querySelectorAll<HTMLElement>("[data-pin]") ?? []].filter((pin) => pin.style.visibility === "visible");
    const shown = [
      ...[...body.querySelectorAll<HTMLElement>("[data-rail-key]")].filter((el) => el.style.visibility !== "hidden").map((el) => ({ el, key: el.dataset.railKey! })),
      ...pinned.map((el) => ({ el, key: `section:${el.dataset.pin}` })),
    ];
    const rows = shown.map(({ el, key }) => {
      const transform = el.getAnimations().length ? getComputedStyle(el).transform : "none";
      const drawn = transform === "none" ? 0 : new DOMMatrixReadOnly(transform).m42;
      return { el, key, drawn, at: el.getBoundingClientRect().top - viewTop - drawn };
    });
    const before = railRest.current;
    railRest.current = new Map(rows.map(({ key, at }) => [key, at]));

    if (!previous || previous.grouping !== sidebarGrouping || previous.layout === railLayout || !railSettled(previous.layout)) return;
    const changed = previous.layout.size !== railLayout.size || [...railLayout].some(([key, { top }]) => previous.layout.get(key)?.top !== top);
    if (!changed) return;
    if (railReducedMotion) return;

    const delay = 0;

    const moves: { el: HTMLElement; key: string; at: number; offset: number; from: number | undefined }[] = [];
    for (const { el, key, drawn, at } of rows) {
      const known = previous.layout.get(key)?.top;
      const returning = railReturns.current.get(key);
      const was = returning !== undefined ? returning - previous.scrollTop : before.get(key) ?? (known === undefined ? undefined : known - previous.scrollTop);
      if (was === undefined) {
        el.animate([{ opacity: 0 }, { opacity: 1 }], { id: "rail-arrive", duration: RAIL_FADE_MS, delay, easing: "ease-out", fill: "backwards" });
        continue;
      }
      // A row still fading in lands where it now belongs rather than flying there.
      if (el.getAnimations().some((animation) => animation.id === "rail-arrive")) continue;
      // Start from where the row is drawn now, so a move that interrupts another doesn't jump.
      moves.push({ el, key, at, offset: was + drawn - at, from: returning ?? known });
    }

    const move = { duration: RAIL_MOVE_MS, delay, easing: RAIL_EASE, fill: "backwards" } as const;
    const heightOf = (key: string) => sidebarRowHeight(railLayout.get(key)!.row);
    const offsets = new Map(moves.map(({ key, offset }) => [key, offset]));
    for (const { el, key, at, offset, from } of moves) {
      // A move this one interrupts would otherwise keep sliding the row from where it was headed before.
      el.getAnimations().forEach((animation) => animation.cancel());
      if (Math.abs(offset) < 0.5) continue;
      el.animate([{ transform: `translateY(${offset}px)` }, { transform: "none" }], move);

      // A row passing several others goes behind them: faint where it overlaps them, whole in the gap it lands in.
      // Rows a mover slides past each pass it once; only the mover passes several.
      const to = railLayout.get(key)!.top;
      const passed = from === undefined ? 0 : [...railLayout].filter(([other, { top }]) => {
        const otherWas = previous.layout.get(other)?.top;
        return other !== key && otherWas !== undefined && (otherWas < from) !== (top < to);
      }).length;
      if (passed < 2) continue;
      const height = heightOf(key);
      const frames = Array.from({ length: 25 }, (_, step) => {
        const progress = railEase(step / 24);
        const top = at + offset * (1 - progress);
        const covered = rows.reduce((sum, other) => {
          if (other.key === key) return sum;
          const otherTop = other.at + (offsets.get(other.key) ?? 0) * (1 - progress);
          return sum + Math.max(0, Math.min(top + height, otherTop + heightOf(other.key)) - Math.max(top, otherTop));
        }, 0);
        return { offset: step / 24, opacity: 1 - 0.8 * Math.min(1, covered / height) };
      });
      el.animate(frames, { ...move, easing: "linear" });
    }

    railReturns.current.clear();

    // A list that got shorter at its end clamps the scroll; leaving rows hold their place on screen.
    const scrolled = previous.scrollTop - body.scrollTop;
    for (const el of body.querySelectorAll<HTMLElement>("[data-rail-ghost]:not([data-fading])")) {
      el.dataset.fading = "";
      const key = el.dataset.railGhost!;
      const held = `translateY(${-scrolled}px)`;
      el.animate([{ opacity: 1, transform: held }, { opacity: 0, transform: held }], { duration: RAIL_FADE_MS / 2, easing: "ease-out", fill: "forwards" }).finished.then(() => {
        railGhosts.current.delete(key);
        setRailGhostsSettled((settled) => settled + 1);
      }, () => {});
    }

    if (railFlight.current.size) {
      const landed = window.setTimeout(() => setRailGhostsSettled((settled) => settled + 1), RAIL_MOVE_MS + 20);
      return () => window.clearTimeout(landed);
    }
  });
  const pendingSidebarFocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (pendingSidebarFocus.current === null) return;
    // A pinned header has a copy in the list and one at the rail's foot; focus the one showing.
    const rows = railBodyRef.current?.parentElement?.querySelectorAll<HTMLElement>(`[data-index="${pendingSidebarFocus.current}"] [data-sidebar-keyboard-row]`) ?? [];
    const row = [...rows].find((el) => getComputedStyle(el).visibility !== "hidden");
    if (row) {
      pendingSidebarFocus.current = null;
      row.focus();
    }
  });
  // The visible range, not the rendered rows: pinned headers are always rendered.
  const lastVisibleIndex = sidebarVirtualizer.range?.endIndex ?? -1;
  const listReachableRef = useRef(listReachable);
  listReachableRef.current = listReachable;
  useEffect(() => {
    if (!railOpen || embedded || sidebarGrouping === "projects") return;
    const page = (query: typeof flatSessions, end: number) => {
      if (lastVisibleIndex >= end - 6 && query.hasNextPage && !query.isFetching && !query.isError) void query.fetchNextPage();
    };
    // A folded inbox never grows, so paging it would only read every page.
    if (!collapsedInbox.includes("inbox")) openLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, openEnd); });
    if (doneExpanded) doneLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, sidebarRows.length); });
  }, [sidebarGrouping, railOpen, embedded, lastVisibleIndex, openEnd, openLists, collapsedInbox, doneExpanded, doneLists, sidebarRows.length]);
  const sidebarMachine = (id: string | null) => sidebarMachines.find((machine) => machine.id === id) ?? null;
  /** Shows `href` on another machine, connecting to it first when it was disconnected. */
  const showOn = (machine: string, href: string) => {
    machineSelection.open(machine, href).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  };
  const sidebarActions = useRef<SidebarActions>(null!);
  sidebarActions.current = {
    toggleProjectCollapsed: (project) => {
      const group = sidebarGroup(project);
      const next = collapsedProjects.includes(group) ? collapsedProjects.filter((id) => id !== group) : [...collapsedProjects, group];
      setCollapsedProjects(next);
      try { localStorage.setItem(collapsedProjectsKey, JSON.stringify(next)); } catch {}
    },
    pinProject: (project) => {
      const next = pinnedProjects.includes(project.id) ? pinnedProjects.filter((id) => id !== project.id) : [...pinnedProjects, project.id];
      setPinnedProjects(next);
      try { localStorage.setItem(pinnedProjectsKey, JSON.stringify(next)); } catch {}
    },
    projectRemoved: (project) => { if (project.id === projectId) void navigate({ to: "/projects" }); },
    openProjectSettings: (project) => void navigate({ href: projectSettingsLocation(project.id) }),
    newProjectChat: (project) => {
      if (project.unnamed) void startScratchChat();
      else if (project.id === projectId) startProjectTask();
      else void navigate({ to: "/projects/$projectId/tasks/new", params: { projectId: project.id } });
    },
    openSession: (s, project, machine) => {
      closeDone();
      if (machine) { showOn(machine, taskLocation(project.id, s.id)); return; }
      onActiveSessionChange(s.id, { projectId: project.id });
      if (project.id === DEMO_PROJECT_ID) {
        markDemoSessionRead(s.id);
        const experiment = DEMO_EXPERIMENT_LABELS[s.id];
        if (experiment) {
          captureUiEvent({
            name: "demo_experiment_started",
            kind: "curated",
            experiment,
          });
          captureUiEvent({
            name: "first_action",
            surface: "demo",
            action: "open_experiment",
          });
        }
      }
    },
    openExperiment: (s, targetProjectId, experimentId, machine) => {
      const href = taskLocation(targetProjectId, targetProjectId === s.projectId ? s.id : null, { kind: "experiment", experimentId, view: "overview" });
      if (machine) showOn(machine, href);
      else void navigate({ href });
    },
    openChatProjectSettings: (project, machine) => {
      if (machine) showOn(machine, projectSettingsLocation(project.id));
      else sidebarActions.current.openProjectSettings(project);
    },
    rename: (s, title, machine) => rename(s, title, sidebarMachine(machine)),
    setArchived: (s, archived, working, machine) => setArchived(s, archived, working, sidebarMachine(machine)),
    markBelowDone: (session, machine) => void markBelowDone(session, sidebarMachine(machine)),
    markIdleDone: async () => (await idleChats()).forEach((chat) => setArchived(chat.session, true, false, chat.machine)),
    moveToProject: (s, project, machine) => {
      const target = sidebarMachine(machine);
      // The new project's folder is on the chat's machine, so its dialog opens there.
      if (target) showOn(target.id, taskLocation(project.id, s.id));
      showCreateProject(target?.workspace ?? workspace, project, s);
    },
    remove: (s, machine) => removeSession(s, sidebarMachine(machine)),
  };
  const openRuntimeDetails = useCallback(() => onSelectMainView("openresearch"), [onSelectMainView]);
  const openSettings = useCallback(() => onSelectMainView("settings"), [onSelectMainView]);

  /** How far above the rail's foot a section header pins: on the headers of the sections after it. */
  const railStickyBottom = (section: RailSection) => {
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === section);
    return sidebarRows.slice(start + 1).reduce((height, row) => height + (row.kind === "section" ? sidebarRowHeight(row) : 0), 0);
  };
  const railGap = inboxPinned ? sidebarVirtualizer.measurementsCache[inboxEnd]?.size ?? 0 : 0;

  // Section headers below the fold pin to the rail's foot in a layer outside the scroller, which fades
  // the rows out beneath them; a mask, unlike a fill, works over the window material. Scrolling updates
  // which are pinned straight from the scroll event, so the handoff doesn't wait for a render.
  const railPins = useRef<HTMLDivElement>(null);
  const railPinState = useRef({ rows: sidebarRows, tops: railTops });
  railPinState.current = { rows: sidebarRows, tops: railTops };
  const syncRailPins = useCallback(() => {
    const body = railBodyRef.current;
    const pins = railPins.current;
    if (!body || !pins) return;
    const { rows, tops } = railPinState.current;
    const viewBottom = body.scrollTop + body.clientHeight;
    const pinned = new Set<string>();
    let below = 0;
    for (let index = rows.length - 1; index >= 0; index--) {
      const row = rows[index];
      if (row.kind !== "section") continue;
      if (tops[index] + sidebarRowHeight(row) <= viewBottom - below + 0.5) break;
      pinned.add(row.section);
      below += sidebarRowHeight(row);
    }
    // One copy of a header shows at a time: the pinned one, or the one in the list.
    for (const pin of pins.querySelectorAll<HTMLElement>("[data-pin]")) {
      const shown = pinned.has(pin.dataset.pin!);
      pin.style.visibility = shown ? "visible" : "hidden";
      const inList = body.querySelector<HTMLElement>(`[data-rail-key="section:${pin.dataset.pin}"]`);
      if (!inList) continue;
      inList.style.visibility = shown ? "hidden" : "";
      const [from, to] = shown ? [inList, pin] : [pin, inList];
      if (from.contains(document.activeElement)) to.querySelector<HTMLElement>("[data-sidebar-keyboard-row]")?.focus({ preventScroll: true });
    }
    body.style.setProperty("--rail-pinned", `${below}px`);
    body.toggleAttribute("data-pinned", below > 0);
  }, []);
  useEffect(() => {
    const body = railBodyRef.current;
    body?.addEventListener("scroll", syncRailPins, { passive: true });
    return () => body?.removeEventListener("scroll", syncRailPins);
  }, [syncRailPins, railHeight]);

  // Each row sits at the end of a wrapper that starts at the top of the list, so `sticky`
  // can hold the inbox at the top while the gap below it closes.
  // Wrappers stack in flow, each pulling the next back to the top with a negative margin;
  // WebKit doesn't stick inside absolutely positioned boxes.
  const placeRailRow = (row: SidebarRow, top: number, index: number, ghostKey?: string) => {
    if (row.kind === "spacer") return null;
    const key = sidebarRowKey(row);
    const height = sidebarRowHeight(row);
    const pinTop = !ghostKey && railGap > 0 && index < inboxEnd;
    const wrapper = top + height + (pinTop ? railGap : 0);
    return (
      <div key={ghostKey ? `ghost:${ghostKey}` : key} className={`pointer-events-none ${ghostKey ? "absolute inset-x-0 top-0" : "relative"}`}
        style={{ height: wrapper, marginBottom: ghostKey ? undefined : -wrapper }}>
        {/* A spacer, not a margin: sticky keeps a row's margin box inside its wrapper. */}
        <div style={{ height: top }} />
        <div data-rail-key={ghostKey ? undefined : key} data-rail-ghost={ghostKey} inert={Boolean(ghostKey)}
          data-done-area={row.kind === "done" || (row.kind === "section" && row.section === "done") ? "" : undefined}
          className={`${pinTop ? "sticky" : "relative"} ${ghostKey ? "" : "pointer-events-auto"}`}
          style={{ height, top: pinTop ? top : undefined }}>
          {renderRailRow({ row, top, index })}
        </div>
      </div>
    );
  };

  const renderRailRow = ({ row, top, index }: { row: SidebarRow; top: number; index: number }) => {
    if (row.kind === "spacer") return null;
    if (row.kind === "section") {
      const setCollapsed = (collapsed: boolean) => {
        const next = collapsed ? [...collapsedInbox, row.section] : collapsedInbox.filter((id) => id !== row.section);
        setCollapsedInbox(next);
        try { localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(next)); } catch {}
      };
      const toggle = () => {
        const body = railBodyRef.current;
        // A header pinned to the rail's foot opens and shows its section instead of folding it away unseen.
        const pinned = body && top + sidebarRowHeight(row) > body.scrollTop + body.clientHeight - railStickyBottom(row.section) + 1;
        if (row.collapsed || pinned) {
          setCollapsed(false);
          railReveal.current = row.section;
          if (!row.collapsed) setRailGhostsSettled((settled) => settled + 1);
          return;
        }
        setCollapsed(true);
      };
      return (
        <div key={sidebarRowKey(row)} data-index={index} className="relative" style={{ height: sidebarRowHeight(row) }}
          onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}>
          <button data-sidebar-keyboard-row aria-expanded={!row.collapsed} onClick={toggle}
            onPointerEnter={row.section === "done" ? prefetchDone : undefined} onFocus={row.section === "done" ? prefetchDone : undefined}
            className="group/section flex h-full w-full items-end gap-1 rounded-md px-2.25 pb-1.5 text-start text-sm font-medium text-subtext hover:text-text">
            <span>{row.section === "inbox" ? m.sidebar_inbox() : row.section === "working" ? m.chat_inbox_working() : m.chat_inbox_done()}</span>
            {row.section === "done"
              ? row.count > 0 && <span className={`tabular-nums text-muted ${row.collapsed ? "hidden group-hover/section:inline group-focus-visible/section:inline" : ""}`}>{fmtNumber(row.count)}</span>
              : row.collapsed && <span className="tabular-nums text-muted">{fmtNumber(row.count)}</span>}
            <ChevronRight size={14} aria-hidden="true"
              className={`mb-0.5 shrink-0 text-muted transition-transform duration-120 ease-standard motion-reduce:transition-none ${row.collapsed ? "" : "rotate-90"}`} />
            <span aria-hidden="true" className="mb-2.25 ms-1.5 h-px flex-1 bg-border-variant" />
          </button>
        </div>
      );
    }
    const sessionRow = (chat: InboxChat, variant: "list" | "inbox" | "done", leadRun: ShownRun | null, markBelowDone: boolean) => {
      const { machine, project, session: s } = chat;
      const element = (
        <SidebarSessionRow
          key={s.id}
          actions={sidebarActions}
          machine={machine?.id ?? null}
          project={project}
          session={s}
          cardHover={cardHover}
          projectName={sidebarGrouping !== "projects" ? projectLabel(project) : undefined}
          machineName={machine ? machine.host ?? undefined : sidebarMachines.length && runtime.kind === "ssh" ? runtime.session.host : undefined}
          active={!machine && s.id === activeId && mainView === "chat"}
          busy={chatBusy(chat)}
          waiting={chatWaiting(chat)}
          runs={chatRuns(chat)}
          leadRun={leadRun}
          markBelowDone={markBelowDone}
          variant={variant}
          revealTitle={machine ? undefined : titleReveals.get(s.id)}
        />
      );
      return machine ? <WorkspaceContext value={machine.workspace}>{element}</WorkspaceContext> : element;
    };
    if (row.kind === "machine") return <MachineStatusRow key={sidebarRowKey(row)} index={index} machine={row.machine} onOpen={() => showOn(row.machine.id, "/")} />;
    const { project } = row;
    const s = row.kind === "chat" || row.kind === "inbox" || row.kind === "done" ? row.session : null;
    return (
      <div
        key={sidebarRowKey(row)}
        data-index={index}
        onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}
        onBlurCapture={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget) && !(event.relatedTarget instanceof Element && event.relatedTarget.closest(`[data-session-hover-card="${sidebarRowKey(row)}"]`))) setFocusedSidebarRow(null);
        }}
        className="relative"
        style={{ height: sidebarRowHeight(row) }}
      >
        {row.kind === "project" ? (
          <div className="group h-9 flex items-end gap-1 rounded-md px-2.25 text-text">
            <SidebarProjectCard
              actions={sidebarActions}
              project={project}
              chatCount={projectActivity.find((activity) => activity.projectId === project.id)?.totalAgents}
              collapsed={row.collapsed}
              busy={row.busy}
              pinned={pinnedProjects.includes(project.id)}
            />
          </div>
        ) : s ? (
          <div className={sidebarGrouping === "projects" && !project.unnamed ? "ms-5.5" : undefined}>
            {sessionRow({ machine: row.kind === "inbox" || row.kind === "done" ? row.machine : null, project, session: s }, row.kind === "inbox" ? "inbox" : row.kind === "done" ? "done" : "list", row.kind === "inbox" ? row.run : null, row.kind === "inbox" && row.section === "inbox" && (!row.machine?.status || usable(row.machine.status)))}
          </div>
        ) : row.kind === "more" ? (
          <Button variant="ghost" size="small" className="ms-5.5 font-normal text-subtext" aria-expanded={sidebarGroup(project) in chatLimits} onClick={() => {
            const group = sidebarGroup(project);
            setChatLimits((current) => {
              const next = { ...current };
              if (group in next) delete next[group];
              else next[group] = Infinity;
              return next;
            });
          }}>
            {sidebarGroup(project) in chatLimits ? m.common_show_less() : m.common_show_more()}
          </Button>
        ) : row.kind === "status" && (
          <div className={`flex h-full items-center px-2.25 text-sm text-subtext ${sidebarGrouping === "projects" ? "ms-5.5" : ""}`}>
            {row.error ? <Button size="small" onClick={row.retry}>{m.app_retry()}</Button>
              : row.pending ? <Spinner />
                : row.empty ?? (sessionFilter === "archived" ? m.chat_no_archived_sessions() : m.chat_no_sessions_yet())}
          </div>
        )}
      </div>
    );
  };

  const rail = (
    <aside style={mobileRail ? undefined : { width: railWidth }} className="session-rail relative shrink-0 flex flex-col bg-background min-h-0 [&_.rail-body]:flex-1 [&_.rail-body]:min-h-0 [&_.rail-body]:pt-0 [&_.rail-body]:pb-0 [&_.rail-body]:ps-1 [&_.rail-body]:pe-1 border-e border-e-border overflow-visible">
      {!mobileRail && <div
        className="rail-resizer absolute -end-1 top-0 bottom-0 w-1.5 z-30 cursor-col-resize [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover"
        onPointerDown={onResizeRail}
      />}
      {railHeader}
      <div data-titlebar-drag className="rail-section-head @container flex items-center justify-between gap-2 shrink-0 pt-0 pe-2 pb-0.5 ps-3.25 select-none mac-titlebar:-mt-1">
        <div className="rail-section-label min-w-0 truncate p-0 text-sm font-medium text-subtext">
          {sidebarGrouping === "projects" ? m.projects_home_projects() : m.sidebar_chats()}
        </div>
        <div className="rail-section-actions flex shrink-0 items-center gap-1">
          {sidebarGrouping === "projects" && <Tooltip interactive content={m.projects_home_new_project()} className="rounded-sm">
            <IconButton size="small" className="text-subtext" aria-label={m.projects_home_new_project()} onClick={() => void startScratchChat()}>
              <FolderPlus size={16} className="text-subtext" />
            </IconButton>
          </Tooltip>}
          <Button variant="ghost" size="small" className="px-2 font-normal text-subtext hover:text-text" aria-label={m.chat_panel_new_chat()} onClick={() => { void startNewTask(); }}>
            <SquarePen size={14} aria-hidden="true" />
            {/* Beside the new project button, a rail at its narrowest has room for the icon only. */}
            <span className={sidebarGrouping === "projects" ? "@max-[14.5rem]:hidden" : undefined}>{m.chat_panel_new_chat()}</span>
          </Button>
          <SidebarViewMenu value={sessionFilter} onChange={setSessionFilter} grouping={sidebarGrouping} onGroupingChange={(grouping) => {
            setSidebarGrouping(grouping);
            if (grouping === "inbox") void offerInboxCleanup();
            try { localStorage.setItem("sidebar-grouping", grouping); } catch {}
            setSidebarExpandedAll(false);
            setChatLimits({});
            if (railBodyRef.current) railBodyRef.current.scrollTop = 0;
          }} workingPlace={workingPlace} onWorkingPlaceChange={(place) => {
            setWorkingPlace(place);
            try { localStorage.setItem("sidebar-working-place", place); } catch {}
          }} />
        </div>
      </div>
      <div className="relative flex-1 min-h-0"
        onKeyDown={(event) => {
          if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
          const { target } = event;
          if (!(target instanceof HTMLElement) || (target !== railBodyRef.current && !target.hasAttribute("data-sidebar-keyboard-row"))) return;
          const rows = sidebarScrollable ? sidebarRows : defaultRows;
          const indexes = rows.flatMap((row, index) => row.kind === "project" || row.kind === "chat" || row.kind === "inbox" || row.kind === "section" || row.kind === "done" ? [index] : []);
          if (indexes.length === 0) return;
          const rowIndex = Number(target.closest("[data-index]")?.getAttribute("data-index") ?? -1);
          const position = indexes.indexOf(rowIndex);
          let next: number;
          if (event.key === "ArrowDown") next = position < 0 ? 0 : Math.min(position + 1, indexes.length - 1);
          else if (event.key === "ArrowUp") next = position < 0 ? indexes.length - 1 : Math.max(position - 1, 0);
          else if (event.key === "Home") next = 0;
          else if (event.key === "End") next = indexes.length - 1;
          else if (target instanceof HTMLButtonElement && event.key === "ArrowRight" && target.getAttribute("aria-expanded") === "false") {
            event.preventDefault();
            target.click();
            return;
          } else if (target instanceof HTMLButtonElement && event.key === "ArrowLeft" && target.getAttribute("aria-expanded") === "true") {
            event.preventDefault();
            target.click();
            return;
          } else return;
          event.preventDefault();
          const index = indexes[next];
          if (index === rowIndex) return;
          pendingSidebarFocus.current = index;
          setFocusedSidebarRow(sidebarRowKey(rows[index]));
          const body = railBodyRef.current;
          if (sidebarScrollable && body && rows[index].kind !== "section") {
            // Keep the row clear of the headers pinned over the rail's foot.
            const covered = Number.parseFloat(body.style.getPropertyValue("--rail-pinned")) || 0;
            const top = railTops[index];
            const bottom = top + sidebarRowHeight(rows[index]);
            if (top < body.scrollTop) body.scrollTop = top;
            else if (bottom > body.scrollTop + body.clientHeight - covered) body.scrollTop = bottom - body.clientHeight + covered;
          }
        }}>
      <div ref={setRailBody} tabIndex={-1}
        className={`rail-body h-full overflow-x-hidden ${sidebarScrollable ? "overflow-y-auto" : "overflow-y-hidden"} data-pinned:mask-b-from-[calc(100%-var(--rail-pinned)-0.75rem)] data-pinned:mask-b-to-[calc(100%-var(--rail-pinned)+0.25rem)]`}>
        <div className="relative" style={{ height: (sidebarScrollable ? sidebarVirtualizer.getTotalSize() : defaultRowsHeight) + (showProjectMore ? 38 : 0) + (sidebarExpandedAll ? 46 : 0) }}>
          {sidebarScrollable
            ? <>
              {sidebarVirtualItems.map((item) => placeRailRow(sidebarRows[item.index], item.start, item.index))}
              {/* Clipped, so leaving rows don't hold the list at its old height. */}
              <div className="pointer-events-none absolute inset-0 overflow-hidden">
                {[...railGhosts.current].map(([key, ghost]) => placeRailRow(ghost.row, ghost.top, -1, key))}
              </div>
            </>
            : defaultRows.map((row, index) => renderRailRow({ row, top: 0, index }))}
          {(showProjectMore || sidebarExpandedAll) && (
            <div className="absolute start-0 flex h-9.5 w-full items-center pt-1" style={{ top: sidebarScrollable ? sidebarVirtualizer.getTotalSize() : defaultRowsHeight }}>
              <Button variant="ghost" size="small" className="text-subtext" aria-expanded={sidebarExpandedAll} onClick={() => {
                if (sidebarExpandedAll) {
                  setChatLimits({});
                  setFocusedSidebarRow(null);
                  if (railBodyRef.current) {
                    railBodyRef.current.scrollTop = 0;
                    railBodyRef.current.focus();
                  }
                }
                setSidebarExpandedAll(!sidebarExpandedAll);
              }}>{sidebarExpandedAll ? m.common_show_less() : m.common_show_more()}</Button>
            </div>
          )}
        </div>
      </div>
      {sidebarScrollable && (
        <div ref={railPins} className="pointer-events-none absolute inset-x-0 bottom-0 ps-1 pe-1">
          {sidebarRows.flatMap((row, index) => row.kind === "section" ? [
            <div key={sidebarRowKey(row)} data-pin={row.section} data-done-area={row.section === "done" ? "" : undefined} className="pointer-events-auto invisible">{renderRailRow({ row, top: railTops[index], index })}</div>,
          ] : [])}
        </div>
      )}
      </div>
      <StatusStrip runtime={runtime} onDetails={openRuntimeDetails} settingsOpen={mainView !== "chat" && mainView !== "project"} onSettings={openSettings} onPreloadSettings={preloadSettings} />
    </aside>
  );

  const headerClass = `chat-header flex items-center gap-2 py-0 px-4 bg-background shrink-0 h-12 mac-titlebar:h-titlebar relative z-4 w-full max-w-readable my-0 mx-auto [&::after]:content-[''] [&::after]:absolute [&::after]:top-full [&::after]:start-0 [&::after]:end-0 [&::after]:h-6 [&::after]:bg-[linear-gradient(to_bottom,_var(--base),_transparent)] [&::after]:pointer-events-none`;
  const displayedRail = mobileRail ? (
    <Dialog.Root open={railOpen} onOpenChange={(open) => { if (!open) onCloseMobileRail?.(); }}>
      <Dialog.Portal container={portalContainer}>
        <Dialog.Backdrop className="fixed inset-0 z-70 bg-modal-backdrop" />
        <Dialog.Popup aria-modal="true" aria-label={m.chat_panel_show_sidebar()} className="mobile-rail-dialog fixed inset-y-0 start-0 z-80 outline-none">{rail}</Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  ) : railOpen ? rail : null;
  // Sits exactly where the open sidebar's toggle does; in the macOS app it only holds the titlebar toggle's place.
  const railReopen = (!railOpen || mobileRail) && !embedded && (
    <SidebarToggle open={false} onClick={onShowRail} className="ms-2.5 max-md:ms-1 mac-titlebar:invisible mac-titlebar:ms-titlebar-inset" />
  );
  // With the sidebar closed, New chat follows its toggle.
  const railClosedControls = railReopen && (
    <div className="flex items-center gap-1">
      {railReopen}
      <Tooltip interactive content={m.chat_panel_new_chat()} className="rounded-md">
        <IconButton aria-label={m.chat_panel_new_chat()} onClick={() => { void startNewTask(); }}><SquarePen size={16} /></IconButton>
      </Tooltip>
    </div>
  );

  if (mainView !== "chat") {
    return (
      <>
        {displayedRail}
        <section inert={contentInert} className="chat-pane flex-1 min-w-0 flex flex-col bg-background min-h-0">
          {mainView === "project" && (!railOpen || mobileRail) && <div className="mac-titlebar-spacer flex h-12 mac-titlebar:h-titlebar shrink-0 items-center">{railClosedControls}</div>}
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
      {displayedRail}
      <section inert={contentInert} data-side-chat={embedded || undefined} className="chat-pane relative flex-1 min-w-0 flex flex-col bg-background min-h-0">
        {/* Header — session title on the left, end-pane view switchers on the
          right, fading into the chat below (sessions live in the rail). */}
        <div className={railOpen && !mobileRail || embedded ? "contents" : "chat-heading-row grid shrink-0 grid-cols-[4.875rem_minmax(0,1fr)_4.875rem] mac-titlebar:grid-cols-titlebar-chat items-center"}>
          {railClosedControls}
          <div className={headerClass}>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            {activeSession && <>
              {ancestors.length > 0 && (
                <nav aria-label={m.chat_parent_chats()} className="-me-1 flex min-w-0 shrink items-center gap-1">
                  {ancestors.map((ancestor) => {
                    const label = ancestor.title?.trim() || (ancestor.delegate ? delegateModelLabel(ancestor, modelName) : m.chat_untitled());
                    return (
                      <Fragment key={ancestor.id}>
                        <button
                          type="button"
                          dir="auto"
                          className="min-w-8 max-w-48 cursor-pointer truncate rounded-sm text-base text-subtext transition-colors duration-120 ease-standard hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
                          title={label}
                          onClick={() => onOpenDelegate?.(ancestor.id)}
                        >
                          {label}
                        </button>
                        <ChevronRight size={14} className="shrink-0 text-muted rtl:rotate-180" aria-hidden="true" />
                      </Fragment>
                    );
                  })}
                </nav>
              )}
              {activeSession.title?.trim() ? (
                <PaperTitle variant="header" className="flex-initial" title={activeSession.title.trim()}>
                  <TitleReveal
                    key={activeTitleReveal ?? "static"}
                    title={activeSession.title.trim()}
                    animate={activeTitleReveal !== undefined}
                  />
                </PaperTitle>
              ) : busy ? <Spinner /> : null}
              {activeSession.pendingProject ? <PendingProjectMove session={activeSession} />
                : currentProject?.scratch && !embedded ? (
                  <Button size="small" className="shrink-0 font-normal" onClick={() => showCreateProject(workspace, currentProject, activeSession)}>
                    <FolderPlus size={14} />{m.create_project_button()}
                  </Button>
                ) : <>
                  <span className="min-w-0 truncate rounded-md border border-border bg-surface px-2.5 py-0.5 text-sm font-normal text-subtext" title={projectName}>
                    {projectName}
                  </span>
                </>}
            </>}
          </div>
          {embedded && activeSession && (
            <IconButton aria-label={m.side_chat_delete()} data-tip={m.side_chat_delete()} onClick={() => removeSession(activeSession)}>
              <Trash2 size={16} />
            </IconButton>
          )}
          {embedded && <IconButton aria-label={m.chat_search_title()} data-tip={findRequest === null ? m.chat_search_title() : undefined} aria-expanded={findRequest !== null} aria-keyshortcuts="Control+f Meta+f" onClick={openFind}><Search size={16} /></IconButton>}
          </div>
        </div>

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
                    // Don't auto-send past an unavailable agent or a non-empty composer.
                    const composerEmpty = !draft.trim() && annotations.length === 0;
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
            <div className="chat-thread-inner max-w-readable my-0 mx-auto pt-4 px-4 pb-8 flex flex-col gap-4" ref={threadInnerRef}>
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
                  onRecover={recoverFailedTurnInBackground}
                  failure={failureActions}
                  skills={transcriptSkills}
                  delegates={delegates}
                  onOpenDelegate={onOpenDelegate}
                  project={currentProject}
                  session={activeSession}
                  focusedMessageId={focusedMessage?.sessionId === activeId ? focusedMessage.messageId : null}
                  focusedPartId={focusedMessage?.spawnPartId ?? focusedMessage?.partId}
                  focusNonce={focusedMessage?.nonce}
                  searchQuery={!focusedMessage?.spawnPartId && searchedPart?.prompt?.kind !== "plan" ? focusedMessage?.query : undefined}
                  programmaticScroll={programmaticScroll}
                  highlightName={embedded ? "side-chat-search" : "chat-search"}
                  assistantLabel={assistantLabel}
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
                    <div key={item.id} dir="auto" role="note" aria-label={m.chat_panel_you_mid_task()} className={`ms-auto w-fit max-w-[88%] ${USER_MESSAGE_BUBBLE_CLASS_NAME}`}>
                      {item.text}
                    </div>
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
            <Tooltip interactive content={m.chat_scroll_to_bottom()} className={`absolute bottom-full left-1/2 z-5 mb-6 -translate-x-1/2 transition-opacity duration-150 ease-standard ${transcriptAtBottom ? "pointer-events-none opacity-0" : "opacity-100"}`}>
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
          {activeId && (
            <RunBanner
              key={activeId}
              sessionId={activeId}
              agent={assistantLabel}
              onOpenRun={onOpenRun}
              onOpenRunPage={onOpenRunPage}
            />
          )}
          {activeId && (
            <ChatImageScope projectId={projectId} sessionId={activeId}>
              <ChatLinksContext value={chatLinks}>
                <StatusReport
                  key={activeId}
                  sessionId={activeId}
                  onOpenFile={openFileInSession}
                  onOpenRunPage={onOpenRunPage}
                  onOpenSettings={() => onSelectMainView("agents")}
                  onTurnOff={() => window.requestAnimationFrame(() => composerRef.current?.focus())}
                />
              </ChatLinksContext>
            </ChatImageScope>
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
              // Plain rejection — no note; the model stops and waits.
              onReject={() => { void respond({ promptId: pendingPlan.promptId, approve: false }); }}
              // The strip owns its own revise textarea (Claude-desktop style);
              // the note comes back on submit, always non-empty (note presence
              // is what distinguishes revise from reject on the wire).
              onRevise={(note) => {
                if (activeId) setRevising({ sessionId: activeId, promptId: pendingPlan.promptId });
                void respond({ promptId: pendingPlan.promptId, approve: false, note });
              }}
            />
          )}
          {parked.length > 0 && (
            <div className="composer-queued flex flex-col gap-1 mb-2.5">
              {parked.map((q, index) => (
                <div
                  key={q.id}
                  className="queued-chip flex flex-wrap items-center gap-x-2 gap-y-1 py-1.5 px-2.5 text-sm text-subtext bg-background border border-border rounded-sm"
                  title={q.error ? `${q.text}\n\n${q.error}` : q.text}
                >
                  {q.dispatchState === "blocked"
                    ? <TriangleAlert size={14} className="shrink-0 text-accent-amber" />
                    : <Clock size={14} className="shrink-0 text-muted" />}
                  <span className="flex-1 overflow-hidden text-ellipsis whitespace-nowrap text-text">
                    {q.text}
                  </span>
                  {q.dispatchState !== "blocked" && (
                    <span className="shrink-0 text-sm text-muted">
                      {q.dispatchState === "retrying" ? queuedRetryLabel(q.nextRetryAt, queueClock)
                        : limitTimerStopped ? m.chat_queued_waiting()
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
                    <>
                      {canSteerTurn && (q.dispatchState ?? "queued") === "queued" && q.canSteer === true && (
                        <Button
                          type="button"
                          size="compact"
                          onClick={() => steerQueued(q.id)}
                          aria-label={m.a11y_steer_queued_message({ text: autoDir(q.text) })}
                        >
                          {m.chat_queued_steer()}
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
              ))}
            </div>
          )}
          {demoHintVisible && (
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
                  onClick={() => {
                    setDemoHintDismissed(true);
                    composerRef.current?.focus();
                  }}
                >
                  <X size={14} />
                </IconButton>
              </Tooltip>
            </div>
          )}
          {!embedded && !activeId && !launching && onImportProject && (
            <ComposerProjectPicker
              projects={sidebarProjects}
              activity={projectActivity}
              projectId={projectId}
              projectName={projectName}
              draftProject={draftProject}
              onNewProject={() => void startScratchChat()}
              onImport={() => onImportProject(draft)}
              onOpenSettings={(project) => sidebarActions.current.openProjectSettings(project)}
              onSelect={(id) => {
                requestNewChatFocus(id);
                if (id !== projectId) void navigate({ to: "/projects/$projectId/tasks/new", params: { projectId: id } });
              }}
            />
          )}
          <RemoteConnectionStrip />
          {agentName && (
            <LimitBanner
              agent={autoDir(agentName)}
              resetAt={usageLimit?.resetAt ?? null}
              sessionId={activeId ?? undefined}
              stopped={limitTimerStopped}
              queued={queued.length}
              plan={usage?.plans?.find(accountOf)}
            />
          )}
          <div inert={connection !== null} className={`composer-frame flex flex-col min-h-0 rounded-xl bg-surface${connection ? " opacity-60" : ""}`} data-onboarding="composer">
            <div className={`composer-box relative flex flex-col min-h-0 rounded-xl border ${bashMode && !asking ? "border-accent-amber" : "border-border"} bg-background shadow-control-subtle`}>
              {draggingFiles && !asking && (
                <div aria-hidden="true" className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center gap-2 rounded-xl border-2 border-dashed border-accent-blue-border bg-background/85 text-accent-blue-strong">
                  <Plus size={18} />
                  <span className="text-sm font-medium">{m.chat_drop_to_attach()}</span>
                </div>
              )}
              {unconfirmedSend !== null && (
                <div id={unconfirmedSendId} role="alert" className="flex items-start gap-2 pt-2 px-3 text-sm text-text">
                  <span className="flex-1" dir="auto">{m.chat_send_unconfirmed({ error: ltr(unconfirmedSend) })}</span>
                  <button type="button" className="underline cursor-pointer" onClick={() => {
                    composerLiveRef.current = { ...composerLiveRef.current, unconfirmedSend: null };
                    setUnconfirmedSend(null);
                    composerRef.current?.focus();
                  }}>
                    {m.chat_panel_dismiss_demo_hint()}
                  </button>
                </div>
              )}
              {activeHarness && (composerSignIn || !activeHarness.agentReady) && (
                <div className={`composer-harness-warning text-subtext text-sm leading-normal border-b border-b-border-variant [&_strong]:text-accent-amber [&_strong]:font-medium [&_code]:font-mono [&_code]:text-text ${composerSignIn ? "p-1.5 ps-3" : "py-2 px-3"}`}>
                  {composerSignIn ? (
                    <div className="flex items-center gap-3">
                      <span className="flex-1" role="status">{m.chat_failure_signed_out({ name: autoDir(agentName ?? activeHarness.name) })}</span>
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
                    setAnnotations([]);
                    window.requestAnimationFrame(() => composerRef.current?.focus());
                  }}
                  onRemove={(id) => {
                    const remaining = annotations.filter((annotation) => annotation.id !== id);
                    setAnnotations(remaining);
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
              {settingsError && (
                <div className="composer-settings-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {settingsError}
                </div>
              )}
              {questions.part && (
                <QuestionDock
                  key={questions.part.id}
                  part={questions.part}
                  index={questions.index}
                  total={questions.total}
                  picked={questions.answer.picked}
                  disabled={questions.busy}
                  hotkeys={!contentInert && !contentLoading && !contentError && !historyLoading && connection === null
                    && (embedded ? searchRegion === "right" : searchRegion !== "right")}
                  searchTarget={focusedMessage?.partId === questions.part.id}
                  onPick={questions.pick}
                />
              )}
              {/* The answer lines up with the question's text above it. */}
              <div className={`composer-input flex min-w-0 items-end ${asking ? "relative [--composer-pad-x:1rem]" : ""}`}>
                <ComposerEditor
                  ref={composerRef}
                  value={questions.part ? questions.answer.note : draft}
                  describedBy={[demoHintVisible && demoHintId, unconfirmedSend !== null && unconfirmedSendId].filter(Boolean).join(" ") || undefined}
                  placeholder={
                    asking
                      ? questions.answer.picked.length > 0
                        ? m.chat_question_add_note()
                        : questions.part?.prompt?.options?.length
                          ? m.chat_question_custom_response()
                          : m.chat_question_your_answer()
                      : composerSelection && !activeHarness?.agentReady
                        ? composerSignIn
                          ? m.add_agent_sign_in_title({ name: autoDir(agentName ?? activeHarness?.name ?? "") })
                          : m.chat_harness_unavailable({ harness: ltr(harnessLabel(composerSelection.harness, activeHarness?.name)) })
                        : draftProject
                          ? m.chat_new_project_placeholder()
                          : activeId
                            ? m.chat_followup_placeholder()
                            : m.chat_new_chat_placeholder()
                  }
                  plain={bashMode && !asking}
                  readOnly={questions.busy}
                  chipSource={chipSource}
                  projectId={projectId}
                  draftKey={questions.part ? `question:${questions.part.id}` : stashKey}
                  resizeKey={embedded ? "orx:composer-height:side" : "orx:composer-height"}
                  onFiles={asking ? () => {} : addDropped}
                  onPaste={asking ? () => {} : onComposerPaste}
                  onChange={(v, cursor, typed) => {
                    if (asking) {
                      if (v !== questions.answer.note) questions.setNote(v);
                      return;
                    }
                    setComposerCursor(cursor);
                    if (v === draft) return;
                    // Composer commands run rather than send: each fires the moment
                    // its space lands, but not mid-IME-composition, where the text
                    // can transiently look complete.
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
                    setDraft(v);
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
                      // A bare trailing `@` still sends on Enter; `@` is common in prose.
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
                    if (asking) questions.next();
                    else if (bashMode) void runShell();
                    else void send({ queue: matchesKeyboardEvent(e, "Mod+Enter") });
                  }}
                />
                <div className="flex shrink-0 items-center gap-1 p-1.5">
                  <input
                    ref={fileInputRef}
                    type="file"
                    multiple
                    hidden
                    onChange={(e) => {
                      addFiles(Array.from(e.target.files ?? []));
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
                        onClick={() => setFullContextSessionId(fullContext ? null : activeId)}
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
                  {asking ? (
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
                  ) : busy ? (
                    <Tooltip interactive content={m.chat_panel_stop()}>
                      <IconButton className="send-btn" variant="filled" aria-label={m.chat_panel_stop()} onClick={stop}>
                        <X size={16} />
                      </IconButton>
                    </Tooltip>
                  ) : (
                    <Tooltip interactive content={bashMode ? m.chat_panel_run() : m.chat_panel_send()}>
                      <IconButton
                        className={`send-btn ${demoHintVisible && activeHarness?.agentReady ? "ring-2 ring-primary ring-offset-2 ring-offset-background" : ""}`}
                        variant="primary"
                        aria-label={bashMode ? m.chat_panel_run() : m.chat_panel_send()}
                        onClick={() => void (bashMode ? runShell() : send())}
                        disabled={
                          bashMode
                            ? switchingAgent || !shellCommand || (!activeId && !activeHarness?.agentReady)
                            : switchingAgent || !canRun ||
                            (!draft.trim() && annotations.length === 0)
                        }
                      >
                        <CornerDownLeft size={16} />
                      </IconButton>
                    </Tooltip>
                  )}
                </div>
              </div>
            </div>
            <div className="composer-actions flex min-w-0 items-center gap-1 px-1.5 py-1">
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
              {steeringDelegate && activeSession && (
                <Tooltip interactive content={m.chat_notify_parent()}>
                  <IconButton
                    type="button"
                    size="small"
                    className={BAR_BUTTON}
                    aria-label={m.chat_notify_parent()}
                    aria-pressed
                    active
                    onClick={() => stopNotifyingParent(activeSession)}
                  >
                    <Bell size={16} />
                  </IconButton>
                </Tooltip>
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
                      setGoalScope(null);
                      if (sessionGoal) void setGoal("clear");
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
                    onClick={() => void exitPlanMode()}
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
                  onSelect={selectModel}
                  onOpenSettings={() => onSelectMainView("agents")}
                  permissionChoices={activeHarness?.agentReady ? withAutoReviewer(opts?.permissionModes ?? [], activeHarness, uiState?.opencodeReviewModel, composerSelection?.model) : []}
                  defaultPermissionId={opts?.defaultPermissionMode ?? null}
                  onSelectPermission={setPermissionMode}
                  reasoningChoices={activeHarness?.agentReady ? reasoning.choices : []}
                  defaultReasoningId={reasoning.defaultId}
                  onSelectReasoning={setReasoningLevel}
                  disabled={switchingAgent}
                  openRequest={modelPickerRequest}
                  canNudge={!embedded && !contentInert}
                  nativeOptions={openSession?.harness.startsWith("acp:") ? acpOptions.filter((option) => option.category !== "model") : []}
                  onSelectNativeOption={(optionId, value) => {
                    if (!openSession) return;
                    mutSetChatConfiguration.run(workspace, openSession, optionId, value);
                  }}
                />
                <UsageMenu
                  usage={openSession?.contextUsage}
                  busy={busy}
                  harness={composerSelection?.harness}
                  profile={composerSelection?.profile}
                  sessionId={openSession?.id ?? null}
                  remote={runtime.kind === "ssh"}
                  onCompact={activeHarness?.supportsCompaction && openSession ? () => void compactSession() : undefined}
                />
              </div>
            </div>
          </div>
        </div>
      </section>
      <EscapeScope enabled={dataSources.open} onEscape={() => dataSources.setOpen(false)} />
      <EscapeScope enabled={!asking && (skillMenuOpen || mentionMenuOpen)} onEscape={() => setSkillMenuDismissed(true)} />
    </>
  );
}

/** Bar controls sit on the surface tint, where the default surface hover vanishes. */
const BAR_BUTTON = "[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted";

const COMPOSER_HINT_CLASS =
  "flex items-center gap-2.5 mb-2.5 py-2 ps-3.5 pe-2 rounded-lg border border-border bg-surface text-text text-sm leading-normal";
const EMPTY_SKILLS: SkillInfo[] = [];
