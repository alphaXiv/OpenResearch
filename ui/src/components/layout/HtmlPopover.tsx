import { useMemo, useRef, useState, type ComponentProps } from "react";
import { PanelRight, X } from "lucide-react";
import type { Project } from "@/api/api";
import { ChatPanel } from "@/components/chat/ChatPanel";
import type { ArtifactsTab } from "@/components/files/ArtifactsTab";
import { SwarmScope } from "@/components/swarm/SwarmScope";
import { Dialog, DialogContent } from "@/components/ui";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { TooltipIconButton } from "@/components/ui/TooltipIconButton";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { FileTab } from "./FileTab";
import type { HtmlPopoverDef, RightPaneTabs } from "./useRightPaneTabs";
import type { Swarms } from "./useSwarms";

export function HtmlPopover({ popover: { file, sessionId }, project, mainSessionId, tabs, swarm, chat, artifacts, narrow }: {
  popover: HtmlPopoverDef;
  project: Project;
  mainSessionId: string | null;
  tabs: RightPaneTabs;
  swarm: Swarms;
  chat: Omit<ComponentProps<typeof ChatPanel>, "activeSessionId">;
  artifacts: ComponentProps<typeof ArtifactsTab>["artifacts"];
  narrow: boolean;
}) {
  const page = useRef<HTMLDivElement>(null);
  const [popup, setPopup] = useState<HTMLDivElement | null>(null);
  const dom = useMemo(() => ({ portalContainer: popup ?? undefined, id: (name: string) => `html-popover-${name}` }), [popup]);
  const close = () => void tabs.closeHtmlPopover();
  const closeButton = <TooltipIconButton label={m.tour_close()} size="small" onClick={close}><X size={16} /></TooltipIconButton>;
  const isMember = swarm.detail?.members.some((member) => member.sessionId === sessionId);
  return (
    <Dialog open onOpenChange={(open, details) => {
      if (details.reason === "escape-key") {
        details.cancel();
        details.allowPropagation();
      } else if (!open) close();
    }}>
      <EscapeScope onEscape={close} exclusive={false} />
      <DialogContent ref={setPopup} initialFocus={page} aria-label={ltr(file.path)} className="flex h-full w-full overflow-hidden p-0">
        <WorkspaceDomContext value={dom}>
          <div ref={page} tabIndex={-1} className="right-pane min-w-0 flex-1 outline-none [&_.file-view-header]:min-h-12">
            <FileTab
              file={file}
              project={project}
              sessionId={mainSessionId}
              views={tabs.files}
              artifacts={artifacts}
              remote={chat.runtime.kind === "ssh"}
              onOpenFile={(path, fileSessionId, ref, intent) => tabs.openChatFile(path, fileSessionId, undefined, undefined, ref, intent)}
              onEdit={() => tabs.promoteTab(file)}
              actions={<>
                <TooltipIconButton label={m.app_open_in_panel()} size="small" onClick={tabs.moveHtmlPopoverToPanel}><PanelRight size={14} /></TooltipIconButton>
                {narrow && closeButton}
              </>}
            />
          </div>
          {!narrow && (
            <div className="flex w-1/3 min-w-90 max-w-160 shrink-0 border-s border-border">
              <SwarmScope detail={swarm.detail} sessionId={sessionId} onJumpToPost={swarm.jumpToPost}>
                <ChatPanel
                  {...chat}
                  key={sessionId}
                  embedded
                  region="left"
                  hideDelete
                  lockAgentSettings={isMember}
                  hidePermissions={isMember}
                  confirmStop={isMember}
                  sharedDraftKey={sessionId === mainSessionId ? sessionId : undefined}
                  activeSessionId={sessionId}
                  headerTools={<div className="workspace-tools absolute end-3 top-2 z-30">{closeButton}</div>}
                />
              </SwarmScope>
            </div>
          )}
        </WorkspaceDomContext>
      </DialogContent>
    </Dialog>
  );
}
