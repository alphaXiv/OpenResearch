import { useEffect, useMemo, useState } from "react";
import type { Chat } from "@/hooks/useChat";
import { LOCAL_UPLOAD_PREFIX } from "@/queries/chatState";
import { shellExchangePart } from "@/utils/chat/turns";

export function usePendingPrompts({ activeId, messages, busy, state: { busySessions } }: Chat) {
  const nativePrompts = busy ? messages.flatMap((message) => message.parts.flatMap((part) =>
    part.type === "prompt" && part.prompt && !part.prompt.resolved && part.prompt.nativeId ? [part.prompt] : [],
  )) : [];
  const pendingQuestions = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved && (!part.prompt.nativeId || busy),
  )), [messages, busy]);
  const pendingEnv = useMemo(() => messages.flatMap((message) => message.parts).find((part) =>
    part.type === "prompt" && part.prompt?.kind === "env" && !part.prompt.resolved,
  ), [messages]);
  const pendingSwarmProposals = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "swarm_setup" && !part.prompt.resolved && part.prompt.swarmSetup,
  )), [messages]);
  const pendingPlan = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i--) {
      if (messages[i].id.startsWith(LOCAL_UPLOAD_PREFIX) && messages[i].parentId !== messages[i - 1]?.id) continue;
      if (messages[i].role === "user" && !shellExchangePart(messages[i])) break;
      for (const part of messages[i].parts) {
        if (part.type === "prompt" && part.prompt?.kind === "plan" && !part.prompt.resolved) {
          return {
            promptId: part.id,
            plan: part.prompt.plan ?? "",
            synthesized: !!part.prompt.synthesized,
          };
        }
      }
    }
    return null;
  }, [messages]);
  const [revising, setRevising] = useState<{ sessionId: string; promptId: string } | null>(null);
  useEffect(() => {
    if (!revising) return;
    const stillBusy = busySessions.has(revising.sessionId);
    const replaced =
      revising.sessionId === activeId && pendingPlan && pendingPlan.promptId !== revising.promptId;
    if (!stillBusy || replaced) setRevising(null);
  }, [revising, pendingPlan, busySessions, activeId]);

  return {
    awaitingInput: nativePrompts.length > 0, pendingQuestions, pendingEnv, pendingSwarmProposals, pendingPlan,
    revisingPlan: revising?.sessionId === activeId && revising.promptId === pendingPlan?.promptId, setRevising,
    canSteerTurn: busy && !pendingPlan && nativePrompts.every((prompt) => prompt.kind === "permission"),
  };
}
