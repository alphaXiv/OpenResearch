import { useContext, type Dispatch, type ReactNode, type SetStateAction } from "react";
import { Maximize2, Minimize2, X } from "lucide-react";
import { useShell } from "@/components/sidebar/Shell";
import { IconButton, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { usePanelResize } from "@/hooks/usePanelResize";
import { m } from "@/paraglide/messages.js";
import { navigateKeyboardList } from "@/utils/keyboardNavigation";
import { panelMaxWidth } from "@/utils/panelLayout";

export function RightPane({ mobile, stackPanel, panelMax, setPanelMax, onClose, tabStrip, tools, children }: {
  mobile: boolean;
  stackPanel: boolean;
  panelMax: boolean;
  setPanelMax: Dispatch<SetStateAction<boolean>>;
  onClose: () => void;
  tabStrip: ReactNode;
  tools: ReactNode;
  children: ReactNode;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const { windowWidth, railDocked: railVisible, railWidth, panelWidth, setPanelWidth } = useShell();
  const visiblePanelWidth = Math.min(panelWidth, panelMaxWidth(windowWidth, railVisible ? railWidth : 0));
  const resizePanel = usePanelResize({ panelMax, setPanelMax, setPanelWidth, sidebarWidth: railVisible ? railWidth : 0 });

  return (
    <aside
      className={cn(
        "right-pane relative shrink-0 min-w-0 flex flex-col bg-background overflow-hidden",
        stackPanel ? "border-t border-t-border" : "border-s border-s-border",
        panelMax && "max fixed inset-0 z-40 border-s-0",
        mobile && "fixed inset-x-0 top-[env(safe-area-inset-top)] bottom-mobile-nav z-40 w-full border-0",
      )}
      style={mobile || panelMax ? undefined : stackPanel ? { width: "100%", height: "50%" } : { width: visiblePanelWidth }}
      data-onboarding="experiments"
    >
      {!stackPanel && !mobile && <div
        className={`absolute start-0 top-0 bottom-0 w-1.5 z-30 [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover ${panelMax ? "cursor-e-resize" : "cursor-col-resize"}`}
        title={panelMax ? m.app_drag_to_restore_panel() : m.app_drag_to_resize_panel()}
        onPointerDown={resizePanel}
      />}
      <div className={`tabs relative flex items-end gap-0 pt-1.5 pe-1.5 pb-0 ps-2 h-9.5 mac-titlebar:pt-2 mac-titlebar:h-[calc(2.5rem/min(1,var(--desktop-page-zoom,1)))] bg-background shrink-0 after:absolute after:inset-x-0 after:bottom-0 after:h-px after:bg-border ${mobile ? "min-h-13" : ""} ${panelMax ? "mac-titlebar:ps-titlebar-controls" : ""}`}>
        {tabStrip}
        {tools}
        <div className="ms-auto inline-flex items-center gap-0.5 self-center py-0 ps-1.5 pe-0.5 mac-titlebar:pe-1 shrink-0">
          {!mobile && <Tooltip interactive content={panelMax ? m.app_restore_panel() : m.app_expand_panel()}>
            <IconButton
              size="small"
              className="rounded-md"
              aria-label={panelMax ? m.app_restore_panel() : m.app_expand_panel()}
              onClick={() => setPanelMax((m) => !m)}
            >
              {panelMax ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
            </IconButton>
          </Tooltip>}
          <Tooltip interactive content={m.app_close_panel()}>
            <IconButton
              size="small"
              className={cn("rounded-md", mobile && "size-11")}
              aria-label={m.app_close_panel()}
              onClick={onClose}
            >
              <X size={14} />
            </IconButton>
          </Tooltip>
        </div>
      </div>
      <div data-workspace-content role="region" aria-labelledby={elementId("active-workspace-tab")} tabIndex={-1} onKeyDown={navigateKeyboardList} className="relative flex min-h-0 flex-1 flex-col focus-visible:after:pointer-events-none focus-visible:after:absolute focus-visible:after:inset-0 focus-visible:after:z-50 focus-visible:after:border-2 focus-visible:after:border-focus focus-visible:after:content-['']">
      {children}
      </div>
    </aside>
  );
}
