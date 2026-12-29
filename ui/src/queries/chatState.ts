import type { ChatMessage, ChatPart, QueuedMessage } from "../api";
import type { ChatEvent } from "../events";

export interface ChatState {
  messagesBySession: Record<string, ChatMessage[]>;
  busySessions: Set<string>;
  queuedBySession: Record<string, QueuedMessage[]>;
  activeLeafBySession: Record<string, string | null>;
}

export type Action =
  | { type: "activeLeaf"; sessionId: string; leafId: string | null }
  | { type: "localError"; sessionId: string; text: string }
  | { type: "localShell"; sessionId: string; id: string; command: string; error?: string }
  | { type: "upsertMessage"; sessionId: string; message: ChatMessage; onlyIfMissing?: boolean }
  | {
    type: "optimisticUser";
    id?: string;
    sessionId: string;
    text: string;
    attachments: { url: string; mediaType: string; name?: string }[];
    annotations: { text: string }[];
    uploadIds?: number[];
  }
  | { type: "submitLocal" | "confirmLocal" | "removeLocal"; sessionId: string; messageId: string }
  | { type: "busy"; sessionId: string; busy: boolean }
  | { type: "setQueued"; sessionId: string; items: QueuedMessage[] };

export const LOCAL_PREFIX = "local-";
export const LOCAL_UPLOAD_PREFIX = "local-upload-";
export const LOCAL_ERROR_PART_ID = "local-error";
export const SHELL_TOOL = "bash";

export const outlastsNewMessage = ({ id, submitted }: ChatMessage) =>
  !id.startsWith(LOCAL_PREFIX) || (id.startsWith(LOCAL_UPLOAD_PREFIX) && !submitted);

export function inputSummaryChanged(event: ChatEvent, promptStates: Map<string, string>): boolean {
  if (event.type === "session" || event.type === "sessionDeleted" || event.type === "branch") return true;
  if (event.type !== "message") return false;
  const key = JSON.stringify(event.message.parts.filter((part) => part.type === "prompt")
    .map((part) => [part.id, part.prompt?.resolved]));
  const previous = promptStates.get(event.message.id) ?? "[]";
  if (key === "[]") promptStates.delete(event.message.id);
  else promptStates.set(event.message.id, key);
  return key !== previous;
}

export function optimisticUserMessage(
  sent: Pick<Extract<Action, { type: "optimisticUser" }>, "id" | "text" | "attachments" | "annotations" | "uploadIds">,
  parentId: string | null,
): ChatMessage {
  const parts: ChatPart[] = sent.text
    ? [{ id: "p0", type: "text", text: sent.text }]
    : [];
  sent.attachments.forEach((a, i) =>
    parts.push({ id: `img${i}`, type: "image", text: a.url, name: a.name, mediaType: a.mediaType }),
  );
  sent.annotations.forEach((annotation, i) =>
    parts.push({
      id: `annotation${i}`,
      type: "annotation",
      text: annotation.text,
    }),
  );
  return {
    id: sent.id ?? `${LOCAL_PREFIX}${Date.now()}`,
    role: "user",
    parts,
    createdAt: Date.now(),
    parentId,
    uploadIds: sent.uploadIds?.length ? sent.uploadIds : undefined,
  };
}

function upsertMessage(list: ChatMessage[], message: ChatMessage): ChatMessage[] {
  const i = list.findIndex((m) => m.id === message.id);
  if (i >= 0) {
    const next = list.slice();
    next[i] = message;
    return next;
  }
  if (message.role !== "user") return [...list, message];
  return [...list.filter(outlastsNewMessage), message];
}

function descendsFrom(list: ChatMessage[], leaf: string | null, ancestorId: string): boolean {
  const parents = new Map(list.map((m) => [m.id, m.parentId ?? null]));
  const seen = new Set<string>();
  for (let id = leaf; id !== null && !seen.has(id); id = parents.get(id) ?? null) {
    if (id === ancestorId) return true;
    seen.add(id);
  }
  return false;
}

export function reducer(state: ChatState, action: Exclude<Action, { type: "busy" }>): ChatState {
  switch (action.type) {
    case "upsertMessage": {
      const list = state.messagesBySession[action.sessionId] ?? [];
      const known = list.some((m) => m.id === action.message.id);
      if (known && action.onlyIfMissing) return state;
      const leaf = state.activeLeafBySession[action.sessionId] ?? null;
      const replacesOptimistic =
        action.message.role === "user" && leaf?.startsWith(LOCAL_PREFIX);
      const extendsBranch = action.message.parentId != null && action.message.parentId === leaf;
      const leafBelow = !known && descendsFrom(list, leaf, action.message.id);
      return {
        ...state,
        messagesBySession: {
          ...state.messagesBySession,
          [action.sessionId]: upsertMessage(list, action.message),
        },
        activeLeafBySession:
          (known && !replacesOptimistic && !extendsBranch) || leafBelow
            ? state.activeLeafBySession
            : { ...state.activeLeafBySession, [action.sessionId]: action.message.id },
      };
    }
    case "localError": {
      const list = state.messagesBySession[action.sessionId] ?? [];
      const msg: ChatMessage = {
        id: `${LOCAL_PREFIX}senderr-${Date.now()}`,
        role: "assistant",
        parts: [
          { id: LOCAL_ERROR_PART_ID, type: "tool", tool: "error", state: { status: "error", error: action.text } },
        ],
        createdAt: Date.now(),
        parentId: state.activeLeafBySession[action.sessionId] ?? null,
      };
      return {
        ...state,
        messagesBySession: { ...state.messagesBySession, [action.sessionId]: [...list, msg] },
        activeLeafBySession: { ...state.activeLeafBySession, [action.sessionId]: msg.id },
      };
    }
    case "localShell": {
      const list = state.messagesBySession[action.sessionId] ?? [];
      const known = list.find((m) => m.id === action.id);
      const msg: ChatMessage = {
        id: action.id,
        role: "user",
        parts: [
          {
            id: "p0",
            type: "tool",
            tool: SHELL_TOOL,
            state: {
              status: action.error === undefined ? "running" : "error",
              input: { command: action.command },
              error: action.error,
            },
          },
        ],
        createdAt: known?.createdAt ?? Date.now(),
        parentId: known ? known.parentId : state.activeLeafBySession[action.sessionId] ?? null,
      };
      return {
        ...state,
        messagesBySession: {
          ...state.messagesBySession,
          [action.sessionId]: known ? upsertMessage(list, msg) : [...list, msg],
        },
        activeLeafBySession: known
          ? state.activeLeafBySession
          : { ...state.activeLeafBySession, [action.sessionId]: msg.id },
      };
    }
    case "activeLeaf":
      return {
        ...state,
        activeLeafBySession: {
          ...state.activeLeafBySession,
          [action.sessionId]: action.leafId,
        },
      };
    case "optimisticUser": {
      const list = state.messagesBySession[action.sessionId] ?? [];
      const msg = optimisticUserMessage(action, state.activeLeafBySession[action.sessionId] ?? null);
      return {
        ...state,
        messagesBySession: { ...state.messagesBySession, [action.sessionId]: [...list, msg] },
        activeLeafBySession: msg.id.startsWith(LOCAL_UPLOAD_PREFIX)
          ? state.activeLeafBySession
          : { ...state.activeLeafBySession, [action.sessionId]: msg.id },
      };
    }
    case "submitLocal":
    case "confirmLocal":
    case "removeLocal": {
      const list = state.messagesBySession[action.sessionId] ?? [];
      const local = list.find((m) => m.id === action.messageId);
      if (!local) return state;
      if (action.type !== "removeLocal") {
        const completedAt = action.type === "confirmLocal" ? Date.now() : undefined;
        const next = list.map((message) => message === local ? { ...message, submitted: true, completedAt } : message);
        return { ...state, messagesBySession: { ...state.messagesBySession, [action.sessionId]: next } };
      }
      const next = list.filter((m) => m.id !== action.messageId);
      const leaf = state.activeLeafBySession[action.sessionId] ?? null;
      return {
        ...state,
        messagesBySession: { ...state.messagesBySession, [action.sessionId]: next },
        activeLeafBySession: leaf === action.messageId
          ? { ...state.activeLeafBySession, [action.sessionId]: local.parentId ?? null }
          : state.activeLeafBySession,
      };
    }
    case "setQueued": {
      return {
        ...state,
        queuedBySession: { ...state.queuedBySession, [action.sessionId]: action.items },
      };
    }
    default:
      return action satisfies never;
  }
}
