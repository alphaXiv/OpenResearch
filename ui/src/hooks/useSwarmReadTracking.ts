import { useCallback, useMemo, useRef, type RefObject } from "react";
import type { SwarmDetail, SwarmPost } from "@/api/api";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import { mutMarkSwarmRead } from "@/mutations/swarms";
import { useWorkspace } from "./useWorkspace";

export function useSwarmReadTracking({
  swarm,
  posts,
  starting,
  composerRef,
  setBoardError,
}: {
  swarm: SwarmDetail["swarm"];
  posts: SwarmPost[];
  starting: boolean;
  composerRef: RefObject<ComposerEditorHandle | null>;
  setBoardError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const unreadDividerRef = useRef<HTMLDivElement>(null);
  const firstUnreadPost = useMemo(
    () => posts.find((post) => post.id > swarm.userLastReadPostId && post.authorKind !== "user") ?? null,
    [posts, swarm.userLastReadPostId],
  );
  const latestPostId = posts.at(-1)?.id ?? 0;

  const markAsRead = useCallback(async () => {
    if (starting || latestPostId <= swarm.userLastReadPostId) return;
    const focusedNew = unreadDividerRef.current?.contains(document.activeElement);
    try {
      await mutMarkSwarmRead.runAsHeadlessPromise(workspace, swarm.id, latestPostId, {});
      setBoardError(null);
      const focusLost = document.activeElement === document.body || unreadDividerRef.current?.contains(document.activeElement);
      if (focusedNew && focusLost) composerRef.current?.focus();
    } catch (err) {
      setBoardError(err instanceof Error ? err.message : String(err));
    }
  }, [latestPostId, starting, swarm.id, swarm.userLastReadPostId, workspace, composerRef, setBoardError]);

  const markAsReadRef = useRef(markAsRead);
  markAsReadRef.current = markAsRead;
  const markAsReadStable = useCallback(() => void markAsReadRef.current(), []);

  return { firstUnreadPost, unreadDividerRef, markAsReadStable };
}
