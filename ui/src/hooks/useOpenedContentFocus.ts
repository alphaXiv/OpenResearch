import { useLayoutEffect, useRef } from "react";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import { rightTabKey, type RightTab } from "@/utils/workspaceTabs";

export function useOpenedContentFocus({ panelOpen, mainView, activeTabKey }: {
  panelOpen: boolean;
  mainView: "chat" | SettingsTab;
  activeTabKey: string;
}) {
  const bodyRef = useRef<HTMLDivElement>(null);
  const pendingTabFocus = useRef<string | null>(null);
  const pendingViewFocus = useRef<SettingsTab | null>(null);
  useLayoutEffect(() => {
    if (pendingTabFocus.current && panelOpen && mainView === "chat" && pendingTabFocus.current === activeTabKey) {
      const content = bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-workspace-content]");
      if (content) {
        if (!document.activeElement?.closest("[role=search]")) content.focus();
        pendingTabFocus.current = null;
      }
    }
    if (pendingViewFocus.current && pendingViewFocus.current === mainView) {
      const view = bodyRef.current?.querySelector<HTMLElement>(".chat-pane h1");
      if (view) {
        view.focus();
        pendingViewFocus.current = null;
      }
    }
  });

  const focusOpenedTab = (tab: RightTab, open: () => void) => {
    const key = rightTabKey(tab);
    pendingViewFocus.current = null;
    const content = panelOpen && mainView === "chat" && key === activeTabKey
      ? bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-workspace-content]") : null;
    if (content) content.focus();
    pendingTabFocus.current = content ? null : key;
    open();
  };

  const focusOpenedView = (view: SettingsTab, open: () => void) => {
    pendingTabFocus.current = null;
    const currentView = mainView === view ? bodyRef.current?.querySelector<HTMLElement>(".chat-pane h1") : null;
    if (currentView) currentView.focus();
    pendingViewFocus.current = currentView ? null : view;
    open();
  };
  return { bodyRef, pendingTabFocus, pendingViewFocus, focusOpenedTab, focusOpenedView };
}

export type OpenedContentFocus = ReturnType<typeof useOpenedContentFocus>;
