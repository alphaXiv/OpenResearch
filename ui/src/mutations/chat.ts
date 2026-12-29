import type { AgentSelection, Api, ChatSession, ChatSessionPatch, HarnessId, NativeChat, TurnOptions } from "@/api/api";
import type { RespondReq } from "@/api/api.gen";
import { mutations } from "./client";
import type { Workspace } from "@/hooks/useWorkspace";
import { type PendingWrite, pendingWrites, putSidebarRow, shiftCounts, editSidebarLists, findSidebarRow, saveChatSession } from "@/queries/chat";

type ChatTurn = ReturnType<Workspace["chat"]["reserve"]>;
const heldTurns = new Map<string, ChatTurn[]>();

/**
 * Takes a write's place among the chat's writes and sends when it is made, from `optimistic`. The library runs one
 * definition's calls for a key one after another, so joining `chat.serialize` from `mutate` would let a send made
 * while an earlier write was pending go first.
 */
function holdChatTurn(id: string, ws: Workspace, sessionId: string, onRestore: (restore: () => void) => void) {
  const key = `${id}\0${ws.identity}\0${sessionId}`;
  const turn = ws.chat.reserve();
  heldTurns.set(key, [...heldTurns.get(key) ?? [], turn]);
  onRestore(() => {
    const rest = heldTurns.get(key)?.filter((held) => held !== turn) ?? [];
    if (rest.length) heldTurns.set(key, rest);
    else heldTurns.delete(key);
    turn.release();
  });
}

function inChatTurn<T>(id: string, ws: Workspace, sessionId: string, write: () => Promise<T>) {
  const key = `${id}\0${ws.identity}\0${sessionId}`;
  const [turn, ...rest] = heldTurns.get(key) ?? [];
  if (rest.length) heldTurns.set(key, rest);
  else heldTurns.delete(key);
  return turn.run(write);
}

export const mutPatchChatSession = mutations.define({
  id: "chat/session",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, changes: ChatSessionPatch | "stop-and-archive") =>
    inChatTurn("chat/session", ws, session.id, () =>
      changes === "stop-and-archive" ? ws.api.stopAndArchiveChat(session.id) : ws.api.patchChatSession(session.id, changes)),
  optimistic({ helpers, args: [ws, session, changes], onSuccess, onRestore }) {
    holdChatTurn("chat/session", ws, session.id, onRestore);
    const cache = helpers(ws.queryClient);
    const options = ws.queries.listChatSessionsQuery(session.projectId);
    const { agent: _agent, notifyParent, ...fields }: ChatSessionPatch = changes === "stop-and-archive" ? { archived: true } : changes;
    const shown: Partial<ChatSession> = notifyParent === false ? { ...fields, delegate: null } : fields;
    const update = (row: ChatSession) => ({ ...row, ...shown });
    cache.updateExisting(ws.queries.getChatSessionQuery(session.projectId, session.id), (row) => row && update(row));
    cache.arrayUpdate(options, { filter: (row) => row.id === session.id, update });

    const family = ws.queries.listSidebarChatSessionsQuery("all").queryKey.slice(0, -1);
    const known = findSidebarRow(ws.queryClient, family, session.id);
    const movedTo = known && known.archived !== shown.archived ? shown.archived : undefined;
    const write: PendingWrite = { fields: shown, moving: movedTo !== undefined };
    const pending = pendingWrites.get(ws.identity) ?? new Map<string, PendingWrite[]>();
    pendingWrites.set(ws.identity, pending.set(session.id, [...pending.get(session.id) ?? [], write]));
    const settle = () => {
      const rest = pending.get(session.id)?.filter((other) => other !== write) ?? [];
      if (rest.length) pending.set(session.id, rest);
      else pending.delete(session.id);
    };
    if (known) {
      editSidebarLists(ws.queryClient, family, (data, filter) => {
        const placed = putSidebarRow(data, filter, session.id, { ...known, ...shown });
        return movedTo === undefined ? placed : shiftCounts(placed, filter, movedTo);
      });
      onRestore(() => {
        const unshown = write.moving;
        editSidebarLists(ws.queryClient, family, (data, filter) => {
          const placed = putSidebarRow(data, filter, session.id, known);
          return unshown ? shiftCounts(placed, filter, known.archived) : placed;
        });
        void ws.queryClient.invalidateQueries({ queryKey: family });
      });
    }
    onRestore(settle);

    onSuccess((saved) => {
      settle();
      saveChatSession(ws, saved);
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "update a chat",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteChatSession = mutations.define({
  id: "chat/session/delete",
  mutate: async (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">) => {
    await ws.api.deleteChatSession(session.id);
    if (!ws.deletedSessionIds.has(session.id)) ws.events.emit("chat.session.deleted", { sessionId: session.id });
  },
  optimistic({ helpers, args: [ws, session], onRestore }) {
    const cache = helpers(ws.queryClient);
    cache.arrayRemove(ws.queries.listChatSessionsQuery(session.projectId), (row) => row.id === session.id);
    const family = ws.queries.listSidebarChatSessionsQuery("all").queryKey.slice(0, -1);
    const known = findSidebarRow(ws.queryClient, family, session.id);
    editSidebarLists(ws.queryClient, family, (data, filter) => putSidebarRow(data, filter, session.id, null));
    onRestore(() => {
      if (known) editSidebarLists(ws.queryClient, family, (data, filter) => putSidebarRow(data, filter, session.id, known));
      void ws.queryClient.invalidateQueries({ queryKey: family });
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "delete the chat",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCreateChatSession = mutations.define({
  id: "chat/session/create",
  mutate: (ws: Workspace, projectId: string, harness: HarnessId, options: NonNullable<Parameters<Api["createChatSession"]>[2]>) =>
    ws.api.createChatSession(projectId, harness, options),
  optimistic: () => {},
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "start the chat",
  describeResult: null,
});

export const mutOpenSideChat = mutations.define({
  id: "chat/session/side",
  mutate: (ws: Workspace, parentSessionId: string, agent: AgentSelection) => ws.api.openSideChat(parentSessionId, agent),
  optimistic: () => {},
  key: ({ args: [ws, parentSessionId] }) => [ws.identity, parentSessionId],
  describe: "open a side chat",
  describeResult: null,
});

export const mutImportNativeChat = mutations.define({
  id: "chat/session/import",
  mutate: (ws: Workspace, projectId: string, chat: NativeChat) => ws.api.importNativeChat(projectId, chat),
  optimistic({ helpers, args: [ws, , chat] }) {
    helpers(ws.queryClient).arrayRemove(ws.queries.listNativeChatsQuery(), (row) => row.harness === chat.harness && row.nativeId === chat.nativeId);
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "import the chat",
  describeResult: null,
});

function withNativeValue(configuration: unknown, optionId: string, value: string): unknown {
  if (typeof configuration !== "object" || configuration === null) return configuration;
  const config: Record<string, unknown> = { ...configuration };
  if (Array.isArray(config.configOptions)) {
    config.configOptions = config.configOptions.map((option: unknown) =>
      typeof option === "object" && option !== null && "id" in option && option.id === optionId ? { ...option, currentValue: value } : option);
    return config;
  }
  const [section, field] = optionId === "model" ? ["models", "currentModelId"] : ["modes", "currentModeId"];
  const current = config[section];
  if (typeof current === "object" && current !== null) config[section] = { ...current, [field]: value };
  return config;
}

export const mutSetChatConfiguration = mutations.define({
  id: "chat/session/configuration",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, optionId: string, value: string) =>
    inChatTurn("chat/session/configuration", ws, session.id, () => ws.api.setChatConfiguration(session.id, optionId, value)),
  optimistic({ helpers, args: [ws, session, optionId, value], onSuccess, onRestore }) {
    holdChatTurn("chat/session/configuration", ws, session.id, onRestore);
    const options = ws.queries.listChatSessionsQuery(session.projectId);
    const cache = helpers(ws.queryClient);
    const update = (row: ChatSession) => ({ ...row, nativeConfiguration: withNativeValue(row.nativeConfiguration, optionId, value) });
    cache.updateExisting(ws.queries.getChatSessionQuery(session.projectId, session.id), (row) => row && update(row));
    cache.arrayUpdate(options, { filter: (row) => row.id === session.id, update });
    onSuccess((saved) => {
      saveChatSession(ws, saved);
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "change the agent's setting",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCompactChatSession = mutations.define({
  id: "chat/session/compact",
  mutate: (ws: Workspace, sessionId: string) => ws.api.compactChatSession(sessionId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "compact the chat",
  describeResult: null,
});

export const mutRunShellCommand = mutations.define({
  id: "chat/shell",
  mutate: (ws: Workspace, sessionId: string, command: string) => ws.api.runShellCommand(sessionId, command),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "run the command",
  describeResult: null,
});

export const mutInterruptChat = mutations.define({
  id: "chat/interrupt",
  mutate: (ws: Workspace, sessionId: string) => ws.api.interruptChat(sessionId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "stop the turn",
  describeResult: null,
});

export const mutStopResearch = mutations.define({
  id: "chat/research/stop",
  mutate: (ws: Workspace, sessionId: string) => ws.api.stopResearch(sessionId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "stop researching",
  describeResult: null,
});

export const mutStopBackgroundTask = mutations.define({
  id: "chat/background/stop",
  mutate: (ws: Workspace, sessionId: string, taskId: string) => ws.api.stopBackgroundTask(sessionId, taskId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId, taskId] }) => [ws.identity, sessionId, taskId],
  describe: "stop the background task",
  describeResult: null,
});

export const mutSetChatLimitTimer = mutations.define({
  id: "chat/limit-timer",
  mutate: (ws: Workspace, sessionId: string, stopped: boolean) => ws.api.setChatLimitTimer(sessionId, stopped),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "change the usage reset timer",
  describeResult: null,
});

export const mutRecoverChatTurn = mutations.define({
  id: "chat/turn/recover",
  mutate: (ws: Workspace, sessionId: string, turnId: string, action: "retry" | "continue", options: TurnOptions) =>
    ws.api.recoverChatTurn(sessionId, turnId, action, options),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "recover the turn",
  describeResult: null,
});

export const mutResumeChat = mutations.define({
  id: "chat/resume",
  mutate: (ws: Workspace, sessionId: string, options: TurnOptions) =>
    ws.api.resumeChat(sessionId, options),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "resume the chat",
  describeResult: null,
});

export const mutForkChatTurn = mutations.define({
  id: "chat/turn/fork",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, messageId: string, text: string) =>
    inChatTurn("chat/turn/fork", ws, session.id, () => ws.api.forkChatTurn(session.id, messageId, text)),
  optimistic({ helpers, args: [ws, session], onRestore }) {
    holdChatTurn("chat/turn/fork", ws, session.id, onRestore);
    const cache = helpers(ws.queryClient);
    cache.updateExisting(ws.queries.getChatSessionQuery(session.projectId, session.id), (row) => row && { ...row, busy: true });
    cache.arrayUpdate(ws.queries.listChatSessionsQuery(session.projectId), {
      filter: (row) => row.id === session.id,
      update: (row) => ({ ...row, busy: true }),
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "re-send the message",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSelectChatBranch = mutations.define({
  id: "chat/branch",
  mutate: (ws: Workspace, sessionId: string, leafId: string) =>
    inChatTurn("chat/branch", ws, sessionId, () => ws.api.selectChatBranch(sessionId, leafId)),
  optimistic({ helpers, args: [ws, sessionId, leafId], onRestore }) {
    holdChatTurn("chat/branch", ws, sessionId, onRestore);
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({ ...snapshot, activeLeafId: leafId }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "switch fork",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCancelQueuedMessage = mutations.define({
  id: "chat/queue/cancel",
  mutate: (ws: Workspace, sessionId: string, itemId: string) => ws.api.cancelQueuedMessage(sessionId, itemId),
  optimistic({ helpers, args: [ws, sessionId, itemId] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({
      ...snapshot,
      queued: snapshot.queued.filter((item) => item.id !== itemId),
    }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "remove the queued message",
  describeResult: null,
});

export const mutRetryQueuedMessage = mutations.define({
  id: "chat/queue/retry",
  mutate: (ws: Workspace, sessionId: string, itemId: string) => ws.api.retryQueuedMessage(sessionId, itemId),
  optimistic({ helpers, args: [ws, sessionId, itemId] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({
      ...snapshot,
      queued: snapshot.queued.map((item) => item.id === itemId ? { ...item, dispatchState: "queued" as const, error: null, nextRetryAt: null } : item),
    }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "retry the queued message",
  describeResult: null,
});

export const mutEditQueuedMessage = mutations.define({
  id: "chat/queue/edit",
  mutate: (ws: Workspace, sessionId: string, itemId: string, text: string) => ws.api.editQueuedMessage(sessionId, itemId, text),
  optimistic({ helpers, args: [ws, sessionId, itemId, text] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({
      ...snapshot,
      queued: snapshot.queued.map((item) => item.id === itemId ? { ...item, text } : item),
    }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "edit the queued message",
  describeResult: null,
});

export const mutSteerQueuedMessage = mutations.define({
  id: "chat/queue/steer",
  mutate: (ws: Workspace, sessionId: string, itemId: string, _steerLive: boolean) => ws.api.steerQueuedMessage(sessionId, itemId),
  optimistic({ helpers, args: [ws, sessionId, itemId, steerLive] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => {
      const target = snapshot.queued.find((item) => item.id === itemId);
      if (!target) return snapshot;
      const remaining = snapshot.queued.filter((item) => item.id !== itemId);
      return {
        ...snapshot,
        queued: steerLive
          ? [...remaining, { ...target, dispatchState: "steering" as const, canSteer: false }]
          : remaining,
      };
    });
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "send the queued message now",
  describeResult: null,
});

export const mutRespondChat = mutations.define({
  id: "chat/respond",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, answer: RespondReq) =>
    inChatTurn("chat/respond", ws, session.id, () => ws.api.respondChat(session.id, answer)),
  optimistic({ helpers, args: [ws, session], onRestore }) {
    holdChatTurn("chat/respond", ws, session.id, onRestore);
    const cache = helpers(ws.queryClient);
    cache.updateExisting(ws.queries.getChatSessionQuery(session.projectId, session.id), (row) => row && { ...row, busy: true });
    cache.arrayUpdate(ws.queries.listChatSessionsQuery(session.projectId), {
      filter: (row) => row.id === session.id,
      update: (row) => ({ ...row, busy: true }),
    });
    cache.refetchOnSettled(ws.queries.getChatMessagesQuery(session.id));
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "send the answer",
  describeResult: null,
});
