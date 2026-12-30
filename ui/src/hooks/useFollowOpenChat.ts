import { useEffect, type RefObject } from "react";
import { useWorkspace } from "./useWorkspace";

export function useFollowOpenChat(
  projectId: string,
  openRef: RefObject<{ activeId: string | null; mainView: string }>,
  openChatRef: RefObject<(sessionId: string | null, options: { projectId?: string; replace: boolean }) => void>,
) {
  const { listen } = useWorkspace().events;
  useEffect(() => listen({
    "chat.session"({ session }) {
      if (session.id === openRef.current.activeId && session.projectId !== projectId) {
        openChatRef.current(session.id, { projectId: session.projectId, replace: true });
      }
    },
    "chat.session.deleted"({ sessionId }) {
      const open = openRef.current;
      if (sessionId === open.activeId && open.mainView === "chat") openChatRef.current(null, { replace: true });
    },
  }), [projectId, listen, openRef, openChatRef]);
}
