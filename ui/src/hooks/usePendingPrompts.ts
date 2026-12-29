import { useEffect, useMemo, useState } from "react";
import { LOCAL_UPLOAD_PREFIX } from "@/queries/chatState";
import { shellExchangePart } from "@/utils/chat/turns";
import type { ActiveChat } from "./useActiveChat";

export type PendingPrompts = ReturnType<typeof usePendingPrompts>;

export function usePendingPrompts(chat: ActiveChat, pendingSwarmSourceSessionId: string | null | undefined) {
  const { activeId, messages, busy, state } = chat;
  const pendingNativePrompts = busy ? messages.flatMap((message) => message.parts.flatMap((part) =>
    part.type === "prompt" && part.prompt && !part.prompt.resolved && part.prompt.nativeId ? [part.prompt] : [],
  )) : [];
  const awaitingInput = pendingNativePrompts.length > 0;
  const pendingQuestions = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved && (!part.prompt.nativeId || busy),
  )), [messages, busy]);
  const pendingEnv = useMemo(() => messages.flatMap((message) => message.parts).find((part) =>
    part.type === "prompt" && part.prompt?.kind === "env" && !part.prompt.resolved,
  ), [messages]);
  const pendingSwarmProposals = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "swarm_setup" && !part.prompt.resolved && part.prompt.swarmSetup,
  )), [messages]);
  const activeSwarmProposalPart = pendingSwarmProposals.at(-1) ?? null;
  const dockedSwarmProposal = !(pendingSwarmSourceSessionId && pendingSwarmSourceSessionId === activeId)
    && activeSwarmProposalPart?.prompt?.swarmSetup
    ? {
      key: `${activeSwarmProposalPart.id}:${activeSwarmProposalPart.prompt.swarmSetup.revision ?? 0}:${JSON.stringify(activeSwarmProposalPart.prompt.swarmSetup)}`,
      proposal: activeSwarmProposalPart.prompt.swarmSetup,
      partId: activeSwarmProposalPart.id,
    }
    : null;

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
  const revisingPlan = revising?.sessionId === activeId ? revising : null;
  useEffect(() => {
    if (!revising) return;
    const stillBusy = state.busySessions.has(revising.sessionId);
    const replaced =
      revising.sessionId === activeId && pendingPlan && pendingPlan.promptId !== revising.promptId;
    if (!stillBusy || replaced) setRevising(null);
  }, [revising, pendingPlan, state.busySessions, activeId]);

  const canSteerTurn =
    busy &&
    !pendingPlan &&
    pendingNativePrompts.every((prompt) => prompt.kind === "permission");

  return {
    awaitingInput, pendingQuestions, pendingEnv, pendingSwarmProposals, dockedSwarmProposal,
    pendingPlan, revisingPlan, setRevising, canSteerTurn,
  };
}
