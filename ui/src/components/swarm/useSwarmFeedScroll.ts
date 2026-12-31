import { elementScroll, useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { SwarmPost } from "@/api/api";
import { useStableCallback } from "@/hooks/useStableCallback";

export function useSwarmFeedScroll({ swarmId, posts, focusedPost }: {
  swarmId: string;
  posts: SwarmPost[];
  focusedPost?: { postId: number; nonce: number } | null;
}) {
  const [highlighted, setHighlighted] = useState<{ postId: number } | null>(null);
  const [nearBottom, setNearBottom] = useState(true);
  const following = useRef(true);
  const prevScroll = useRef({ scrollTop: 0, clientWidth: 0, clientHeight: 0 });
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
    scrollToFn: (offset, options, instance) => {
      const el = instance.scrollElement;
      if (el && options.adjustments !== undefined) {
        const top = el.scrollTop;
        elementScroll(top, options, instance);
        prevScroll.current.scrollTop += el.scrollTop - top;
      } else {
        elementScroll(offset, options, instance);
      }
    },
    initialOffset: () => {
      const total = posts.reduce((sum, _, idx) => sum + estimatePostSize(idx), 0);
      return Math.max(0, total - (feedRef.current?.clientHeight ?? 0));
    },
  });

  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = (item, _delta, instance) =>
    !following.current && item.end <= (instance.scrollElement?.scrollTop ?? 0);

  const rememberScroll = ({ scrollTop, clientWidth, clientHeight }: HTMLDivElement) => {
    prevScroll.current = { scrollTop, clientWidth, clientHeight };
  };
  const stickToBottom = () => {
    following.current = true;
    setNearBottom(true);
    setPendingBelow(0);
  };

  const pinToBottom = useStableCallback(() => {
    const el = feedRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    rememberScroll(el);
    stickToBottom();
  });

  const scrollToBottom = useStableCallback(() => {
    stickToBottom();
    const el = feedRef.current;
    if (el) el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
  });

  useLayoutEffect(() => {
    const el = feedRef.current;
    const inner = feedInnerRef.current;
    if (!el) return undefined;
    pinToBottom();
    const pinIfAtBottom = () => {
      if (following.current) pinToBottom();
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
    if (following.current) {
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
    const resized = el.clientWidth !== prev.clientWidth || el.clientHeight !== prev.clientHeight;
    rememberScroll(el);

    if (resized && following.current) {
      pinToBottom();
      return;
    }
    const near = distFromBottom <= 64;
    if (distFromBottom <= 1 || (near && el.scrollTop > prev.scrollTop)) {
      following.current = true;
      setPendingBelow(0);
    } else if (el.scrollTop < prev.scrollTop) {
      following.current = false;
    }
    setNearBottom(near || following.current);
  }

  const scrollToMessage = useStableCallback((id: number) => {
    const idx = posts.findIndex((post) => post.id === id);
    if (idx === -1) return;
    following.current = false;
    setNearBottom(false);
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
    nearBottom,
    pendingBelow,
    highlightedId: highlighted?.postId,
    handleFeedScroll,
    stickToBottom,
    scrollToBottom,
    scrollToMessage,
  };
}
