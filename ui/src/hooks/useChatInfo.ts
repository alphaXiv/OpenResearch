import { useMemo, useRef } from "react";
import type { ChatSession } from "@/api/api";
import { delegateModelLabel } from "@/utils/chat/delegates";

export function useChatInfo(sessions: ChatSession[] | undefined, modelName: Parameters<typeof delegateModelLabel>[1]) {
  const chatSessionsRef = useRef(sessions);
  chatSessionsRef.current = sessions;
  const chatInfoKey = (sessions ?? [])
    .map((session) => `${session.id}\u0000${session.title ?? ""}\u0000${session.model ?? ""}\u0000${session.harness}\u0000${session.profile ?? ""}`)
    .join("\u0001");
  const chatInfo = useMemo(() => {
    void chatInfoKey;
    const chats = new Map((chatSessionsRef.current ?? []).map((session) => [
      session.id,
      { title: session.title?.trim() || delegateModelLabel(session, modelName), harness: session.harness },
    ]));
    return (sessionId: string) => chats.get(sessionId);
  }, [chatInfoKey, modelName]);
  return chatInfo;
}
