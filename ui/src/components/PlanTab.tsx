import { useMemo, type ComponentProps } from "react";
import { useQuery } from "@tanstack/react-query";
import { m } from "../paraglide/messages.js";
import { useWorkspace } from "../workspace";
import type { PlanViewDef } from "../workspaceTabs";
import { findPartById } from "./chat/ToolRows";
import { TabBody } from "./layout/TabBody";
import { ChatImageScope, Md } from "./Md";

export function PlanTab({ projectId, tab, available, onOpenFile }: {
  projectId: string;
  tab: PlanViewDef;
  available: boolean;
  onOpenFile: ComponentProps<typeof Md>["onOpenFile"];
}) {
  const { getChatMessagesQuery } = useWorkspace().queries;
  const { data } = useQuery({ ...getChatMessagesQuery(tab.sessionId), enabled: available, subscribed: available });
  const plan = useMemo(() => {
    if (!data) return tab.plan || m.artifacts_tab_loading();
    const part = data.messages.map((message) => findPartById(message.parts, tab.promptId)).find((found) => found);
    return part?.prompt?.plan ?? m.model_picker_unavailable();
  }, [data, tab.plan, tab.promptId]);

  return (
    <TabBody>
      <div className="pane-content flex-1 min-h-0 relative plan-tab-content overflow-y-auto [overflow-anchor:none] bg-background py-4.5 px-6 [&_.md]:max-w-readable">
        <ChatImageScope projectId={projectId} sessionId={tab.sessionId}>
          <Md partId={tab.promptId} text={plan} onOpenFile={onOpenFile} />
        </ChatImageScope>
      </div>
    </TabBody>
  );
}
