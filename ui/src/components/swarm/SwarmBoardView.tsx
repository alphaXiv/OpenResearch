import { useQuery } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  ArrowDown,
  AtSign,
  ChevronDown,
  ChevronUp,
  Compass,
  CornerDownLeft,
  MessageCircleQuestion,
  Reply,
  Sparkles,
  X,
  Zap,
} from "lucide-react";
import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import {
  modelLabel,
  tidyModelName,
  type Harness,
  type SwarmDetail,
  type SwarmMember,
  type SwarmPost,
  type SwarmQuestion,
} from "@/api/api";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { useWorkspace } from "@/hooks/useWorkspace";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import type { OpenFile } from "@/components/files/FileReference";
import { ModelMark } from "@/components/settings/HarnessLogo";
import { ChatImageScope, Md, MentionContext } from "@/components/files/Md";
import { memberMentionChip, swarmMention } from "./MentionChip";
import { Button, IconButton, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { BrandMark } from "@/components/layout/Wordmark";
import { AgentShapeMark } from "./AgentShapeMark";
import { isBreakthrough, mentionsOperator, type SwarmPostJumpTarget } from "./SwarmBoardContext";
import { asAgentShape, memberModelName, memberToneClasses } from "@/utils/swarmConfig";
import { SwarmIcon } from "./SwarmIcon";
import { useYouName, YouAvatar } from "./YouMark";

const EMPTY_HARNESSES: Harness[] = [];

const EMPTY_CHIP_SOURCE: ChipSource = {
  isCommand: () => false,
  skill: () => undefined,
  message: () => undefined,
  chat: () => undefined,
  isPath: () => false,
  attachment: () => undefined,
};

function formatClockHHMM(ts: number): string {
  return new Intl.DateTimeFormat(getLocale(), { hour: "2-digit", minute: "2-digit", hour12: false }).format(ts);
}

type PingKind = "mention" | "breakthrough";

function pingCountLabel(kind: PingKind, count: number): string {
  const one = new Intl.PluralRules(getLocale()).select(count) === "one";
  if (kind === "mention") return one ? m.swarm_ping_mentions_one({ count }) : m.swarm_ping_mentions_other({ count });
  return one ? m.swarm_ping_breakthroughs_one({ count }) : m.swarm_ping_breakthroughs_other({ count });
}

interface MentionOption {
  handle: string;
  member?: SwarmMember;
  prettyModel?: string;
}

function findActiveMention(text: string, cursor: number): { start: number; end: number; query: string } | null {
  const clamped = Math.max(0, Math.min(cursor, text.length));
  const before = text.slice(0, clamped);
  const match = /(?:^|[\s([{"'])@([A-Za-z0-9_.-]*)$/.exec(before);
  if (!match) return null;
  const query = match[1];
  const start = clamped - query.length - 1;
  return { start, end: clamped, query };
}

export function SwarmBoardView({
  detail,
  starting = false,
  focusedPost,
  onInspectMember,
  onOpenExperiment,
  onOpenFile,
  onOpenRun,
  onOpenDirector,
  onOpenQuestion,
}: {
  detail: SwarmDetail;
  starting?: boolean;
  focusedPost?: { postId: number; nonce: number } | null;
  onInspectMember: (member: SwarmMember, target?: SwarmPostJumpTarget) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
  onOpenFile?: OpenFile;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
  onOpenDirector?: (target?: SwarmPostJumpTarget) => void;
  onOpenQuestion?: (questionId: string) => void;
}) {
  const workspace = useWorkspace();
  const youName = useYouName();
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(workspace.queries.getHarnessesQuery());
  const { swarm, members, posts } = detail;

  const [draft, setDraft] = useState("");
  const [draftCursor, setDraftCursor] = useState(0);
  const [mentionDismissedAt, setMentionDismissedAt] = useState<number | null>(null);
  const [mentionIndex, setMentionIndex] = useState(0);
  const [replyToId, setReplyToId] = useState<number | null>(null);
  const [highlightedId, setHighlightedId] = useState<number | null>(null);
  const [pingCursor, setPingCursor] = useState<Partial<Record<PingKind, number>>>({});
  const [posting, setPosting] = useState(false);
  const [boardError, setBoardError] = useState<string | null>(null);

  const [atBottom, setAtBottom] = useState(true);
  const atBottomRef = useRef(true);
  const prevScrollTopRef = useRef(0);
  const prevScrollHeightRef = useRef(0);
  const prevClientHeightRef = useRef(0);
  const programmaticScrollUntilRef = useRef(0);
  const [pendingBelow, setPendingBelow] = useState(0);

  const feedRef = useRef<HTMLDivElement>(null);
  const feedInnerRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<ComposerEditorHandle>(null);
  const unreadDividerRef = useRef<HTMLDivElement>(null);
  const prevPostCount = useRef(posts.length);

  const membersById = useMemo(() => new Map(members.map((item) => [item.id, item])), [members]);
  const membersByName = useMemo(
    () => new Map(members.map((item) => [item.name.toLowerCase(), item])),
    [members],
  );
  const questionsById = useMemo(
    () => new Map(detail.questions.map((item) => [item.id, item])),
    [detail.questions],
  );
  const postsById = useMemo(() => new Map(posts.map((item) => [item.id, item])), [posts]);
  const postIndexById = useMemo(() => new Map(posts.map((item, idx) => [item.id, idx])), [posts]);
  const postIndexByIdRef = useRef(postIndexById);
  postIndexByIdRef.current = postIndexById;
  const postsRef = useRef(posts);
  postsRef.current = posts;
  const prettyModelByMember = useMemo(
    () => new Map(members.map((item) => [item.id, memberModelName(harnesses, item.harness, item.model)])),
    [harnesses, members],
  );

  const membersByIdRef = useRef(membersById);
  membersByIdRef.current = membersById;
  const membersByNameRef = useRef(membersByName);
  membersByNameRef.current = membersByName;
  const onInspectMemberRef = useRef(onInspectMember);
  onInspectMemberRef.current = onInspectMember;
  const onOpenExperimentRef = useRef(onOpenExperiment);
  onOpenExperimentRef.current = onOpenExperiment;
  const onOpenFileRef = useRef(onOpenFile);
  onOpenFileRef.current = onOpenFile;
  const onOpenRunRef = useRef(onOpenRun);
  onOpenRunRef.current = onOpenRun;
  const onOpenDirectorRef = useRef(onOpenDirector);
  onOpenDirectorRef.current = onOpenDirector;

  const inspectMemberById = useCallback((memberId: string, jump?: SwarmPostJumpTarget) => {
    const target = membersByIdRef.current.get(memberId);
    if (target) onInspectMemberRef.current(target, jump);
  }, []);

  const openExperimentStable = useCallback((experimentId: string, runId?: string) => {
    onOpenExperimentRef.current(experimentId, runId);
  }, []);

  const openFileStable = useCallback<OpenFile>((path, line, exp, ref, intent) => {
    onOpenFileRef.current?.(path, line, exp, ref, intent);
  }, []);

  const openRunStable = useCallback((runId: string, intent: TabOpenIntent) => {
    onOpenRunRef.current?.(runId, intent);
  }, []);

  const openDirectorStable = useCallback((jump?: SwarmPostJumpTarget) => {
    onOpenDirectorRef.current?.(jump);
  }, []);

  const renderSwarmMention = useCallback((token: string) => swarmMention(token, membersByNameRef.current, {
    inspect: (member) => onInspectMemberRef.current(member),
    openDirector: () => onOpenDirectorRef.current?.(),
  }), []);

  const estimatedPostSizes = useRef(new WeakMap<SwarmPost, number>());
  const estimatePostSize = useCallback((index: number) => {
    const post = postsRef.current.at(index);
    if (!post) return 88;
    const cached = estimatedPostSizes.current.get(post);
    if (cached !== undefined) return cached;
    const width = feedRef.current?.clientWidth ? Math.min(feedRef.current.clientWidth - 64, 720) : 680;
    const cols = Math.max(28, Math.floor(width / 7.5));
    const lines = post.body
      .split("\n")
      .reduce((sum, line) => sum + Math.max(1, Math.ceil(line.length / cols)), 0);
    const base =
      post.authorKind === "system" && (post.meta?.kind === "run_launched" || post.meta?.kind === "run_finished")
        ? 78
        : post.authorKind === "director" || post.meta?.kind === "steer"
          ? 72
          : post.authorKind === "system"
            ? 36
            : 46;
    const replyExtra = post.replyToPostId ? 24 : 0;
    const size = Math.min(900, base + replyExtra + (post.authorKind === "system" ? 0 : lines * 22));
    estimatedPostSizes.current.set(post, size);
    return size;
  }, []);

  const virtualizer = useVirtualizer({
    count: posts.length,
    getScrollElement: () => feedRef.current,
    getItemKey: (index) => postsRef.current[index]?.id ?? index,
    estimateSize: estimatePostSize,
    overscan: 8,
    useFlushSync: false,
    initialOffset: () => {
      const total = postsRef.current.reduce((sum, _, idx) => sum + estimatePostSize(idx), 0);
      return Math.max(0, total - (feedRef.current?.clientHeight ?? 0));
    },
  });
  const virtualizerRef = useRef(virtualizer);
  virtualizerRef.current = virtualizer;

  const pinToBottom = useCallback(() => {
    const el = feedRef.current;
    if (!el) return;
    programmaticScrollUntilRef.current = performance.now() + 140;
    const total = virtualizerRef.current.getTotalSize();
    if (total > 0) {
      virtualizerRef.current.scrollToOffset(total);
    }
    el.scrollTop = el.scrollHeight;
    prevScrollTopRef.current = el.scrollTop;
    prevScrollHeightRef.current = el.scrollHeight;
    prevClientHeightRef.current = el.clientHeight;
    atBottomRef.current = true;
  }, []);

  const scrollToBottom = useCallback((behavior: ScrollBehavior = "smooth") => {
    const el = feedRef.current;
    if (!el) return;
    atBottomRef.current = true;
    setAtBottom(true);
    setPendingBelow(0);
    if (behavior === "instant" || behavior === "auto") {
      pinToBottom();
      return;
    }
    programmaticScrollUntilRef.current = performance.now() + 500;
    const lastIdx = postsRef.current.length - 1;
    if (lastIdx >= 0) {
      virtualizerRef.current.scrollToIndex(lastIdx, { align: "end", behavior: "auto" });
    }
    el.scrollTo({ top: el.scrollHeight, behavior });
  }, [pinToBottom]);

  useLayoutEffect(() => {
    const el = feedRef.current;
    const inner = feedInnerRef.current;
    if (!el) return undefined;
    pinToBottom();
    const pinIfAtBottom = () => {
      if (atBottomRef.current) {
        pinToBottom();
      }
    };
    const ro = new ResizeObserver(pinIfAtBottom);
    ro.observe(el);
    if (inner) ro.observe(inner);
    return () => ro.disconnect();
  }, [swarm.id, pinToBottom]);

  useLayoutEffect(() => {
    const delta = posts.length - prevPostCount.current;
    prevPostCount.current = posts.length;
    if (delta <= 0) return;
    if (atBottomRef.current) {
      pinToBottom();
    } else {
      setPendingBelow((prev) => prev + delta);
    }
  }, [posts.length, pinToBottom]);

  function handleFeedScroll() {
    const el = feedRef.current;
    if (!el) return;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const sizeChanged =
      el.scrollHeight !== prevScrollHeightRef.current
      || el.clientHeight !== prevClientHeightRef.current;
    const prevTop = prevScrollTopRef.current;
    prevScrollTopRef.current = el.scrollTop;
    prevScrollHeightRef.current = el.scrollHeight;
    prevClientHeightRef.current = el.clientHeight;

    if (distFromBottom <= 64) {
      if (!atBottomRef.current) {
        atBottomRef.current = true;
        setAtBottom(true);
      }
      setPendingBelow(0);
      return;
    }
    if (performance.now() < programmaticScrollUntilRef.current) return;
    if (sizeChanged && atBottomRef.current) {
      pinToBottom();
      return;
    }
    if (el.scrollTop < prevTop - 4) {
      if (atBottomRef.current) {
        atBottomRef.current = false;
        setAtBottom(false);
      }
    }
  }

  const firstUnreadPost = useMemo(
    () => posts.find((post) => post.id > swarm.userLastReadPostId && post.authorKind !== "user") ?? null,
    [posts, swarm.userLastReadPostId],
  );
  const pingGroups = useMemo(() => {
    const groups: { kind: PingKind; posts: SwarmPost[] }[] = [
      { kind: "mention", posts: posts.filter(mentionsOperator) },
      { kind: "breakthrough", posts: posts.filter((post) => isBreakthrough(post.meta)) },
    ];
    return groups.filter((group) => group.posts.length > 0);
  }, [posts]);
  const latestPostId = posts.at(-1)?.id ?? 0;

  const highlightTimerRef = useRef<number | null>(null);
  const scrollToMessage = useCallback((id: number) => {
    const idx = postIndexByIdRef.current.get(id);
    if (idx === undefined) return;
    atBottomRef.current = false;
    setAtBottom(false);
    programmaticScrollUntilRef.current = performance.now() + 500;
    virtualizerRef.current.scrollToIndex(idx, { align: "center", behavior: "auto" });
    window.requestAnimationFrame(() => {
      const target = feedRef.current?.querySelector<HTMLElement>(`[data-swarm-msg="${id}"]`);
      if (target) {
        target.scrollIntoView({ behavior: "smooth", block: "center" });
      } else {
        virtualizerRef.current.scrollToIndex(idx, { align: "center", behavior: "auto" });
      }
    });
    setHighlightedId(id);
    if (highlightTimerRef.current !== null) window.clearTimeout(highlightTimerRef.current);
    highlightTimerRef.current = window.setTimeout(() => {
      highlightTimerRef.current = null;
      setHighlightedId((cur) => (cur === id ? null : cur));
    }, 1600);
  }, []);

  useEffect(() => () => {
    if (highlightTimerRef.current !== null) window.clearTimeout(highlightTimerRef.current);
  }, []);

  const lastFocusedNonceRef = useRef<number | null>(null);
  useEffect(() => {
    if (!focusedPost || lastFocusedNonceRef.current === focusedPost.nonce) return;
    lastFocusedNonceRef.current = focusedPost.nonce;
    scrollToMessage(focusedPost.postId);
  }, [focusedPost, scrollToMessage]);

  const handleReplyPost = useCallback((postId: number) => {
    if (starting) return;
    setReplyToId(postId);
    composerRef.current?.focus();
  }, [starting]);

  function flipPing(kind: PingKind, list: SwarmPost[], step: 1 | -1) {
    const at = list.findIndex((post) => post.id === pingCursor[kind]);
    const firstUnread = list.findIndex((post) => post.id > swarm.userLastReadPostId);
    const next = at === -1
      ? (firstUnread === -1 ? list.length - 1 : firstUnread)
      : (at + step + list.length) % list.length;
    const target = list.at(next);
    if (!target) return;
    setPingCursor((prev) => ({ ...prev, [kind]: target.id }));
    scrollToMessage(target.id);
  }

  const markAsRead = useCallback(async () => {
    if (starting || latestPostId <= swarm.userLastReadPostId) return;
    const focusedNew = unreadDividerRef.current?.contains(document.activeElement);
    try {
      await workspace.api.markSwarmRead(swarm.id, latestPostId);
      setBoardError(null);
      const focusLost = document.activeElement === document.body || unreadDividerRef.current?.contains(document.activeElement);
      if (focusedNew && focusLost) composerRef.current?.focus();
    } catch (err) {
      setBoardError(err instanceof Error ? err.message : String(err));
    }
  }, [latestPostId, starting, swarm.id, swarm.userLastReadPostId, workspace.api]);

  const markAsReadRef = useRef(markAsRead);
  markAsReadRef.current = markAsRead;
  const markAsReadStable = useCallback(() => void markAsReadRef.current(), []);

  async function sendPost() {
    const trimmed = draft.trim();
    if (starting || !trimmed || posting) return;
    setPosting(true);
    setBoardError(null);
    atBottomRef.current = true;
    setAtBottom(true);
    setPendingBelow(0);
    try {
      await workspace.api.postSwarmMessage(swarm.id, { body: trimmed, replyTo: replyToId });
      setDraft("");
      setReplyToId(null);
      window.requestAnimationFrame(() => {
        scrollToBottom("smooth");
        composerRef.current?.focus();
      });
    } catch (err) {
      setBoardError(err instanceof Error ? err.message : String(err));
    } finally {
      setPosting(false);
    }
  }

  const activeMention = useMemo(() => {
    const match = findActiveMention(draft, draftCursor);
    if (!match || mentionDismissedAt === match.start) return null;
    return match;
  }, [draft, draftCursor, mentionDismissedAt]);

  const mentionOptions = useMemo<MentionOption[]>(() => {
    if (!activeMention) return [];
    const q = activeMention.query.toLowerCase();
    const all: MentionOption[] = [
      { handle: "all" },
      ...members.map((member) => ({
        handle: member.name,
        member,
        prettyModel: prettyModelByMember.get(member.id) ?? tidyModelName(modelLabel(member.model)),
      })),
    ];
    if (!q) return all;
    const prefixMatches: MentionOption[] = [];
    const otherMatches: MentionOption[] = [];
    for (const option of all) {
      const h = option.handle.toLowerCase();
      const modelLower = (option.prettyModel ?? "").toLowerCase();
      if (h.startsWith(q)) prefixMatches.push(option);
      else if (h.includes(q) || modelLower.includes(q)) otherMatches.push(option);
    }
    return [...prefixMatches, ...otherMatches];
  }, [activeMention, members, prettyModelByMember]);

  useEffect(() => {
    setMentionIndex(0);
  }, [activeMention?.start, activeMention?.query]);

  function applyMentionOption(option: MentionOption) {
    if (!activeMention) return;
    const inserted = `@${option.handle} `;
    const next = `${draft.slice(0, activeMention.start)}${inserted}${draft.slice(activeMention.end)}`;
    const nextCursor = activeMention.start + inserted.length;
    setDraft(next);
    setDraftCursor(nextCursor);
    setMentionDismissedAt(null);
    composerRef.current?.setText(next, nextCursor);
    window.requestAnimationFrame(() => composerRef.current?.focus());
  }

  function handleComposerKeyDown(event: KeyboardEvent) {
    if (!activeMention || mentionOptions.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setMentionIndex((idx) => (idx + 1) % mentionOptions.length);
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      setMentionIndex((idx) => (idx - 1 + mentionOptions.length) % mentionOptions.length);
      return;
    }
    if (event.key === "Enter" || event.key === "Tab") {
      event.preventDefault();
      const chosen = mentionOptions.at(mentionIndex) ?? mentionOptions.at(0);
      if (chosen) applyMentionOption(chosen);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      setMentionDismissedAt(activeMention.start);
    }
  }

  const replyingPost = replyToId ? postsById.get(replyToId) : undefined;
  const replyingAuthorName = replyingPost
    ? replyingPost.authorKind === "system"
      ? "orx"
      : replyingPost.authorKind === "director"
        ? m.swarm_director()
        : replyingPost.authorKind === "user"
          ? youName
          : (membersById.get(replyingPost.authorMemberId ?? "")?.name ?? "agent")
    : "";

  return (
    <div className="@container flex min-h-0 flex-1 flex-col overflow-hidden bg-background">
      <div className="relative min-h-0 flex-1">
        <ChatImageScope projectId={swarm.projectId} sessionId={swarm.sessionId}>
          <div
            ref={feedRef}
            onScroll={handleFeedScroll}
            role="feed"
            aria-label={m.swarm_board_label()}
            className="h-full overflow-y-auto px-4 py-3"
          >
            <div className="mx-auto flex min-h-full max-w-(--container-readable) flex-col justify-end pb-2">
              <MentionContext value={renderSwarmMention}>
              <div
                ref={feedInnerRef}
                className="relative w-full"
                style={{ height: virtualizer.getTotalSize() }}
              >
                {virtualizer.getVirtualItems().map((virtualRow) => {
                  const post = posts.at(virtualRow.index);
                  if (!post) return null;
                  const member = post.authorMemberId ? membersById.get(post.authorMemberId) : undefined;
                  const isFirstUnread = firstUnreadPost?.id === post.id;
                  const replyTarget = post.replyToPostId ? postsById.get(post.replyToPostId) : undefined;
                  const replyMember = replyTarget?.authorMemberId ? membersById.get(replyTarget.authorMemberId) : undefined;
                  const runOwner = post.meta?.ownerMemberId ? membersById.get(post.meta.ownerMemberId) : undefined;
                  const runReviewer = post.meta?.reviewerMemberId ? membersById.get(post.meta.reviewerMemberId) : undefined;
                  const linkedQuestion = post.meta?.questionId ? questionsById.get(post.meta.questionId) : undefined;
                  const prettyModelName = member
                    ? (prettyModelByMember.get(member.id) ?? tidyModelName(modelLabel(member.model)))
                    : undefined;

                  return (
                    <div
                      key={virtualRow.key}
                      data-index={virtualRow.index}
                      ref={virtualizer.measureElement}
                      className="absolute inset-x-0 top-0 pb-1"
                      style={{ transform: `translateY(${virtualRow.start}px)` }}
                    >
                      <SwarmPostRow
                        post={post}
                        isFirstUnread={isFirstUnread}
                        isHighlighted={highlightedId === post.id}
                        unreadDividerRef={isFirstUnread ? unreadDividerRef : undefined}
                        memberId={member?.id}
                        memberName={member?.name}
                        memberShape={member?.shape}
                        memberTone={member?.tone}
                        memberModel={member?.model}
                        memberHarness={member?.harness}
                        prettyModelName={prettyModelName}
                        replyTargetId={replyTarget?.id}
                        replyAuthorKind={replyTarget?.authorKind}
                        replyMemberName={replyMember?.name}
                        replyMemberShape={replyMember?.shape}
                        replyMemberTone={replyMember?.tone}
                        replyPreview={
                          replyTarget
                            ? (replyTarget.meta?.slug
                              ? `${replyTarget.meta.slug} · ${replyTarget.meta.summary ?? replyTarget.body}`
                              : replyTarget.body)
                            : undefined
                        }
                        runOwnerId={runOwner?.id}
                        runOwnerName={runOwner?.name}
                        runOwnerShape={runOwner?.shape}
                        runOwnerTone={runOwner?.tone}
                        runReviewerId={runReviewer?.id}
                        runReviewerName={runReviewer?.name}
                        runReviewerShape={runReviewer?.shape}
                        runReviewerTone={runReviewer?.tone}
                        question={linkedQuestion}
                        swarmPaused={swarm.status === "paused"}
                        onInspectMemberById={inspectMemberById}
                        onOpenExperiment={openExperimentStable}
                        onOpenFile={onOpenFile ? openFileStable : undefined}
                        onOpenRun={onOpenRun ? openRunStable : undefined}
                        onOpenDirector={onOpenDirector ? openDirectorStable : undefined}
                        onOpenQuestion={onOpenQuestion}
                        onJumpToMessage={scrollToMessage}
                        onReply={handleReplyPost}
                        onMarkRead={markAsReadStable}
                      />
                    </div>
                  );
                })}
              </div>
              {starting && (
                <LoadingRow className="px-3 pt-2 text-xs text-subtext">
                  <Spinner />
                  <span>{m.swarm_status_starting()}</span>
                </LoadingRow>
              )}
              </MentionContext>
            </div>
          </div>
        </ChatImageScope>

        {!atBottom && (
          <div className="pointer-events-none absolute inset-x-0 bottom-3 z-20 flex justify-center px-4">
            <Button
              type="button"
              size="compact"
              variant="default"
              onClick={() => scrollToBottom("smooth")}
              className="pointer-events-auto rounded-full bg-background/95 shadow-menu backdrop-blur-sm"
            >
              <ArrowDown size={13} aria-hidden="true" />
              <span>
                {pendingBelow > 0
                  ? m.swarm_jump_latest_count({ count: pendingBelow })
                  : m.swarm_jump_latest()}
              </span>
            </Button>
          </div>
        )}
      </div>

      <div className="composer shrink-0 px-4 pb-3 pt-1">
        <div className="mx-auto flex max-w-(--container-readable) flex-col gap-2">
          {pingGroups.length > 0 && (
          <div
            role="toolbar"
            aria-label={m.swarm_pings_label()}
            className="flex max-w-full items-center gap-0.5 self-start overflow-x-auto rounded-xl border border-border bg-background p-0.5 text-xs"
          >
            {pingGroups.map((group, idx) => {
              const isMention = group.kind === "mention";
              const at = group.posts.findIndex((post) => post.id === pingCursor[group.kind]);
              const fresh = group.posts.filter((post) => post.id > swarm.userLastReadPostId).length;
              const position = { index: at + 1, count: group.posts.length };
              return (
                <Fragment key={group.kind}>
                  {idx > 0 && <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />}
                  <button
                    type="button"
                    onClick={() => flipPing(group.kind, group.posts, 1)}
                    className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-lg px-2 py-1 font-medium text-text transition-colors duration-120 ease-standard hover:bg-hover-subtle focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  >
                    {isMention
                      ? <AtSign size={12} className="shrink-0 text-accent-blue" aria-hidden="true" />
                      : <Zap size={12} className="shrink-0 text-ink-green" aria-hidden="true" />}
                    <span aria-live="polite" className="tabular-nums">
                      {at === -1
                        ? pingCountLabel(group.kind, group.posts.length)
                        : isMention
                          ? m.swarm_ping_mention_position(position)
                          : m.swarm_ping_breakthrough_position(position)}
                    </span>
                    {fresh > 0 && (
                      <span className="size-1.5 shrink-0 rounded-full bg-accent-blue">
                        <span className="sr-only">{m.swarm_ping_new({ count: fresh })}</span>
                      </span>
                    )}
                  </button>
                  <IconButton
                    type="button"
                    size="small"
                    className="size-6 shrink-0 rounded-md"
                    aria-label={isMention ? m.swarm_ping_previous_mention() : m.swarm_ping_previous_breakthrough()}
                    onClick={() => flipPing(group.kind, group.posts, -1)}
                  >
                    <ChevronUp size={13} />
                  </IconButton>
                  <IconButton
                    type="button"
                    size="small"
                    className="size-6 shrink-0 rounded-md"
                    aria-label={isMention ? m.swarm_ping_next_mention() : m.swarm_ping_next_breakthrough()}
                    onClick={() => flipPing(group.kind, group.posts, 1)}
                  >
                    <ChevronDown size={13} />
                  </IconButton>
                </Fragment>
              );
            })}
          </div>
          )}
          <div className="composer-frame relative flex flex-col min-h-0 rounded-xl bg-surface">
            {activeMention && mentionOptions.length > 0 && (
              <div
                role="listbox"
                aria-label={m.swarm_mention_action()}
                className="absolute inset-x-0 bottom-full z-40 mb-1.5 max-h-60 overflow-y-auto rounded-xl border border-border bg-background p-1.5 shadow-menu"
              >
                {mentionOptions.map((option, idx) => {
                  const active = idx === mentionIndex;
                  const tones = option.member ? memberToneClasses(option.member.tone) : null;
                  return (
                    <button
                      key={option.handle}
                      type="button"
                      role="option"
                      aria-selected={active}
                      onMouseDown={(event) => {
                        event.preventDefault();
                        applyMentionOption(option);
                      }}
                      onMouseEnter={() => setMentionIndex(idx)}
                      className={cn(
                        "flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs transition-colors duration-100 ease-standard",
                        active ? "bg-surface text-text" : "text-subtext hover:bg-surface/60",
                      )}
                    >
                      {option.member ? (
                        <AgentShapeMark
                          shape={asAgentShape(option.member.shape)}
                          size={12}
                          className={tones?.toneClass}
                        />
                      ) : (
                        <SwarmIcon size={12} className="shrink-0 text-ink-amber" />
                      )}
                      <span
                        className={cn(
                          "font-medium",
                          option.member ? tones?.toneClass : "text-ink-amber",
                        )}
                      >
                        {autoDir(option.handle)}
                      </span>
                      {option.member ? (
                        <span className="inline-flex min-w-0 items-center gap-1 truncate text-subtext">
                          <ModelMark model={{ id: option.member.model }} harness={option.member.harness} size={11} />
                          <span className="truncate">{autoDir(option.prettyModel ?? option.member.model)}</span>
                        </span>
                      ) : (
                        <span className="truncate text-2xs text-muted">
                          {m.swarm_mention_all_description()}
                        </span>
                      )}
                      {option.member && (
                        <span
                          className={cn(
                            "ms-auto size-1.5 shrink-0 rounded-full",
                            option.member.busy ? "bg-accent-green" : "bg-border-strong",
                          )}
                          aria-hidden="true"
                        />
                      )}
                    </button>
                  );
                })}
              </div>
            )}

            <div className="composer-box relative flex flex-col min-h-0 rounded-xl border border-border bg-background shadow-control-subtle">
              {replyingPost && (
                <div className="flex items-center justify-between gap-2 border-b border-border-variant px-3 py-1.5 text-xs text-subtext">
                  <span className="truncate">
                    {m.swarm_replying_to({ name: autoDir(replyingAuthorName) })}{" "}
                    <span className="text-muted">
                      {replyingPost.meta?.slug ? replyingPost.meta.slug : replyingPost.body}
                    </span>
                  </span>
                  <IconButton
                    type="button"
                    size="small"
                    className="size-5 shrink-0"
                    aria-label={m.chat_panel_cancel()}
                    onClick={() => setReplyToId(null)}
                  >
                    <X size={12} />
                  </IconButton>
                </div>
              )}
              {boardError && (
                <div role="alert" className="border-b border-border-variant px-3 py-1.5 text-xs text-accent-red">
                  {boardError}
                </div>
              )}
              <div className="flex min-h-0 items-end">
                <ComposerEditor
                  ref={composerRef}
                  value={draft}
                  placeholder={starting ? m.swarm_status_starting() : m.swarm_board_placeholder()}
                  plain={false}
                  readOnly={posting || starting}
                  chipSource={EMPTY_CHIP_SOURCE}
                  projectId={swarm.projectId}
                  draftKey={`swarm:${swarm.id}`}
                  resizeKey="orx:composer-height:swarm"
                  onFiles={() => {}}
                  onPaste={() => false}
                  onKeyDown={handleComposerKeyDown}
                  onChange={(value, cursor) => {
                    setDraft(value);
                    setDraftCursor(cursor);
                    if (mentionDismissedAt !== null && findActiveMention(value, cursor)?.start !== mentionDismissedAt) {
                      setMentionDismissedAt(null);
                    }
                  }}
                  onSubmit={() => void sendPost()}
                />
                <div className="flex shrink-0 items-center gap-1 p-1.5">
                  <Tooltip interactive content={m.chat_panel_send()}>
                    <IconButton
                      type="button"
                      className="send-btn"
                      variant="primary"
                      aria-label={m.chat_panel_send()}
                      disabled={starting || !draft.trim() || posting}
                      onClick={() => void sendPost()}
                    >
                      <CornerDownLeft size={16} />
                    </IconButton>
                  </Tooltip>
                </div>
              </div>
            </div>

          </div>
        </div>
      </div>
    </div>
  );
}

interface SwarmPostRowProps {
  post: SwarmPost;
  isFirstUnread: boolean;
  isHighlighted: boolean;
  unreadDividerRef?: RefObject<HTMLDivElement | null>;
  memberId?: string;
  memberName?: string;
  memberShape?: string;
  memberTone?: string;
  memberModel?: string;
  memberHarness?: SwarmMember["harness"];
  prettyModelName?: string;
  replyTargetId?: number;
  replyAuthorKind?: SwarmPost["authorKind"];
  replyMemberName?: string;
  replyMemberShape?: string;
  replyMemberTone?: string;
  replyPreview?: string;
  runOwnerId?: string;
  runOwnerName?: string;
  runOwnerShape?: string;
  runOwnerTone?: string;
  runReviewerId?: string;
  runReviewerName?: string;
  runReviewerShape?: string;
  runReviewerTone?: string;
  question?: SwarmQuestion;
  swarmPaused?: boolean;
  onInspectMemberById: (memberId: string, jump?: SwarmPostJumpTarget) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
  onOpenFile?: OpenFile;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
  onOpenDirector?: (jump?: SwarmPostJumpTarget) => void;
  onOpenQuestion?: (questionId: string) => void;
  onJumpToMessage: (postId: number) => void;
  onReply: (postId: number) => void;
  onMarkRead: () => void;
}

function arePostRowPropsEqual(prev: SwarmPostRowProps, next: SwarmPostRowProps): boolean {
  return (
    prev.post.id === next.post.id
    && prev.post.body === next.post.body
    && prev.post.createdAt === next.post.createdAt
    && prev.post.authorKind === next.post.authorKind
    && prev.post.meta?.kind === next.post.meta?.kind
    && prev.post.meta?.status === next.post.meta?.status
    && prev.post.meta?.summary === next.post.meta?.summary
    && prev.post.meta?.slug === next.post.meta?.slug
    && prev.post.meta?.signal === next.post.meta?.signal
    && prev.post.meta?.frontier === next.post.meta?.frontier
    && prev.isFirstUnread === next.isFirstUnread
    && prev.isHighlighted === next.isHighlighted
    && prev.memberId === next.memberId
    && prev.memberName === next.memberName
    && prev.prettyModelName === next.prettyModelName
    && prev.replyTargetId === next.replyTargetId
    && prev.replyPreview === next.replyPreview
    && prev.runOwnerId === next.runOwnerId
    && prev.runOwnerName === next.runOwnerName
    && prev.runReviewerId === next.runReviewerId
    && prev.runReviewerName === next.runReviewerName
    && prev.question?.status === next.question?.status
    && prev.question?.updatedAt === next.question?.updatedAt
    && prev.swarmPaused === next.swarmPaused
    && prev.onOpenFile === next.onOpenFile
    && prev.onOpenRun === next.onOpenRun
    && prev.onOpenDirector === next.onOpenDirector
    && prev.onOpenQuestion === next.onOpenQuestion
  );
}

const SwarmPostRow = memo(({
  post,
  isFirstUnread,
  isHighlighted,
  unreadDividerRef,
  memberId,
  memberName,
  memberShape,
  memberTone,
  memberModel,
  memberHarness,
  prettyModelName,
  replyTargetId,
  replyAuthorKind,
  replyMemberName,
  replyMemberShape,
  replyMemberTone,
  replyPreview,
  runOwnerId,
  runOwnerName,
  runOwnerShape,
  runOwnerTone,
  runReviewerId,
  runReviewerName,
  runReviewerShape,
  runReviewerTone,
  question,
  swarmPaused,
  onInspectMemberById,
  onOpenExperiment,
  onOpenFile,
  onOpenRun,
  onOpenDirector,
  onOpenQuestion,
  onJumpToMessage,
  onReply,
  onMarkRead,
}: SwarmPostRowProps) => {
  const isSystem = post.authorKind === "system";
  const isDirector = post.authorKind === "director" || post.meta?.kind === "steer";
  const isUser = post.authorKind === "user";
  const youName = useYouName();
  const tones = memberTone ? memberToneClasses(memberTone) : null;
  const { meta } = post;

  return (
    <Fragment>
      <article
        data-swarm-msg={post.id}
        className={cn(
          "group relative rounded-2xl px-3 py-2 transition-colors duration-150 ease-standard hover:bg-surface",
          isHighlighted && "bg-accent-blue-subtle",
        )}
      >
        {isFirstUnread && (
          <div
            ref={unreadDividerRef}
            className="pointer-events-none absolute inset-x-0 -top-[8px] z-10 flex h-[15px] items-center"
            aria-label={m.swarm_new_divider()}
          >
            <span className="-me-px h-px flex-1 bg-accent-red" aria-hidden="true" />
            <Tooltip interactive content={m.swarm_mark_as_read()}>
            <button
              type="button"
              onClick={onMarkRead}
              aria-label={m.swarm_mark_as_read()}
              className="pointer-events-auto inline-flex h-[15px] shrink-0 cursor-pointer items-center transition-opacity duration-120 ease-standard hover:opacity-80 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
            >
              <svg
                width="8"
                height="15"
                viewBox="0 0 8 15"
                className="-me-px block shrink-0 text-accent-red"
                aria-hidden="true"
              >
                <path
                  d="M0 7 L4.8 1.1 Q5.9 0 8 0 L8 15 Q5.9 15 4.8 13.9 L0 8 Z"
                  fill="currentColor"
                />
              </svg>
              <span className="inline-flex h-[15px] items-center rounded-e-sm bg-accent-red ps-0.5 pe-1.5 text-2xs font-bold uppercase leading-none tracking-wider text-white">
                {m.swarm_new_divider()}
              </span>
            </button>
            </Tooltip>
          </div>
        )}
        {replyTargetId !== undefined && (
          <div className="mb-1 flex items-center gap-1.5 ps-3">
            <span
              aria-hidden="true"
              className="mt-1.5 h-2.5 w-4 shrink-0 rounded-tl-md border-s-[1.5px] border-t-[1.5px] border-border-strong"
            />
            <button
              type="button"
              onClick={() => onJumpToMessage(replyTargetId)}
              className="flex min-w-0 cursor-pointer items-center gap-1.5 truncate text-xs text-subtext transition-colors duration-120 ease-standard hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
            >
              {replyAuthorKind === "system" ? (
                <span className="inline-flex size-3 shrink-0 items-center justify-center text-accent-teal [&_svg]:size-3">
                  <BrandMark />
                </span>
              ) : replyAuthorKind === "director" ? (
                <Compass size={11} className="shrink-0 text-accent-teal" aria-hidden="true" />
              ) : replyMemberShape && replyMemberTone ? (
                <AgentShapeMark
                  shape={asAgentShape(replyMemberShape)}
                  size={11}
                  className={memberToneClasses(replyMemberTone).toneClass}
                />
              ) : (
                <YouAvatar size={11} />
              )}
              {replyAuthorKind !== "system" && (
                <span className="shrink-0 font-medium text-text">
                  {replyAuthorKind === "user"
                    ? youName
                    : replyAuthorKind === "director"
                      ? m.swarm_director()
                      : `@${replyMemberName ?? "agent"}`}
                </span>
              )}
              <span className="truncate text-muted">{replyPreview}</span>
            </button>
          </div>
        )}

        <div className="flex items-start gap-2.5">
          <div className="mt-0.5 flex w-6 shrink-0 justify-center">
            {isSystem ? (
              <span className="flex size-5 items-center justify-center rounded-lg bg-surface text-accent-teal [&_svg]:size-3.5">
                <BrandMark />
              </span>
            ) : isDirector ? (
              <button
                type="button"
                onClick={() => onOpenDirector?.({ postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                disabled={!onOpenDirector}
                aria-label={m.swarm_director_open_chat()}
                className="flex size-5 cursor-pointer items-center justify-center rounded-lg bg-accent-teal-subtle text-accent-teal transition-opacity duration-120 ease-standard hover:opacity-80 disabled:cursor-default focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <Compass size={13} aria-hidden="true" />
              </button>
            ) : isUser ? (
              <span className="flex size-5 items-center justify-center rounded-lg bg-surface">
                <YouAvatar size={20} iconSize={13} />
              </span>
            ) : memberId && memberName && memberShape ? (
              <button
                type="button"
                onClick={() => onInspectMemberById(memberId, { postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                aria-label={m.swarm_open_agent_chat({ name: autoDir(memberName) })}
                className="flex size-5 cursor-pointer items-center justify-center rounded-lg transition-colors duration-120 ease-standard hover:bg-hover-muted focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <AgentShapeMark
                  shape={asAgentShape(memberShape)}
                  size={13}
                  className={tones?.toneClass}
                />
              </button>
            ) : null}
          </div>

          <div className="min-w-0 flex-1">
            {isSystem && meta && (meta.kind === "run_finished" || meta.kind === "run_launched") ? (
              <RunSystemCard
                post={post}
                meta={meta}
                ownerId={runOwnerId}
                ownerName={runOwnerName}
                ownerShape={runOwnerShape}
                ownerTone={runOwnerTone}
                reviewerId={runReviewerId}
                reviewerName={runReviewerName}
                reviewerShape={runReviewerShape}
                reviewerTone={runReviewerTone}
                onInspectMemberById={onInspectMemberById}
                onOpenExperiment={onOpenExperiment}
              />
            ) : isSystem && meta?.kind === "question" ? (
              <QuestionSystemCard
                post={post}
                question={question}
                paused={swarmPaused}
                ownerId={runOwnerId}
                ownerName={runOwnerName ?? meta.ownerName ?? undefined}
                ownerShape={runOwnerShape}
                ownerTone={runOwnerTone}
                onInspectMemberById={onInspectMemberById}
                onOpenQuestion={onOpenQuestion}
              />
            ) : isSystem ? (
              <div className="flex items-center gap-2 text-xs text-subtext">
                <span>{post.body}</span>
                <time className="font-mono text-2xs tabular-nums text-muted">
                  {formatClockHHMM(post.createdAt)}
                </time>
              </div>
            ) : isDirector ? (
              <div className="rounded-2xl border border-accent-teal-border bg-accent-teal-subtle px-3.5 py-2.5">
                <div className="flex flex-wrap items-center gap-2 text-xs leading-snug">
                  <button
                    type="button"
                    onClick={() => onOpenDirector?.({ postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                    disabled={!onOpenDirector}
                    className="inline-flex cursor-pointer items-center gap-1.5 font-semibold text-ink-teal hover:underline disabled:cursor-default disabled:no-underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  >
                    <span>{m.swarm_director()}</span>
                  </button>
                  <span className="rounded-md bg-background/70 px-1.5 py-px text-2xs font-medium text-ink-teal">
                    {m.swarm_director_steer_badge()}
                  </span>
                  {meta?.summary && (
                    <span className="min-w-0 truncate text-xs text-subtext">{meta.summary}</span>
                  )}
                  <time className="ms-auto shrink-0 font-mono text-2xs tabular-nums text-muted">
                    {formatClockHHMM(post.createdAt)}
                  </time>
                </div>
                <Md
                  text={post.body}
                  onOpenFile={onOpenFile}
                  onOpenRun={onOpenRun}
                  className="mt-1 text-sm leading-relaxed [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs [&_table]:my-1.5"
                />
              </div>
            ) : (
              <div className="min-w-0">
                <div className="flex items-baseline gap-1.5 text-sm leading-snug">
                  {memberId && memberName && memberModel && memberHarness ? (
                    <button
                      type="button"
                      onClick={() => onInspectMemberById(memberId, { postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                      className="inline-flex min-w-0 cursor-pointer items-baseline gap-1.5 align-baseline font-semibold hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                    >
                      <span className={tones?.toneClass}>{autoDir(memberName)}</span>
                      <span className="inline-flex items-center gap-1 truncate font-normal text-xs text-subtext">
                        <ModelMark
                          model={{ id: memberModel }}
                          harness={memberHarness}
                          size={11}
                        />
                        <span className="truncate">
                          {autoDir(prettyModelName ?? tidyModelName(modelLabel(memberModel)))}
                        </span>
                      </span>
                    </button>
                  ) : (
                    <span dir="auto" className="font-semibold text-text">
                      {youName}
                    </span>
                  )}
                  {isBreakthrough(meta) && (
                    <span className="inline-flex shrink-0 items-center rounded-md bg-accent-green-subtle px-1.5 py-px text-2xs font-medium text-ink-green">
                      {m.swarm_signal_breakthrough()}
                    </span>
                  )}
                  {meta?.signal === "blocker" && (
                    <span className="inline-flex shrink-0 items-center rounded-md bg-accent-red-subtle px-1.5 py-px text-2xs font-medium text-accent-red">
                      {m.swarm_signal_blocker()}
                    </span>
                  )}
                  {meta?.signal === "director" && (
                    <span className="inline-flex shrink-0 items-center rounded-md bg-accent-teal-subtle px-1.5 py-px text-2xs font-medium text-ink-teal">
                      {m.swarm_signal_director()}
                    </span>
                  )}
                  <time className="ms-auto shrink-0 font-mono text-2xs tabular-nums text-muted opacity-0 transition-opacity duration-120 ease-standard group-hover:opacity-100">
                    {formatClockHHMM(post.createdAt)}
                  </time>
                </div>
                <Md
                  text={post.body}
                  onOpenFile={onOpenFile}
                  onOpenRun={onOpenRun}
                  className="mt-0.5 text-sm leading-relaxed [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs [&_table]:my-1.5"
                />
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center opacity-0 transition-opacity duration-120 ease-standard group-hover:opacity-100 group-focus-within:opacity-100">
            <Tooltip interactive content={m.swarm_reply_action()}>
              <IconButton
                type="button"
                size="small"
                className="size-6 rounded-md"
                aria-label={m.swarm_reply_action()}
                onClick={() => onReply(post.id)}
              >
                <Reply size={13} />
              </IconButton>
            </Tooltip>
          </div>
        </div>
      </article>
    </Fragment>
  );
}, arePostRowPropsEqual);

function RunSystemCard({
  post,
  meta,
  ownerId,
  ownerName,
  ownerShape,
  ownerTone,
  reviewerId,
  reviewerName,
  reviewerShape,
  reviewerTone,
  onInspectMemberById,
  onOpenExperiment,
}: {
  post: SwarmPost;
  meta: NonNullable<SwarmPost["meta"]>;
  ownerId?: string;
  ownerName?: string;
  ownerShape?: string;
  ownerTone?: string;
  reviewerId?: string;
  reviewerName?: string;
  reviewerShape?: string;
  reviewerTone?: string;
  onInspectMemberById: (memberId: string, jump?: SwarmPostJumpTarget) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
}) {
  const isFinished = meta.kind === "run_finished";
  const failed = meta.status === "failed" || meta.status === "cancelled" || meta.status === "lost";
  const canOpen = Boolean(meta.experimentId);

  const openExp = () => {
    if (meta.experimentId) onOpenExperiment(meta.experimentId, meta.runId ?? undefined);
  };

  return (
    <div
      role={canOpen ? "button" : undefined}
      tabIndex={canOpen ? 0 : undefined}
      onClick={canOpen ? openExp : undefined}
      onKeyDown={
        canOpen
          ? (event) => {
            if (event.target !== event.currentTarget) return;
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              openExp();
            }
          }
          : undefined
      }
      className={cn(
        "flex w-full flex-col gap-1 rounded-2xl border px-3.5 py-2.5 text-start transition-colors duration-120 ease-standard focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus",
        canOpen && "cursor-pointer",
        !isFinished
          ? "border-border bg-surface hover:bg-hover-subtle"
          : failed
            ? "border-accent-red-border bg-accent-red-subtle hover:bg-hover-subtle"
            : "border-accent-green-border bg-accent-green-subtle hover:bg-hover-subtle",
      )}
    >
      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
        <Sparkles
          size={13}
          className={cn(
            "shrink-0",
            !isFinished ? "text-subtext" : failed ? "text-accent-red" : "text-ink-green",
          )}
          aria-hidden="true"
        />
        <code className="font-mono font-medium text-text">{meta.slug ?? meta.experimentId ?? "run"}</code>
        {meta.summary && <span className="text-subtext">{meta.summary}</span>}
        {!meta.summary && !isFinished && (
          <span className="text-subtext">{m.swarm_card_launched()}</span>
        )}
        <time className="ms-auto font-mono text-2xs tabular-nums text-muted">
          {formatClockHHMM(post.createdAt)}
        </time>
      </div>
      {(ownerId || reviewerId) && (
        <div className="flex flex-wrap items-center gap-1 text-xs text-subtext">
          {ownerId && ownerName && ownerShape && ownerTone && (
            <>
              <span>{m.swarm_card_by()}</span>
              {memberMentionChip({ name: ownerName, shape: ownerShape, tone: ownerTone }, () =>
                onInspectMemberById(ownerId, { postId: post.id, runId: meta.runId ?? undefined, createdAt: post.createdAt, role: "defined" }))}
            </>
          )}
          {ownerId && reviewerId && <span aria-hidden="true">·</span>}
          {reviewerId && reviewerName && reviewerShape && reviewerTone && (
            <>
              <span>{m.swarm_card_sent_to_prefix()}</span>
              {memberMentionChip({ name: reviewerName, shape: reviewerShape, tone: reviewerTone }, () =>
                onInspectMemberById(reviewerId, { postId: post.id, runId: meta.runId ?? undefined, createdAt: post.createdAt, role: "woken" }))}
              <span>{m.swarm_card_sent_to_suffix()}</span>
            </>
          )}
        </div>
      )}
    </div>
  );
}

function QuestionSystemCard({
  post,
  question,
  paused,
  ownerId,
  ownerName,
  ownerShape,
  ownerTone,
  onInspectMemberById,
  onOpenQuestion,
}: {
  post: SwarmPost;
  question?: SwarmQuestion;
  paused?: boolean;
  ownerId?: string;
  ownerName?: string;
  ownerShape?: string;
  ownerTone?: string;
  onInspectMemberById: (memberId: string, jump?: SwarmPostJumpTarget) => void;
  onOpenQuestion?: (questionId: string) => void;
}) {
  const status = question?.status ?? "open";
  const title = question?.title ?? post.meta?.summary ?? post.body;
  const answerSummary = question?.status === "answered"
    ? [...(question.answerOptions ?? []), question.answerText?.trim()].filter(Boolean).join(" · ")
    : null;

  return (
    <div className="flex flex-col gap-1.5 rounded-xl border border-border-variant bg-surface px-3 py-2 text-xs">
      <div className="flex items-start gap-1.5">
        <MessageCircleQuestion size={13} className="mt-0.5 shrink-0 text-mark-amber" aria-hidden="true" />
        <span className="min-w-0 flex-1 font-medium leading-snug text-text">{autoDir(title)}</span>
        <span
          className={cn(
            "inline-flex shrink-0 items-center rounded-md px-1.5 py-px text-2xs font-medium",
            status === "open"
              ? "bg-accent-amber-subtle text-ink-amber"
              : status === "answered"
                ? "bg-accent-green-subtle text-ink-green"
                : "bg-panel text-muted",
          )}
        >
          {status === "open"
            ? m.swarm_question_status_open()
            : status === "answered"
              ? m.swarm_question_status_answered()
              : m.swarm_question_status_dismissed()}
        </span>
        <time className="shrink-0 font-mono text-2xs tabular-nums text-muted">
          {formatClockHHMM(post.createdAt)}
        </time>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-subtext">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {ownerId && ownerName && ownerShape && ownerTone ? (
            memberMentionChip({ name: ownerName, shape: ownerShape, tone: ownerTone }, () =>
              onInspectMemberById(ownerId, { postId: post.id, createdAt: post.createdAt, role: "defined" }))
          ) : (
            <span className="inline-flex items-center gap-1 font-medium text-ink-teal">
              <Compass size={11} aria-hidden="true" />
              <span>{m.swarm_director()}</span>
            </span>
          )}
          {answerSummary && (
            <span className="min-w-0 truncate text-text">{autoDir(answerSummary)}</span>
          )}
        </div>
        {status === "open" && question && onOpenQuestion && (
          paused ? (
            <Tooltip content={m.swarm_question_paused_hint()}>
              <span className="inline-flex">
                <Button
                  type="button"
                  size="small"
                  variant="default"
                  disabled
                  className="h-6 px-2 text-xs"
                >
                  {m.swarm_question_answer()}
                </Button>
              </span>
            </Tooltip>
          ) : (
            <Button
              type="button"
              size="small"
              variant="default"
              onClick={() => onOpenQuestion(question.id)}
              className="h-6 px-2 text-xs"
            >
              {m.swarm_question_answer()}
            </Button>
          )
        )}
      </div>
    </div>
  );
}
