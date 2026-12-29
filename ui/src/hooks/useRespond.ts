import { useCallback, useRef } from "react";
import type { RespondReq } from "@/api/api.gen";
import { mutRespondChat } from "@/mutations/chat";
import { findPartById } from "@/utils/chat/chatRendering";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import { useWorkspace } from "./useWorkspace";

export type Respond = ReturnType<typeof useRespond>;

export function useRespond(projectId: string, chat: ActiveChat, agent: AgentSelectionState) {
  const workspace = useWorkspace();
  const { activeId, allMessages } = chat;
  const { withFullAccess } = agent;
  const withFullAccessRef = useRef(withFullAccess);
  withFullAccessRef.current = withFullAccess;
  const allMessagesRef = useRef(allMessages);
  allMessagesRef.current = allMessages;
  return useCallback(
    (answer: RespondReq): Promise<boolean> => {
      if (!activeId) return Promise.resolve(false);
      const deliver = () => mutRespondChat.runAsHeadlessPromise(workspace, { id: activeId, projectId }, answer, {}).then(() => true, (error: unknown) => {
        showAlert(errorText(error), "error");
        return false;
      });
      const endTurnApproval = () => {
        const prompt = allMessagesRef.current
          .map((message) => findPartById(message.parts, answer.promptId))
          .find(Boolean)?.prompt;
        return prompt?.kind === "permission" && !prompt.nativeId;
      };
      const bypass = answer.approve === true
        && (answer.resumeMode === "bypassPermissions" || (!answer.resumeMode && endTurnApproval()));
      return new Promise((resolve) =>
        withFullAccessRef.current(bypass, () => void deliver().then(resolve), () => resolve(false)));
    },
    [workspace, activeId, projectId],
  );
}
