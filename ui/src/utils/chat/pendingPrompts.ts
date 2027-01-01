import type { ChatMessage } from "@/api/api";
import { LOCAL_UPLOAD_PREFIX } from "@/queries/chatState";
import { shellExchangePart } from "./turns";

const openPrompts = (messages: ChatMessage[], kind: string) => messages.flatMap((message) =>
  message.parts.filter((part) => part.type === "prompt" && part.prompt?.kind === kind && !part.prompt.resolved));

function openPlan(messages: ChatMessage[]) {
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].id.startsWith(LOCAL_UPLOAD_PREFIX) && messages[i].parentId !== messages[i - 1]?.id) continue;
    if (messages[i].role === "user" && !shellExchangePart(messages[i])) break;
    for (const part of messages[i].parts) {
      if (part.type === "prompt" && part.prompt?.kind === "plan" && !part.prompt.resolved) {
        return { promptId: part.id, plan: part.prompt.plan ?? "", synthesized: !!part.prompt.synthesized };
      }
    }
  }
  return null;
}

export function pendingPrompts(messages: ChatMessage[], busy: boolean) {
  const native = busy ? messages.flatMap((message) => message.parts.flatMap((part) =>
    part.type === "prompt" && part.prompt && !part.prompt.resolved && part.prompt.nativeId ? [part.prompt] : [],
  )) : [];
  const plan = openPlan(messages);
  return {
    awaitingInput: native.length > 0,
    questions: openPrompts(messages, "question").filter((part) => !part.prompt?.nativeId || busy),
    env: openPrompts(messages, "env").at(0),
    swarmProposals: openPrompts(messages, "swarm_setup").filter((part) => part.prompt?.swarmSetup),
    plan,
    canSteerTurn: busy && !plan && native.every((prompt) => prompt.kind === "permission"),
  };
}
