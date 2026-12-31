import { useQuery } from "@tanstack/react-query";
import { ChatImageScope, Md } from "@/components/files/Md";
import type { TaskRoute } from "@/components/layout/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import type { RightPaneTabs } from "@/components/layout/useRightPaneTabs";
import { m } from "@/paraglide/messages.js";
import type { PlanViewDef } from "@/utils/workspaceTabs";
import { findPartById } from "./ToolRows";

export function PlanTab({ tab: { sessionId, promptId }, route, plan, onOpenFile }: {
  tab: PlanViewDef;
  route: TaskRoute;
  plan: string | undefined;
  onOpenFile: RightPaneTabs["openChatFile"];
}) {
  const enabled = Boolean(route.sessionsQuery.data?.some((session) => session.id === sessionId));
  const { data: savedPlan } = useQuery({
    ...useWorkspace().queries.getChatMessagesQuery(sessionId),
    enabled,
    subscribed: enabled,
    select: ({ messages }) => findPartById(messages.flatMap((message) => message.parts), promptId)?.prompt?.plan ?? null,
  });
  return (
    <div className="pane-content flex-1 min-h-0 relative plan-tab-content overflow-y-auto [overflow-anchor:none] bg-background py-4.5 px-6 [&_.md]:max-w-readable">
      <ChatImageScope projectId={route.projectId} sessionId={sessionId}>
        <Md
          partId={promptId}
          text={savedPlan === undefined ? plan || m.artifacts_tab_loading() : savedPlan ?? m.model_picker_unavailable()}
          onOpenFile={(path, line, exp, ref, intent) => onOpenFile(path, sessionId, line, exp, ref, intent)}
        />
      </ChatImageScope>
    </div>
  );
}
