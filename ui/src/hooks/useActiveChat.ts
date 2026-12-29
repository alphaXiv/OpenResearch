import { useMemo } from "react";
import type { ChatMessage, ChatSession } from "@/api/api";
import { LOCAL_UPLOAD_PREFIX } from "@/queries/chatState";
import { activePath } from "@/utils/chat/transcriptTree";
import { useWorkspace } from "./useWorkspace";

const NO_MESSAGES: ChatMessage[] = [];

export type ActiveChat = ReturnType<typeof useActiveChat>;

export function useActiveChat({ projectId, activeId, mainView, sessions }: {
  projectId: string;
  activeId: string | null;
  mainView: string;
  sessions: ChatSession[];
}) {
  const { useChatState } = useWorkspace().chat;
  const [state, dispatch, historyQuery] = useChatState(projectId, mainView === "chat" ? activeId : null);
  const openSession = sessions.find((s) => s.id === activeId);

  const allMessages = activeId ? (state.messagesBySession[activeId] ?? NO_MESSAGES) : NO_MESSAGES;
  const activeLeafId = activeId ? (state.activeLeafBySession[activeId] ?? null) : null;
  const messages = useMemo(() => {
    const path = activePath(allMessages, activeLeafId);
    const pathIds = new Set(path.map((m) => m.id));
    const pendingUploads = allMessages.filter(
      (m) => m.id.startsWith(LOCAL_UPLOAD_PREFIX) && !pathIds.has(m.id),
    );
    return pendingUploads.length ? [...path, ...pendingUploads] : path;
  }, [allMessages, activeLeafId]);
  const queueItems = activeId ? state.queuedBySession[activeId] : undefined;
  const [queued, steers] = useMemo(() => {
    const items = queueItems ?? [];
    return [
      items.filter((item) => item.dispatchState !== "steering"),
      items.filter((item) => item.dispatchState === "steering"),
    ];
  }, [queueItems]);
  const unreadSteers = steers.filter(({ id, text }) =>
    !messages.some(({ parts }) => parts.some((part) => part.id.startsWith(`steer-${id}-`) && part.text === text)));
  const serverBusy = activeId ? state.busySessions.has(activeId) : false;
  const busy = serverBusy || messages.some((m) => m.id.startsWith(LOCAL_UPLOAD_PREFIX));
  const paused = !busy && Boolean(openSession?.paused);
  const historyLoading = !!activeId && historyQuery.isPending;
  return {
    activeId, openSession, state, dispatch, historyQuery, historyLoading,
    allMessages, activeLeafId, messages, queueItems, queued, unreadSteers, serverBusy, busy, paused,
  };
}
