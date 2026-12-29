import { useQuery } from "@tanstack/react-query";
import type { AgentSelection as ModelSelection } from "@/api/api";
import { isTurnStatusPart, isUsageLimitPart } from "@/utils/chat/chatRendering";
import { latestTurnIndex } from "@/utils/chat/turns";
import type { ActiveChat } from "./useActiveChat";
import { useWorkspace } from "./useWorkspace";

export type UsageLimits = ReturnType<typeof useUsageLimits>;

export function useUsageLimits(chat: ActiveChat) {
  const { getUsageQuery } = useWorkspace().queries;
  const { openSession, messages, queued, busy } = chat;
  const usage = useQuery(getUsageQuery()).data;
  const limitTimerStopped = openSession?.limitTimerStopped ?? false;
  const limitTurn = messages[latestTurnIndex(messages)]?.parts
    .find((part) => isTurnStatusPart(part) && isUsageLimitPart(part))?.state?.input;
  const limitFor = (target: Pick<ModelSelection, "harness" | "profile" | "model">) =>
    usage?.limits.find((limit) => limit.harness === target.harness && (limit.profile ?? null) === (target.profile ?? null)
      && (!limit.model || limit.model === target.model));
  const queueTarget = queued[0]?.dispatchState === "queued" ? queued[0].target : null;
  const waitingTarget = !busy && !limitTurn && queueTarget && (limitTimerStopped || limitFor(queueTarget)) ? queueTarget : null;
  return { usage, limitTimerStopped, limitTurn, limitFor, waitingTarget };
}
