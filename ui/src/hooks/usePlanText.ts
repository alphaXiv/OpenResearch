import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { findPartById } from "@/utils/chat/chatRendering";
import type { PlanViewDef } from "@/utils/workspaceTabs";

export function usePlanText(planTab: PlanViewDef | null, planTabs: PlanViewDef[], sessions: string[] | null) {
  const { getChatMessagesQuery } = useWorkspace().queries;
  const planSessionId = planTab?.sessionId;
  const planPromptId = planTab?.promptId;
  const planEnabled = Boolean(planSessionId && planPromptId && sessions?.includes(planSessionId));
  const planQuery = useQuery({ ...getChatMessagesQuery(planSessionId ?? ""), enabled: planEnabled, subscribed: planEnabled });
  const planContent = useMemo(() => {
    if (!planSessionId || !planPromptId || !planQuery.data) return null;
    const part = planQuery.data.messages.flatMap((message) => {
      const found = findPartById(message.parts, planPromptId);
      return found ? [found] : [];
    }).at(0);
    return { key: `${planSessionId}:${planPromptId}`, text: part?.prompt?.plan ?? null };
  }, [planSessionId, planPromptId, planQuery.data]);
  if (!planTab) return "";
  return planContent?.key === `${planTab.sessionId}:${planTab.promptId}` ? planContent.text ?? m.model_picker_unavailable() : planTabs.find((tab) => tab.promptId === planTab.promptId)?.plan || m.artifacts_tab_loading();
}
