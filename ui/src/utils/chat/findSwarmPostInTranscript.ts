import type { ChatMessage, ChatPart } from "@/api/api";
import type { SwarmPostJumpTarget } from "@/components/swarm/SwarmBoardContext";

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
