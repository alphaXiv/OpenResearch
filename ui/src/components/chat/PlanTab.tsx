import { ChatImageScope, Md } from "@/components/files/Md";
import type { TabOpenIntent } from "@/utils/tabPreview";
import type { PlanViewDef } from "@/utils/workspaceTabs";

export function PlanTab({ projectId, planTab, text, onOpenFile }: {
  projectId: string;
  planTab: PlanViewDef;
  text: string;
  onOpenFile: (path: string, line: number | undefined, exp: string | undefined, ref: string | undefined, intent: TabOpenIntent) => void;
}) {
  return (
    <div className="pane-content flex-1 min-h-0 relative plan-tab-content overflow-y-auto [overflow-anchor:none] bg-background py-4.5 px-6 [&_.md]:max-w-readable">
      <ChatImageScope projectId={projectId} sessionId={planTab.sessionId}>
      <Md
        partId={planTab.promptId}
        text={text}
        onOpenFile={onOpenFile}
      />
      </ChatImageScope>
    </div>
  );
}
