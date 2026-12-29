import { useCallback } from "react";
import { m } from "@/paraglide/messages.js";
import { mutSelectChatBranch, mutForkChatTurn } from "@/mutations/chat";
import { ltr } from "@/utils/i18n";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import { useWorkspace } from "./useWorkspace";

export function useTurnForks({ projectId, chat, agent, pinTranscriptToBottom }: {
  projectId: string;
  chat: ActiveChat;
  agent: AgentSelectionState;
  pinTranscriptToBottom: () => void;
}) {
  const workspace = useWorkspace();
  const { activeId, busy, dispatch } = chat;
  const { activeHarness } = agent;
  const forkTurn = useCallback(
    (messageId: string, text: string) => {
      if (!activeId || busy || !activeHarness?.agentReady) return;
      const sid = activeId;
      pinTranscriptToBottom();
      mutForkChatTurn.runWithOptions(workspace, { id: sid, projectId }, messageId, text, {
        onError: (err) => {
          const detail = err instanceof Error ? err.message : String(err);
          dispatch({ type: "localError", sessionId: sid, text: m.chat_resend_failed({ error: ltr(detail) }) });
        },
      });
    },
    [workspace, activeId, projectId, busy, activeHarness?.agentReady, pinTranscriptToBottom, dispatch],
  );

  const selectBranch = useCallback(
    (leafId: string) => {
      if (!activeId || busy) return;
      const sid = activeId;
      mutSelectChatBranch.runWithOptions(workspace, sid, leafId, {
        onError: (err) => {
          const detail = err instanceof Error ? err.message : String(err);
          dispatch({ type: "localError", sessionId: sid, text: m.chat_switch_fork_failed({ error: ltr(detail) }) });
        },
      });
    },
    [workspace, activeId, busy, dispatch],
  );

  return { forkTurn, selectBranch };
}
