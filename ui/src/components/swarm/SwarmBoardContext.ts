import { createContext } from "react";
import type { ChatMessage, ChatPart, SwarmDetail, SwarmPost } from "../../api";
import type { OrxSource, SwarmPostMeta } from "../../api.gen";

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

function collectParts(parts: ChatPart[], out: ChatPart[] = []): ChatPart[] {
  for (const part of parts) {
    out.push(part);
    if (part.children && part.children.length > 0) {
      collectParts(part.children, out);
    }
  }
  return out;
}

function isSwarmPostTool(tool?: string): boolean {
  if (!tool) return false;
  const lower = tool.toLowerCase();
  return lower.endsWith("swarm_post") || lower.endsWith("swarm_reply") || lower.endsWith("swarm_steer");
}

export function findSwarmPostInTranscript(
  messages: ChatMessage[],
  target: SwarmPostJumpTarget,
): { messageId: string; partId?: string } | null {
  if (messages.length === 0) return null;
  const idPattern = new RegExp(`#${target.postId}\\b`);

  if (target.role === "woken") {
    for (const msg of messages) {
      for (const part of collectParts(msg.parts)) {
        if (!part.orx) continue;
        if (part.orx.postIds?.includes(target.postId)) {
          return { messageId: msg.id, partId: part.id };
        }
        if (part.text && (idPattern.test(part.text) || (target.runId && part.text.includes(target.runId)))) {
          return { messageId: msg.id, partId: part.id };
        }
      }
    }
    let best: { messageId: string; delta: number } | null = null;
    for (const msg of messages) {
      if (msg.role !== "user" || !msg.parts.some((p) => Boolean(p.orx))) continue;
      const delta = msg.createdAt - target.createdAt;
      if (delta >= -5_000 && delta <= 120_000 && (!best || Math.abs(delta) < best.delta)) {
        best = { messageId: msg.id, delta: Math.abs(delta) };
      }
    }
    if (best) return { messageId: best.messageId };
  }

  const createdPattern = new RegExp(`(?:Posted(?:\\s+reply)?|directive)\\s+#${target.postId}\\b`, "i");
  for (const msg of messages) {
    for (const part of collectParts(msg.parts)) {
      if (part.type !== "tool" || !isSwarmPostTool(part.tool)) continue;
      const output = part.state?.output ?? "";
      if (output && createdPattern.test(output)) {
        return { messageId: msg.id, partId: part.id };
      }
    }
  }

  const needle = target.body?.trim();
  if (needle) {
    const prefix = needle.slice(0, 120);
    for (const msg of messages) {
      for (const part of collectParts(msg.parts)) {
        if (part.type !== "tool" || !isSwarmPostTool(part.tool)) continue;
        const inputBody = typeof part.state?.input?.body === "string" ? part.state.input.body.trim() : "";
        if (inputBody && (inputBody === needle || inputBody.startsWith(prefix) || needle.startsWith(inputBody.slice(0, 120)))) {
          return { messageId: msg.id, partId: part.id };
        }
      }
    }
  }

  if (target.runId) {
    for (const msg of messages) {
      for (const part of collectParts(msg.parts)) {
        if (
          part.orx?.from === target.runId
          || part.state?.output?.includes(target.runId)
          || part.text?.includes(target.runId)
        ) {
          return { messageId: msg.id, partId: part.id };
        }
      }
    }
  }

  let spanning: ChatMessage | null = null;
  let closest: { messageId: string; delta: number } | null = null;
  for (const msg of messages) {
    if (msg.role !== "assistant") continue;
    const end = msg.completedAt ?? msg.createdAt + 60_000;
    if (msg.createdAt - 10_000 <= target.createdAt && target.createdAt <= end + 10_000) {
      spanning = msg;
      break;
    }
    const delta = Math.abs(msg.createdAt - target.createdAt);
    if (!closest || delta < closest.delta) {
      closest = { messageId: msg.id, delta };
    }
  }
  if (spanning) return { messageId: spanning.id };
  if (closest) return { messageId: closest.messageId };
  return null;
}
