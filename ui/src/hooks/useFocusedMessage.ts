import { useCallback, useState } from "react";
import type { ChatSession } from "@/api/api";
import type { SearchHit } from "@/api/api.gen";
import type { FocusedMessage } from "@/components/chat/Transcript";
import type { SwarmTab } from "@/hooks/useSwarmTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { showAlert } from "@/utils/showAlert";
import type { RightTab } from "@/utils/workspaceTabs";

export function useFocusedMessage({ projectId, routeProjectId, activeSessionId, sessions, panelCoversChat, activeSwarmTab, rightTab, openChat }: {
  projectId: string;
  routeProjectId: string | null | undefined;
  activeSessionId: string | null;
  sessions: ChatSession[] | undefined;
  panelCoversChat: boolean;
  activeSwarmTab: SwarmTab | null;
  rightTab: RightTab;
  openChat: (sessionId: string, owner?: string) => void;
}) {
  const { citedMessage } = useWorkspace().api;
  const [requestedFocus, setRequestedFocus] = useState<FocusedMessage | null>(null);
  const focusedMessage = routeProjectId === projectId ? requestedFocus : null;
  const openSearchHit = useCallback((hit: SearchHit, query: string) => {
    const visible = hit.projectId === projectId && (hit.sessionId === activeSessionId ? !panelCoversChat
      : !activeSwarmTab && typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "side" && rightTab.sessionId === hit.sessionId);
    if (!visible) openChat(hit.sessionId, hit.projectId);
    setRequestedFocus({ sessionId: hit.sessionId, messageId: hit.messageId, nonce: Date.now(), query, partId: hit.partId ?? undefined, spawnPartId: hit.spawnPartId ?? undefined });
  }, [projectId, activeSessionId, panelCoversChat, activeSwarmTab, rightTab, openChat]);
  const clearSearch = useCallback(() => setRequestedFocus((current) => current?.query ? { ...current, query: undefined } : current), []);
  const openMessage = useCallback((cited: string) => {
    const missing = () => showAlert(m.chat_cited_message_missing(), "error");
    void citedMessage(cited).then(({ projectId: owner, sessionId, messageId }) => {
      const here = !owner || owner === projectId;
      if (here && !sessions?.some((session) => session.id === sessionId)) { missing(); return; }
      openChat(sessionId, owner ?? undefined);
      setRequestedFocus({ sessionId, messageId, nonce: Date.now() });
    }, missing);
  }, [projectId, sessions, openChat, citedMessage]);
  return { focusedMessage, setRequestedFocus, openSearchHit, clearSearch, openMessage };
}
