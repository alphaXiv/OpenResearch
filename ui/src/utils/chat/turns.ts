import type { ChatMessage, ChatPart } from "@/api/api";
import { LOCAL_PREFIX, SHELL_TOOL } from "@/queries/chatState";

const TURN_MARKER_TOOLS = new Set(["provider_switch", "compacted"]);

export function latestTurnIndex(messages: ChatMessage[]) {
  let index = messages.length - 1;
  while (index > 0 && !startsTurn(messages[index])) index--;
  return index;
}

export function startsTurn(message: ChatMessage) {
  if (message.id.startsWith(LOCAL_PREFIX)) return false;
  if (message.role === "user") return !shellExchangePart(message);
  return !message.parts.every((part) => (part.tool && TURN_MARKER_TOOLS.has(part.tool))
    || (part.type === "prompt" && part.prompt?.kind === "permission"));
}

export function shellExchangePart(message: ChatMessage): ChatPart | null {
  const part = message.parts.length === 1 ? message.parts[0] : undefined;
  return message.role === "user" && part?.type === "tool" && part.tool === SHELL_TOOL ? part : null;
}
