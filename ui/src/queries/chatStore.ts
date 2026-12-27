import type { WorkspaceQueries } from "../workspace";
import type { WorkspaceClient } from "./client";
import { useCallback, useMemo } from "react";
import { useQuery } from "@tanstack/react-query";

import { markLiveUpdate } from "./live";
import { reducer, type Action, type ChatState } from "./chatState";

type Snapshot = Awaited<ReturnType<import("../api").Api["getChatMessages"]>>;
type BranchWindow = Pick<Snapshot, "messages" | "activeLeafId" | "hasEarlier" | "branchOnly">;
export type ChatHistory = Snapshot & { windowLeaf?: string; previousBranch?: BranchWindow };

export function createChatStore(
  client: WorkspaceClient,
  queries: WorkspaceQueries,
) {
  const { queryClient, workspaceScope, isCurrentScope, deletedSessionIds } =
    client;
  const { getChatMessagesQuery, getFullChatMessagesQuery, listChatSessionsQuery } = queries;

  let writeTail: Promise<unknown> = Promise.resolve();
  function reserve() {
    let fill!: (write: (() => Promise<unknown>) | null) => void;
    const slot = new Promise<(() => Promise<unknown>) | null>((resolve) => { fill = resolve; });
    const result = writeTail.catch(() => {}).then(() => slot).then((write) => {
      if (!write) return;
      if (!isCurrentScope(workspaceScope())) throw new DOMException("Workspace changed", "AbortError");
      return write();
    });
    writeTail = result.catch(() => {});
    return {
      run<T>(write: () => Promise<T>) {
        fill(write);
        return result as Promise<T>;
      },
      release: () => fill(null),
    };
  }

  const serialize = <T>(write: () => Promise<T>) => reserve().run(write);

  function dispatchChat(projectId: string, action: Action, existingOnly = false) {
    if (action.type === "busy") {
      markLiveUpdate(queryClient, listChatSessionsQuery(projectId).queryKey, action.sessionId);
      queryClient.setQueryData(listChatSessionsQuery(projectId).queryKey, (rows) => rows?.map((row) => row.id === action.sessionId ? { ...row, busy: action.busy } : row));
      return;
    }
    const options = getChatMessagesQuery(action.sessionId);
    if (deletedSessionIds.has(action.sessionId)) return;
    if (existingOnly && action.type === "activeLeaf") {
      const state = queryClient.getQueryState(options.queryKey);
      if (state?.status === "success" && state.data?.activeLeafId === action.leafId && !state.data.needsBranch) {
        const full = queryClient.getQueryData(getFullChatMessagesQuery(action.sessionId).queryKey);
        if (!full || full.activeLeafId === action.leafId) return;
      }
    }
    markLiveUpdate(queryClient, options.queryKey, action.type === "upsertMessage" ? `message:${action.message.id}` : action.type === "setQueued" ? "queued" : action.type === "activeLeaf" ? "branch" : "local");
    applyChatAction(options.queryKey, action, existingOnly);
    if (existingOnly) applyChatAction(getFullChatMessagesQuery(action.sessionId).queryKey, action, true);
  }

  function applyChatAction(
    key: ReturnType<typeof getChatMessagesQuery>["queryKey"],
    action: Exclude<Action, { type: "busy" }>,
    existingOnly: boolean,
  ) {
    const previous = queryClient.getQueryData(key);
    if (existingOnly && !previous) return;
    const state: ChatState = {
      messagesBySession: previous ? { [action.sessionId]: previous.messages } : {},
      queuedBySession: previous ? { [action.sessionId]: previous.queued } : {},
      activeLeafBySession: previous ? { [action.sessionId]: previous.activeLeafId } : {},
      busySessions: new Set(),
    };
    const next = reducer(state, action);
    const snapshot: ChatHistory = {
      hasEarlier: previous?.hasEarlier ?? false,
      branchOnly: previous?.branchOnly ?? false,
      needsBranch: previous?.needsBranch ?? false,
      pageBefore: null,
      messages: next.messagesBySession[action.sessionId] ?? [],
      queued: next.queuedBySession[action.sessionId] ?? [],
      activeLeafId: next.activeLeafBySession[action.sessionId] ?? null,
    };
    const query = queryClient.getQueryCache().find({ queryKey: key, exact: true });
    const invalidated = query?.state.isInvalidated;
    if (existingOnly && action.type === "activeLeaf" && action.leafId && previous?.windowLeaf &&
        query?.state.fetchStatus === "idle" && query.state.status === "success" && !invalidated) {
      const { messages, activeLeafId, hasEarlier, branchOnly, previousBranch, windowLeaf } = previous;
      if (previousBranch?.activeLeafId === action.leafId) {
        Object.assign(snapshot, previousBranch, { needsBranch: false, windowLeaf: action.leafId });
      }
      if (windowLeaf === action.leafId) {
        snapshot.windowLeaf = windowLeaf;
        snapshot.previousBranch = previousBranch;
      } else if (activeLeafId === windowLeaf) {
        snapshot.previousBranch = { messages, activeLeafId, hasEarlier, branchOnly };
      }
    }
    queryClient.setQueryData(key, snapshot);
    if (invalidated) query.invalidate();
  }

  function useChatState(projectId: string, activeId: string | null) {
    const enabled = Boolean(activeId) && !deletedSessionIds.has(activeId ?? "");
    const history = useQuery({ ...getChatMessagesQuery(activeId ?? ""), enabled, subscribed: enabled });
    const sessions = useQuery(listChatSessionsQuery(projectId));
    const busySessions = useMemo(() => new Set(sessions.data?.filter((session) => session.busy).map((session) => session.id)), [sessions.data]);
    const state = useMemo<ChatState>(() => ({
      messagesBySession: activeId && history.data ? { [activeId]: history.data.messages } : {},
      queuedBySession: activeId && history.data ? { [activeId]: history.data.queued } : {},
      activeLeafBySession: activeId && history.data ? { [activeId]: history.data.activeLeafId } : {},
      busySessions,
    }), [activeId, history.data, busySessions]);
    const generation = workspaceScope()[1];
    const dispatch = useCallback((action: Action) => {
      if (isCurrentScope(["workspace", generation])) dispatchChat(projectId, action);
    }, [projectId, generation]);
    return [state, dispatch, history] as const;
  }

  return {
    reserve,
    serialize,
    dispatchChat,
    useChatState,
  };
}
