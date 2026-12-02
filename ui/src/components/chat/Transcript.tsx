import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useWorkspace } from "../../workspace";
import { chatSearchRanges } from "../../chatSearch";
import { ProjectProposalCard } from "../NoProject";
import { DelegateCard } from "../DelegateCard";
import type { DelegateStatus } from "../../delegates";
import {
  useVirtualizer,
  defaultRangeExtractor,
  elementScroll,
  measureElement as measureVirtualElement,
  type Range as VirtualRange,
} from "@tanstack/react-virtual";
import { LOCAL_PREFIX } from "../../queries/chatState";
import { m } from "../../paraglide/messages.js";
import { autoDir } from "../../i18n";
import { useLocale } from "../../locale";
import {
  fmtNumber,
  type ChatMessage,
  type ChatPart,
  type ChatSession,
  type Project,
  type PromptAnswer,
  type SkillInfo,
} from "../../api";
import { forkPositions } from "../../transcriptTree";
import {
  groupResponseMessages,
  questionsInPlace,
  splitResponseParts,
  isTurnStatusPart,
  questionReplies,
  streamTailTool,
} from "../../chatRendering";
import { recoveryAction as parseRecoveryAction } from "../../chatRecovery";
import { activityInProgress, inputString, permissionActivityLabel, toolActivity } from "../../worklog/activity";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "../../worklog/ActivityLabel";
import type { TabOpenIntent } from "../../tabPreview";
import { DisclosureState } from "./Disclosure";
import { findPartById, type OpenSubagent, type FailureActions } from "./ToolRows";
import { messageHasVisibleContent, Message, startsTurn } from "./Message";

export type DelegateRow = { session: ChatSession; status: DelegateStatus };

/** Memoized transcript: composer keystrokes re-render ChatPanel (draft state
 * lives there), and this boundary keeps them from re-allocating N Message
 * elements and running N memo comparisons. Every prop passed here must stay
 * referentially stable across keystrokes (memoized/useCallback, never inline)
 * or the boundary silently breaks — with that held, typing costs one shallow
 * compare instead of O(messages) work. */
interface AnnouncedToolState {
  status: string;
  part: ChatPart;
}

function latestToolStates(messages: ChatMessage[]): { messageId: string; states: Map<string, AnnouncedToolState> } {
  const states = new Map<string, AnnouncedToolState>();
  let message: ChatMessage | undefined;
  for (let index = messages.length - 1; index >= 0; index--) {
    if (messages[index].role !== "assistant") continue;
    message = messages[index];
    break;
  }
  if (!message) return { messageId: "", states };
  const visit = (parts: ChatPart[], parent: string) => {
    for (const part of parts) {
      const path = `${parent}/${part.id}`;
      if (part.type === "tool" && part.state?.status) {
        states.set(path, { status: part.state.status, part });
      }
      if (part.children?.length) visit(part.children, path);
    }
  };
  visit(message.parts, message.id);
  return { messageId: message.id, states };
}

export function firstPendingPermission(messages: ChatMessage[]): { id: string; path: string; label: string } | null {
  const visit = (parts: ChatPart[], parent: string): { id: string; path: string; label: string } | null => {
    for (const part of parts) {
      const { prompt } = part;
      if (part.type === "prompt" && prompt?.kind === "permission" && !prompt.resolved) {
        const toolInput = prompt.toolInput ?? {};
        const reason = inputString(toolInput, "reason", "description");
        const label = reason || permissionActivityLabel(prompt.tool, toolInput);
        return { id: part.id, path: `${parent}/${part.id}`, label };
      }
      if (part.children?.length) {
        const nested = visit(part.children, `${parent}/${part.id}`);
        if (nested) return nested;
      }
    }
    return null;
  };
  for (const message of messages) {
    if (message.role !== "assistant") continue;
    const pending = visit(message.parts, message.id);
    if (pending) return pending;
  }
  return null;
}

interface TranscriptAnnouncement {
  text: string;
  sequence: number;
}

function useTranscriptAnnouncement(messages: ChatMessage[]): TranscriptAnnouncement {
  const [announcement, setAnnouncement] = useState<TranscriptAnnouncement>({ text: "", sequence: 0 });
  const previous = useRef<{
    transcript: string;
    messageId: string;
    states: Map<string, AnnouncedToolState>;
    permissionPath: string | null;
  } | null>(null);
  useEffect(() => {
    const transcript = messages[0]?.id ?? "";
    const { messageId, states } = latestToolStates(messages);
    const pendingPermission = firstPendingPermission(messages);
    if (!previous.current || previous.current.transcript !== transcript) {
      previous.current = { transcript, messageId, states, permissionPath: pendingPermission?.path ?? null };
      setAnnouncement((current) => ({
        text: pendingPermission ? m.announcement_approval_required({ label: autoDir(pendingPermission.label) }) : "",
        sequence: current.sequence + 1,
      }));
      return;
    }
    const previousStates = previous.current.messageId === messageId ? previous.current.states : new Map<string, AnnouncedToolState>();
    const previousPermissionPath = previous.current.permissionPath;
    const changes = [...states].filter(([path, state]) => previousStates.get(path)?.status !== state.status);
    previous.current = { transcript, messageId, states, permissionPath: pendingPermission?.path ?? null };
    if (pendingPermission && pendingPermission.path !== previousPermissionPath) {
      setAnnouncement((current) => ({
        text: m.announcement_approval_required({ label: autoDir(pendingPermission.label) }),
        sequence: current.sequence + 1,
      }));
      return;
    }
    const turnStatus = changes.find(([, state]) => isTurnStatusPart(state.part))?.[1].part;
    if (turnStatus?.id === "turn-recovery") {
      const action = parseRecoveryAction(turnStatus.state?.input?.recoveryAction);
      setAnnouncement((current) => ({
        text: `${m.announcement_turn_incomplete()}${action ? ` ${action === "retry" ? m.announcement_retry_available() : m.announcement_continue_available()}` : ""}`,
        sequence: current.sequence + 1,
      }));
      return;
    }
    if (turnStatus?.id === "turn-retry") {
      setAnnouncement((current) => ({
        text: m.announcement_cli_retrying(),
        sequence: current.sequence + 1,
      }));
      return;
    }
    const failures = changes.filter(([, state]) => state.status === "error");
    if (failures.length > 0) {
      const labels = failures.slice(0, 2).map(([, state]) => toolActivity(state.part).label).join(", ");
      setAnnouncement((current) => ({
        text: failures.length === 1
          ? m.announcement_tool_failed({ labels })
          : m.announcement_tools_failed({ count: fmtNumber(failures.length), labels }),
        sequence: current.sequence + 1,
      }));
      return;
    }
    const running = changes.filter(([, state]) => state.status === "running");
    if (running.length > 0) {
      const part = running.at(-1)?.[1].part;
      setAnnouncement((current) => ({
        text: part ? activityInProgress(toolActivity(part)).label : m.announcement_running_tool(),
        sequence: current.sequence + 1,
      }));
      return;
    }
    if (changes.some(([, state]) => state.status === "completed")) {
      setAnnouncement((current) => ({ text: m.announcement_tool_completed(), sequence: current.sequence + 1 }));
    }
  }, [messages]);
  return announcement;
}

const TRANSCRIPT_ROW_SIZES_LIMIT = 5_000;

export type FocusedMessage = { sessionId: string; messageId: string; nonce: number; query?: string; partId?: string; spawnPartId?: string };

// Transcripts remount per chat and side chats per tab switch; a request is handled once, not once per mount.
let handledFocusNonce: number | undefined;

export const Transcript = memo(({
  messages: branch,
  scrollRef,
  scrollToEndRef,
  stickToBottom,
  onPinToBottom,
  allMessages,
  canFork,
  onFork,
  onSelectFork,
  busy,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
  onRespond,
  onOpenPlan,
  onOpenSubagent,
  recoveringTurnId,
  onRecover,
  failure,
  skills,
  delegates,
  onOpenDelegate,
  project,
  session,
  focusedMessageId,
  focusedPartId,
  focusNonce,
  searchQuery,
  programmaticScroll,
  highlightName,
  assistantLabel,
  onLeaveFeed,
}: {
  /** The branch on screen, oldest first. */
  messages: ChatMessage[];
  scrollRef: React.RefObject<HTMLDivElement | null>;
  scrollToEndRef: React.RefObject<(() => void) | null>;
  stickToBottom: React.RefObject<boolean>;
  onPinToBottom: () => void;
  /** Every branch, for counting the forks of each turn. */
  allMessages: ChatMessage[];
  /** False greys out the edit control (busy turn, harness not ready). */
  canFork: boolean;
  onFork: (messageId: string, text: string) => void;
  onSelectFork: (leafId: string) => void;
  busy: boolean;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onRespond?: (answer: PromptAnswer) => Promise<boolean>;
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
  onOpenSubagent?: OpenSubagent;
  recoveringTurnId?: string | null;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
  skills?: SkillInfo[];
  /** Chats this one delegated to, oldest first. */
  delegates: DelegateRow[];
  onOpenDelegate?: (sessionId: string) => void;
  /** The chat and its project, for the projects its agent proposes to create. */
  project?: Project;
  session?: ChatSession;
  focusedMessageId?: string | null;
  focusedPartId?: string;
  focusNonce?: number;
  searchQuery?: string;
  /** Where the virtualizer last scrolled, so the bottom pin follows only other scrolls. */
  programmaticScroll: React.RefObject<number | null>;
  highlightName: string;
  /** Names each assistant article, as the Markdown export does. */
  assistantLabel: string;
  /** Ctrl+End and Ctrl+Home leave the feed, forward or back. */
  onLeaveFeed: (forward: boolean) => void;
}) => {
  const { transcriptRowSizes, transcriptDisclosures: disclosures } = useWorkspace();
  useLocale();
  const messages = useMemo(() => questionsInPlace(branch), [branch]);
  // A search hit on a question card lands on the turn it folded into.
  const focusedRowId = useMemo(() => {
    if (messages.some((message) => message.id === focusedMessageId)) return focusedMessageId;
    const card = branch.find((message) => message.id === focusedMessageId);
    return card && messages.find((message) => message.parts.includes(card.parts[0]))?.id;
  }, [branch, messages, focusedMessageId]);
  const replies = useMemo(() => questionReplies(messages), [messages]);
  const activePermissionId = firstPendingPermission(messages)?.id ?? null;
  const responseGroups = useRef<ChatMessage[][]>([]);
  const visibleMessages = useMemo(
    () => {
      responseGroups.current = groupResponseMessages(messages, responseGroups.current);
      return responseGroups.current.filter((group) =>
        group.some((message) => messageHasVisibleContent(message, activePermissionId)));
    },
    [messages, activePermissionId],
  );
  // Each delegate sits under the turn that started it: the last row begun before it was.
  const delegatesByRow = useMemo(() => {
    const rows = new Map<number, DelegateRow[]>();
    for (const delegate of delegates) {
      const { session } = delegate;
      let index = -1;
      visibleMessages.forEach((group, row) => {
        if (group[0].createdAt <= session.createdAt) index = row;
      });
      if (index >= 0) rows.set(index, [...(rows.get(index) ?? []), delegate]);
    }
    return rows;
  }, [visibleMessages, delegates]);
  const proposalsByRow = useMemo(() => new Map(visibleMessages.flatMap((group, row) => {
    const proposals = group.flatMap((message) => message.parts.flatMap((part) => {
      const proposal = part.type === "tool" ? toolActivity(part).projectProposal : undefined;
      return proposal ? [{ id: part.id, proposal }] : [];
    }));
    return proposals.length ? [[row, proposals] as const] : [];
  })), [visibleMessages]);
  // forkPositions indexes only non-local ids, so a local bearer would page as 0/1.
  const positions = useMemo(() => {
    const bearers = visibleMessages.filter(
      (group) => group[0].role === "user" && !group[0].id.startsWith(LOCAL_PREFIX),
    );
    return forkPositions(allMessages, messages, bearers.map((group) => group[0]), (id) => id.startsWith(LOCAL_PREFIX));
  }, [messages, visibleMessages, allMessages]);
  const draftRows = useRef(new Set<string>());
  const [selectedRows, setSelectedRows] = useState<Set<string>>(() => new Set());
  const [focusedRow, setFocusedRow] = useState<string | null>(null);
  const [jumping, setJumping] = useState(false);
  const feedRef = useRef<HTMLDivElement>(null);
  const rowIndexes = useMemo(() => new Map(visibleMessages.flatMap((group, index) => group.map((message) => [message.id, index] as const))), [visibleMessages]);
  const targetIndex = focusedRowId ? rowIndexes.get(focusedRowId) : undefined;
  const getItemKey = useCallback((index: number) => visibleMessages[index][0].id, [visibleMessages]);
  const rangeExtractor = useCallback((range: VirtualRange) => {
    const indexes = new Set(defaultRangeExtractor(range));
    for (const id of [...selectedRows, ...(focusedRow ? [focusedRow] : [])]) {
      const index = rowIndexes.get(id);
      if (index !== undefined) indexes.add(index);
    }
    for (const id of draftRows.current) {
      const row = scrollRef.current?.querySelector(`[data-message-id="${CSS.escape(id)}"]`);
      const index = rowIndexes.get(id);
      if (index !== undefined && row?.querySelector("input, textarea, [contenteditable=true]")) indexes.add(index);
      else draftRows.current.delete(id);
    }
    if (jumping && targetIndex !== undefined) indexes.add(targetIndex);
    return [...indexes].sort((a, b) => a - b);
  }, [rowIndexes, focusedRow, selectedRows, jumping, targetIndex, scrollRef]);
  // The virtualizer re-estimates every unmeasured row whenever a message streams; groups keep their identity until they change.
  const estimates = useRef(new WeakMap<ChatMessage[], number>());
  const estimateSize = useCallback((index: number) => {
    const group = visibleMessages[index];
    const cached = estimates.current.get(group);
    if (cached !== undefined) return cached;
    const user = group[0].role === "user";
    const response = user ? null : splitResponseParts(group, false);
    const parts = response?.answer ?? group[0].parts;
    const text = parts.filter((part) => part.type === "text" || part.type === "steer").map((part) => part.text ?? "").join("\n");
    const width = scrollRef.current?.querySelector(".chat-thread-inner")?.clientWidth ?? 760;
    const columns = Math.max(20, Math.floor((width - 32) / 8));
    const lines = text.split("\n").reduce((total, line) => total + Math.max(1, Math.ceil(line.length / columns)), 0);

    const size = (user ? 56 : response?.work.length ? 72 : 32) + lines * 26;
    estimates.current.set(group, size);
    return size;
  }, [visibleMessages, scrollRef]);
  // Seed via the measurement cache, not estimateSize, so remembered rows count as measured for anchoring.
  const [initialMeasurementsCache] = useState(() => visibleMessages.flatMap((group, index) => {
    const remembered = transcriptRowSizes.get(group[0].id);
    if (!remembered || remembered.width !== scrollRef.current?.offsetWidth) return [];
    const { size } = remembered;
    return [{ key: group[0].id, index, start: 0, end: size, size, lane: 0 }];
  }));
  // Offscreen rows keep their old height through a resize, so each height carries its measuring width.
  const measuredWidths = useRef(new Map<string, number>());
  const transcriptColumn = scrollRef.current?.querySelector(".chat-thread-inner");
  const virtualizer = useVirtualizer({
    useFlushSync: false,
    count: visibleMessages.length,
    getScrollElement: () => scrollRef.current,
    getItemKey,
    estimateSize,
    directDomUpdates: true,
    directDomUpdatesMode: "position",
    scrollMargin: Number.parseFloat(transcriptColumn ? getComputedStyle(transcriptColumn).paddingTop : "0") || 0,
    initialMeasurementsCache,
    measureElement: (element, entry, instance) => {
      const id = element.getAttribute("data-message-id");
      // Entry-less calls may return the cached size unmeasured; width is read live since scrollRect lags row observers.
      if (id && (entry || !instance.itemSizeCache.has(id))) measuredWidths.current.set(id, instance.scrollElement?.offsetWidth ?? 0);
      return measureVirtualElement(element, entry, instance);
    },
    overscan: 4,
    initialRect: { width: scrollRef.current?.clientWidth ?? 0, height: scrollRef.current?.clientHeight ?? 0 },
    initialOffset: () => {
      const remembered = new Map(initialMeasurementsCache.map((item) => [item.key, item.size]));
      const estimated = visibleMessages.reduce((total, group, index) => total + (remembered.get(group[0].id) ?? estimateSize(index)), 0);
      return Math.max(0, estimated - (scrollRef.current?.clientHeight ?? 0));
    },
    anchorTo: stickToBottom.current ? "end" : "start",
    followOnAppend: true,
    scrollEndThreshold: 60,
    rangeExtractor,
    scrollToFn: (offset, options, instance) => {
      // virtual-core passes size corrections with the last scroll event's offset; apply them to the live scrollTop so a scroll since isn't undone.
      const element = instance.scrollElement;
      const target = options.adjustments === undefined ? offset : (element?.scrollTop ?? offset) + options.adjustments;
      // A write that leaves scrollTop in place fires no scroll event, and a stale record would claim the user's next one.
      const landing = element ? Math.max(0, Math.min(target, element.scrollHeight - element.clientHeight)) : target;
      programmaticScroll.current = element && Math.abs(landing - element.scrollTop) < 0.5 ? null : landing;
      elementScroll(target, { behavior: options.behavior }, instance);
    },
  });
  const setFeed = useCallback((node: HTMLDivElement | null) => { feedRef.current = node; virtualizer.containerRef(node); }, [virtualizer]);
  useLayoutEffect(() => {
    const scroll = () => virtualizer.scrollToOffset(scrollRef.current?.scrollHeight ?? 0);
    scrollToEndRef.current = scroll;
    onPinToBottom();
    return () => { scrollToEndRef.current = null; };
  }, [virtualizer, scrollToEndRef, onPinToBottom, scrollRef]);
  useLayoutEffect(() => () => {
    for (const [key, size] of virtualizer.itemSizeCache) {
      const id = String(key);
      const width = measuredWidths.current.get(id) ?? transcriptRowSizes.get(id)?.width;
      transcriptRowSizes.delete(id);
      if (width !== undefined) transcriptRowSizes.set(id, { size, width });
    }
    for (const id of transcriptRowSizes.keys()) {
      if (transcriptRowSizes.size <= TRANSCRIPT_ROW_SIZES_LIMIT) break;
      transcriptRowSizes.delete(id);
    }
  }, [virtualizer, transcriptRowSizes]);
  useEffect(() => {
    const retainSelection = () => {
      const selection = window.getSelection();
      const next = new Set<string>();
      if (selection && !selection.isCollapsed && selection.rangeCount) {
        const range = selection.getRangeAt(0);
        for (const row of scrollRef.current?.querySelectorAll<HTMLElement>("[data-message-id]") ?? []) {
          if (range.intersectsNode(row) && row.dataset.messageId) next.add(row.dataset.messageId);
        }
      }
      setSelectedRows((current) => current.size === next.size && [...next].every((id) => current.has(id)) ? current : next);
    };
    document.addEventListener("selectionchange", retainSelection);
    return () => document.removeEventListener("selectionchange", retainSelection);
  }, [scrollRef]);
  const [markedRowId, setMarkedRowId] = useState<string | null>(null);
  useLayoutEffect(() => {
    const scroll = scrollRef.current;
    const feed = feedRef.current;
    if (!scroll || !feed || targetIndex === undefined || focusNonce === undefined || handledFocusNonce === focusNonce) return;
    handledFocusNonce = focusNonce;
    const rowId = virtualizer.options.getItemKey(targetIndex);
    const selector = `[data-message-id="${CSS.escape(String(rowId))}"]`;
    const current = feed.querySelector<HTMLElement>(selector);
    const requestedPart = focusedPartId ? current?.querySelector(`[data-part-id="${CSS.escape(focusedPartId)}"]`) : null;
    if (!current || focusedPartId && (!requestedPart || requestedPart.closest("[inert], [aria-hidden=true]")) || Math.abs(current.getBoundingClientRect().top - scroll.getBoundingClientRect().top) > scroll.clientHeight * 2) feed.style.visibility = "hidden";
    stickToBottom.current = false;
    virtualizer.setOptions({ ...virtualizer.options, anchorTo: "start" });
    setMarkedRowId(String(rowId));
    setJumping(true);
    let frame = 0, stable = 0, attempts = 0;
    let observer: ResizeObserver | undefined;
    let stopped = false;
    const finish = () => { feed.style.visibility = ""; setJumping(false); };
    const cancel = () => { stopped = true; cancelAnimationFrame(frame); observer?.disconnect(); finish(); };
    const step = () => {
      if (stopped) return;
      const row = feed.querySelector<HTMLElement>(selector);
      if (!row) { if (attempts++ < 12) frame = requestAnimationFrame(step); else finish(); return; }
      virtualizer.resizeItem(targetIndex, row.getBoundingClientRect().height);
      const anchor = () => {
        const part = focusedPartId ? row.querySelector<HTMLElement>(`[data-part-id="${CSS.escape(focusedPartId)}"]`) : null;
        const range = searchQuery ? chatSearchRanges(part ?? row, searchQuery)[0] : undefined;
        return range?.getBoundingClientRect() ?? part?.getBoundingClientRect() ?? row.getBoundingClientRect();
      };
      const desired = Math.min(160, scroll.clientHeight / 3);
      const offset = Math.max(0, Math.min(scroll.scrollHeight - scroll.clientHeight, scroll.scrollTop + anchor().top - scroll.getBoundingClientRect().top - desired));
      const delta = offset - scroll.scrollTop;
      if (Math.abs(delta) > 0.5) { stable = 0; virtualizer.scrollToOffset(offset); }
      else stable++;
      if (stable < 2 && attempts++ < 12) { frame = requestAnimationFrame(step); return; }
      finish();
      if (!document.activeElement?.closest("[role=search]")) row.focus({ preventScroll: true });
      const anchoredAt = anchor().top - scroll.getBoundingClientRect().top;
      observer = new ResizeObserver(() => {
        const delta = anchor().top - scroll.getBoundingClientRect().top - anchoredAt;
        if (!stopped && !stickToBottom.current && Math.abs(delta) > 0.5) virtualizer.scrollToOffset(scroll.scrollTop + delta);
      });
      observer.observe(row);
    };
    frame = requestAnimationFrame(step);
    scroll.addEventListener("wheel", cancel, { passive: true });
    scroll.addEventListener("touchstart", cancel, { passive: true });
    scroll.addEventListener("pointerdown", cancel);
    scroll.addEventListener("keydown", cancel);
    return () => {
      cancel();
      scroll.removeEventListener("wheel", cancel);
      scroll.removeEventListener("touchstart", cancel);
      scroll.removeEventListener("pointerdown", cancel);
      scroll.removeEventListener("keydown", cancel);
    };
  }, [focusedRowId, focusedPartId, focusNonce, targetIndex, searchQuery, scrollRef, virtualizer, stickToBottom]);
  const virtualItems = virtualizer.getVirtualItems();
  useLayoutEffect(() => {
    if (!("highlights" in CSS) || typeof Highlight === "undefined") return;
    const row = focusedRowId ? feedRef.current?.querySelector<HTMLElement>("[data-search-target=true]") : null;
    if (!row || !searchQuery) { CSS.highlights.delete(highlightName); return; }
    const part = focusedPartId ? row.querySelector<HTMLElement>(`[data-part-id="${CSS.escape(focusedPartId)}"]`) : null;
    const highlight = new Highlight(...chatSearchRanges(part ?? row, searchQuery));
    CSS.highlights.set(highlightName, highlight);
    return () => { if (CSS.highlights.get(highlightName) === highlight) CSS.highlights.delete(highlightName); };
  }, [focusedRowId, focusedPartId, searchQuery, highlightName, virtualItems]);
  useEffect(() => {
    if (!markedRowId) return;
    const timer = window.setTimeout(() => setMarkedRowId(null), 1600);
    return () => window.clearTimeout(timer);
  }, [markedRowId]);
  useLayoutEffect(() => {
    const scroll = scrollRef.current;
    const row = focusedRow ? scroll?.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(focusedRow)}"]`) : null;
    // Focus in a row's portaled menu or viewer still marks the row, which keeps it mounted, but stays where it is.
    if (!scroll || !row || row.contains(document.activeElement) || !scroll.contains(document.activeElement)) return;
    row.focus({ preventScroll: true });
    const viewport = scroll.getBoundingClientRect();
    const bounds = row.getBoundingClientRect();
    if (bounds.top >= viewport.top && bounds.bottom <= viewport.bottom) return;
    virtualizer.scrollToIndex(Number(row.dataset.index), { align: bounds.height > viewport.height ? "start" : "auto" });
  }, [focusedRow, scrollRef, virtualizer]);
  const activeMessage = messages.at(-1);
  const transcriptAnnouncement = useTranscriptAnnouncement(messages);
  const pendingTailTool = busy ? streamTailTool(messages) : null;
  const userLabel = m.chat_export_you();
  const headingPrefix = useId();
  // A later agent turn takes a failed turn's place; shell exchanges and local send errors start none.
  let latestTurnRow = visibleMessages.length - 1;
  while (latestTurnRow > 0 && !visibleMessages[latestTurnRow].some(startsTurn)) latestTurnRow--;
  return (
    <>
      <span className="sr-only" role="status" aria-live="polite">
        <span key={transcriptAnnouncement.sequence}>{transcriptAnnouncement.text}</span>
      </span>
      {/* The WAI-ARIA feed pattern: assistive technology moves focus between articles, and the virtualizer mounts around it. */}
      <div
        role="feed"
        aria-label={m.chat_messages_feed()}
        aria-busy={jumping}
        className="relative"
        ref={setFeed}
        onKeyDown={(event) => {
          const { target } = event;
          if (!(target instanceof HTMLElement) || target.isContentEditable || target.matches("input, textarea, select")) return;
          if (event.altKey || event.metaKey || event.shiftKey) return;
          if (event.ctrlKey && (event.key === "Home" || event.key === "End")) {
            event.preventDefault();
            onLeaveFeed(event.key === "End");
            return;
          }
          const step = event.ctrlKey ? 0 : event.key === "PageDown" ? 1 : event.key === "PageUp" ? -1 : 0;
          const article = target.closest<HTMLElement>("[role=article]");
          const next = step && article ? visibleMessages[Number(article.dataset.index) + step] : undefined;
          if (!next) return;
          event.preventDefault();
          setFocusedRow(next[0].id);
        }}
      >
      {virtualItems.map((item) => {
        const group = visibleMessages[item.index];
        const m = group[group.length - 1];
        const rowId = group[0].id;
        const headingId = `${headingPrefix}${rowId}`;
        let expansionState = disclosures.get(rowId);
        if (!expansionState) { expansionState = new Map(); disclosures.set(rowId, expansionState); }
        const isTarget = group.some((message) => message.id === focusedRowId);
        const answerText = isTarget && searchQuery ? splitResponseParts(group, false).answer.map((part) => part.text ?? "").join("\n").toLowerCase() : "";
        const revealWork = isTarget && (jumping || handledFocusNonce !== focusNonce) && ((focusedPartId && splitResponseParts(group, false).work.some((turn) => findPartById(turn.parts, focusedPartId)))
          || searchQuery && !searchQuery.toLowerCase().split(/\s+/u).every((term) => answerText.includes(term)));

        // A session owns one turn slot, so one recovery disables every status
        // card until its durable admission resolves.
        const recoveryDisabled = busy || recoveringTurnId !== null;
        const latest = item.index === latestTurnRow;
        return (
          <div
            key={rowId}
            role="article"
            tabIndex={0}
            aria-labelledby={headingId}
            aria-posinset={item.index + 1}
            aria-setsize={visibleMessages.length}
            data-index={item.index}
            data-message-id={rowId}
            data-search-target={isTarget || undefined}
            ref={virtualizer.measureElement}
            className={`absolute left-0 w-full isolate outline-none before:-z-10 before:pointer-events-none before:absolute before:-inset-x-2 before:-top-2 before:bottom-2 before:rounded-lg before:bg-highlight before:transition-opacity before:duration-700 motion-reduce:before:transition-none after:pointer-events-none after:absolute after:-inset-x-2 after:-top-2 after:bottom-2 after:rounded-lg focus-visible:after:outline-2 focus-visible:after:outline-focus ${rowId === markedRowId ? "before:opacity-60" : "before:opacity-0"}`}
            onClickCapture={(event) => {
              if (!(event.target instanceof Element) || !event.target.closest("[data-work-toggle]")) return;
              stickToBottom.current = false;
              virtualizer.setOptions({ ...virtualizer.options, anchorTo: "start" });
            }}
            onInputCapture={() => draftRows.current.add(rowId)}
            // Screen readers can move focus through every row as they read, so focus holds a row only while it lasts.
            onFocusCapture={() => setFocusedRow(rowId)}
            onBlur={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget)) setFocusedRow((current) => current === rowId ? null : current);
            }}
          >
          {/* Bleeds to the pane edges: WebKit anchors a press beside an absolutely positioned row at the feed's first character. */}
          <div className="-mx-[100vw] px-[100vw] pb-4">
          {/* NVDA leaves article names unspoken by default, so a hidden heading names the author. A reply nests under its prompt. */}
          {group[0].role === "user"
            ? <h5 id={headingId} className="sr-only select-none">{userLabel}</h5>
            : <h6 id={headingId} className="sr-only select-none">{assistantLabel}</h6>}
          <DisclosureState value={expansionState}>
          <Message
            message={m}
            expansionState={expansionState}
            revealNonce={revealWork ? focusNonce : undefined}
            revealPartId={focusedPartId}
            responseMessages={group}
            replies={replies}
            forkCount={positions.get(m.id)?.count}
            forkIndex={positions.get(m.id)?.index}
            forkPrevId={positions.get(m.id)?.prevId}
            forkNextId={positions.get(m.id)?.nextId}
            forkDisabled={!canFork}
            branchDisabled={busy}
            onFork={onFork}
            onSelectFork={onSelectFork}
            activePermissionId={activePermissionId}
            pendingTailToolId={pendingTailTool?.messageId === m.id ? pendingTailTool.toolId : null}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
            onOpenSpawnedSession={onOpenSpawnedSession}
            runExperimentName={runExperimentName}
            onOpenExperiment={onOpenExperiment}
            experimentName={experimentName}
            onRespond={onRespond}
            onOpenPlan={onOpenPlan}
            onOpenSubagent={onOpenSubagent}
            busy={recoveryDisabled}
            recoveringTurnId={recoveringTurnId}
            onRecover={latest ? onRecover : undefined}
            failure={latest ? failure : undefined}
            skills={skills}
            predictTextTail={busy && m === activeMessage && m.role === "assistant"}
          />
          </DisclosureState>
          {onOpenDelegate && delegatesByRow.has(item.index) && (
            <div className="mt-3 flex flex-col gap-2">
              {delegatesByRow.get(item.index)?.map(({ session, status }) => (
                <DelegateCard key={session.id} session={session} status={status} onOpen={onOpenDelegate} />
              ))}
            </div>
          )}
          {proposalsByRow.has(item.index) && (
            <div className="mt-3 flex flex-col gap-2">
              {proposalsByRow.get(item.index)?.map(({ id, proposal }) => (
                <ProjectProposalCard key={id} id={id} proposal={proposal} proposedAt={visibleMessages[item.index][0].createdAt} project={project} session={session} />
              ))}
            </div>
          )}
          </div>
          </div>
        );
      })}
      </div>
    </>
  );
});
