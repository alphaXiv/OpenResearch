import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { SwarmPost } from "@/api/api";
import { useStableCallback } from "@/hooks/useStableCallback";

export function useSwarmFeedScroll({ swarmId, posts, focusedPost }: {
  swarmId: string;
  posts: SwarmPost[];
  focusedPost?: { postId: number; nonce: number } | null;
}) {
  const [highlighted, setHighlighted] = useState<{ postId: number } | null>(null);
  const [atBottom, setAtBottom] = useState(true);
  const atBottomRef = useRef(true);
  const prevScroll = useRef({ scrollTop: 0, scrollHeight: 0, clientHeight: 0 });
  const programmaticScrollUntilRef = useRef(0);
  const [pendingBelow, setPendingBelow] = useState(0);

  const feedRef = useRef<HTMLDivElement>(null);
  const feedInnerRef = useRef<HTMLDivElement>(null);
  const prevPostCount = useRef(posts.length);

  const estimatedPostSizes = useRef(new WeakMap<SwarmPost, number>());
  const estimatePostSize = (index: number) => {
    const post = posts.at(index);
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
  };

  const virtualizer = useVirtualizer({
    count: posts.length,
    getScrollElement: () => feedRef.current,
    getItemKey: (index) => posts.at(index)?.id ?? index,
    estimateSize: estimatePostSize,
    overscan: 8,
    useFlushSync: false,
    initialOffset: () => {
      const total = posts.reduce((sum, _, idx) => sum + estimatePostSize(idx), 0);
      return Math.max(0, total - (feedRef.current?.clientHeight ?? 0));
    },
  });

  const rememberScroll = ({ scrollTop, scrollHeight, clientHeight }: HTMLDivElement) => {
    prevScroll.current = { scrollTop, scrollHeight, clientHeight };
  };
  const stickToBottom = () => {
    atBottomRef.current = true;
    setAtBottom(true);
    setPendingBelow(0);
  };
  const leaveBottom = () => {
    atBottomRef.current = false;
    setAtBottom(false);
  };

  const pinToBottom = useStableCallback(() => {
    const el = feedRef.current;
    if (!el) return;
    programmaticScrollUntilRef.current = performance.now() + 140;
    const total = virtualizer.getTotalSize();
    if (total > 0) virtualizer.scrollToOffset(total);
    el.scrollTop = el.scrollHeight;
    rememberScroll(el);
    atBottomRef.current = true;
  });

  const scrollToBottom = useStableCallback(() => {
    const el = feedRef.current;
    if (!el) return;
    stickToBottom();
    programmaticScrollUntilRef.current = performance.now() + 500;
    if (posts.length > 0) virtualizer.scrollToIndex(posts.length - 1, { align: "end", behavior: "auto" });
    el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
  });

  useLayoutEffect(() => {
    const el = feedRef.current;
    const inner = feedInnerRef.current;
    if (!el) return undefined;
    pinToBottom();
    const pinIfAtBottom = () => {
      if (atBottomRef.current) pinToBottom();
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
    const prev = prevScroll.current;
    const sizeChanged = el.scrollHeight !== prev.scrollHeight || el.clientHeight !== prev.clientHeight;
    rememberScroll(el);

    if (distFromBottom <= 64) {
      stickToBottom();
      return;
    }
    if (performance.now() < programmaticScrollUntilRef.current) return;
    if (sizeChanged && atBottomRef.current) {
      pinToBottom();
      return;
    }
    if (el.scrollTop < prev.scrollTop - 4) leaveBottom();
  }

  const scrollToMessage = useStableCallback((id: number) => {
    const idx = posts.findIndex((post) => post.id === id);
    if (idx === -1) return;
    leaveBottom();
    programmaticScrollUntilRef.current = performance.now() + 500;
    virtualizer.scrollToIndex(idx, { align: "center", behavior: "auto" });
    window.requestAnimationFrame(() => {
      const target = feedRef.current?.querySelector<HTMLElement>(`[data-swarm-msg="${id}"]`);
      if (target) target.scrollIntoView({ behavior: "smooth", block: "center" });
      else virtualizer.scrollToIndex(idx, { align: "center", behavior: "auto" });
    });
    setHighlighted({ postId: id });
  });

  useEffect(() => {
    if (!highlighted) return undefined;
    const timer = window.setTimeout(() => setHighlighted(null), 1600);
    return () => window.clearTimeout(timer);
  }, [highlighted]);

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
    highlightedId: highlighted?.postId,
    handleFeedScroll,
    stickToBottom,
    scrollToBottom,
    scrollToMessage,
  };
}
