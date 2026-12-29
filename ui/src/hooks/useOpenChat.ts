import { useCallback, type Dispatch, type SetStateAction } from "react";
import { useRouter } from "@tanstack/react-router";
import type { useSideChats } from "@/hooks/useSideChats";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mainChatId } from "@/utils/chat/delegates";
import { sideChatPanelWidth } from "@/utils/panelLayout";
import { taskLocation } from "@/utils/workspaceState";

export function useOpenChat({ projectId, activeSessionId, mobile, closePanel, setPanelMax, setPanelWidth, setActiveSwarmTabKey, sideChats, focusComposer, onActiveSessionChange }: {
  projectId: string;
  activeSessionId: string | null;
  mobile: boolean;
  closePanel: () => void;
  setPanelMax: (max: boolean) => void;
  setPanelWidth: Dispatch<SetStateAction<number>>;
  setActiveSwarmTabKey: (key: string | null) => void;
  sideChats: ReturnType<typeof useSideChats>;
  focusComposer: () => void;
  onActiveSessionChange: (sessionId: string | null, options?: { projectId?: string }) => void;
}) {
  const router = useRouter();
  const { queryClient } = useWorkspace();
  const { listChatSessionsQuery } = useWorkspace().queries;
  const { setSideComposerFocusNonce, focusSideTab } = sideChats;
  const revealMainChat = useCallback(() => {
    if (mobile) {
      setActiveSwarmTabKey(null);
      closePanel();
    }
    setPanelMax(false);
    focusComposer();
  }, [focusComposer, mobile, closePanel, setActiveSwarmTabKey, setPanelMax]);

  const openChat = useCallback((sessionId: string, owner = projectId) => {
    const mainId = mainChatId(queryClient.getQueryData(listChatSessionsQuery(owner).queryKey) ?? [], sessionId);

    if (sessionId === activeSessionId) revealMainChat();
    else if (mainId === activeSessionId) focusSideTab(sessionId);
    else if (!mainId || mainId === sessionId) onActiveSessionChange(sessionId, { projectId: owner });
    else {
      setActiveSwarmTabKey(null);
      setSideComposerFocusNonce((nonce) => nonce + 1);
      setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
      void router.navigate({ href: taskLocation(owner, mainId, { kind: "side", sessionId }) });
    }
  }, [queryClient, listChatSessionsQuery, projectId, activeSessionId, revealMainChat, focusSideTab, onActiveSessionChange, setActiveSwarmTabKey, setSideComposerFocusNonce, setPanelWidth, router]);
  return { revealMainChat, openChat };
}
