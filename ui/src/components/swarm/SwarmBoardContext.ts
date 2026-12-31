import { createContext } from "react";
import type { ChatPart, SwarmDetail, SwarmPost } from "@/api/api";
import type { OrxSource, SwarmPostMeta } from "@/api/api.gen";

export interface SwarmPostJumpTarget {
  postId: number;
  body?: string;
  runId?: string;
  createdAt: number;
  role?: "defined" | "woken";
}

export interface SwarmBoardContextValue {
  detail: SwarmDetail;
  viewerSessionId?: string | null;
  onJumpToBoardPost: (postId: number) => void;
}

export const SwarmBoardContext = createContext<SwarmBoardContextValue | null>(null);

export function isBreakthrough(meta: SwarmPostMeta | null | undefined): boolean {
  return meta?.signal === "breakthrough";
}

export function mentionsOperator(post: SwarmPost): boolean {
  return post.authorKind !== "user" && post.mentions.includes("operator");
}

const LEGACY_MENTION_COUNT_RE = /^Swarm mention update \((\d+) posts?\)$/i;
const INLINE_POST_ID_RE = /\[#(\d+)\]/g;

export function resolveSwarmWakePosts(
  part: Pick<ChatPart, "text"> & { orx: OrxSource },
  detail: SwarmDetail,
  viewerSessionId?: string | null,
  messageCreatedAt?: number,
): SwarmPost[] {
  if (part.orx.from !== detail.swarm.sessionId) return [];
  const postsById = new Map(detail.posts.map((post) => [post.id, post]));

  if (part.orx.postIds && part.orx.postIds.length > 0) {
    const resolved = part.orx.postIds
      .map((id) => postsById.get(id))
      .filter((post): post is SwarmPost => Boolean(post));
    if (resolved.length > 0) return resolved;
  }

  const text = part.text?.trim() ?? "";

  if (text.includes("[#")) {
    const ids: number[] = [];
    const seen = new Set<number>();
    for (const match of text.matchAll(INLINE_POST_ID_RE)) {
      const id = Number(match[1]);
      if (Number.isSafeInteger(id) && !seen.has(id) && postsById.has(id)) {
        seen.add(id);
        ids.push(id);
      }
    }
    if (ids.length > 0) {
      return ids
        .map((id) => postsById.get(id))
        .filter((post): post is SwarmPost => Boolean(post));
    }
  }

  const legacyMatch = LEGACY_MENTION_COUNT_RE.exec(text);
  if (legacyMatch && viewerSessionId && messageCreatedAt !== undefined) {
    const count = Math.max(1, Math.min(10, Number(legacyMatch[1])));
    const viewer = detail.members.find((m) => m.sessionId === viewerSessionId);
    if (!viewer) return [];
    const handle = viewer.name.toLowerCase();
    const candidates = detail.posts.filter((post) => {
      if (post.authorMemberId === viewer.id) return false;
      if (post.createdAt > messageCreatedAt + 5_000) return false;
      if (messageCreatedAt - post.createdAt > 15 * 60_000) return false;
      return post.mentions.some((mention) => {
        const lower = mention.toLowerCase();
        return lower === handle || lower === "all";
      });
    });
    if (candidates.length > 0) {
      return candidates.slice(-count);
    }
  }

  return [];
}
