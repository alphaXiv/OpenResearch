import { useVirtualizer } from "@tanstack/react-virtual";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { SwarmPost } from "@/api/api";

export function useSwarmFeedScroll({
  swarmId,
  posts,
  focusedPost,
}: {
  swarmId: string;
  posts: SwarmPost[];
  focusedPost?: { postId: number; nonce: number } | null;
}) {
  const [highlightedId, setHighlightedId] = useState<number | null>(null);
  const [atBottom, setAtBottom] = useState(true);
  const atBottomRef = useRef(true);
  const prevScrollTopRef = useRef(0);
  const prevScrollHeightRef = useRef(0);
  const prevClientHeightRef = useRef(0);
  const programmaticScrollUntilRef = useRef(0);
  const [pendingBelow, setPendingBelow] = useState(0);

  const feedRef = useRef<HTMLDivElement>(null);
  const feedInnerRef = useRef<HTMLDivElement>(null);
  const prevPostCount = useRef(posts.length);

  const postIndexById = useMemo(() => new Map(posts.map((item, idx) => [item.id, idx])), [posts]);
  const postIndexByIdRef = useRef(postIndexById);
  postIndexByIdRef.current = postIndexById;
  const postsRef = useRef(posts);
  postsRef.current = posts;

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
  }, [swarmId, pinToBottom]);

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

  function stickToBottom() {
    atBottomRef.current = true;
    setAtBottom(true);
    setPendingBelow(0);
  }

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

  return {
    feedRef,
    feedInnerRef,
    virtualizer,
    atBottom,
    pendingBelow,
    highlightedId,
    handleFeedScroll,
    stickToBottom,
    scrollToBottom,
    scrollToMessage,
  };
}
