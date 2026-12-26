import type { ChatSession } from "./api";

export type DelegateStatus = "running" | "asking" | "approval" | "finished" | "failed" | "stopped";

export type DelegateRow = { session: ChatSession; status: DelegateStatus };

type SessionIndex = {
  byId: Map<string, ChatSession>;
  delegates: Map<string, ChatSession[]>;
  mainIds: Map<string, string>;
  statuses: Map<ChatSession, DelegateStatus>;
};

const EMPTY: readonly ChatSession[] = [];
const indexes = new WeakMap<readonly ChatSession[], SessionIndex>();

function sessionIndex(sessions: readonly ChatSession[]): SessionIndex {
  const known = indexes.get(sessions);
  if (known) return known;
  const index: SessionIndex = { byId: new Map(), delegates: new Map(), mainIds: new Map(), statuses: new Map() };
  for (const session of sessions) {
    if (!index.byId.has(session.id)) index.byId.set(session.id, session);
    const parentId = session.delegate?.parentId;
    if (!parentId) continue;
    const siblings = index.delegates.get(parentId);
    if (siblings) siblings.push(session);
    else index.delegates.set(parentId, [session]);
  }
  for (const siblings of index.delegates.values()) siblings.sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id));
  indexes.set(sessions, index);
  return index;
}

export function delegateStatus(session: ChatSession, sessions: readonly ChatSession[]): DelegateStatus {
  const { statuses } = sessionIndex(sessions);
  let status = statuses.get(session);
  if (status) return status;
  status = ownStatus(session);
  statuses.set(session, status);
  if (status !== "asking" && status !== "approval" && delegatesOf(sessions, session.id).some((child) => delegateStatus(child, sessions) === "running")) {
    status = "running";
    statuses.set(session, status);
  }
  return status;
}

function ownStatus(session: ChatSession): DelegateStatus {
  if (session.delegate?.asking === "question" || session.delegate?.asking === "env") return "asking";
  if (session.delegate?.asking) return "approval";
  if (session.busy) return "running";
  switch (session.delegate?.state) {
    case "completed":
      return "finished";
    case "failed":
      return "failed";
    case "interrupted":
      return "stopped";
    default:
      return "running";
  }
}

export function delegatesOf(sessions: readonly ChatSession[], parentId: string): readonly ChatSession[] {
  return sessionIndex(sessions).delegates.get(parentId) ?? EMPTY;
}

export function parentChat(sessions: readonly ChatSession[], session: ChatSession | undefined): ChatSession | undefined {
  if (!session || session.swarmId) return undefined;
  const parentId = session.delegate?.parentId ?? session.sideParentSessionId;
  return parentId ? sessionIndex(sessions).byId.get(parentId) : undefined;
}

export function mainChatId(sessions: readonly ChatSession[], sessionId: string): string | undefined {
  const { byId, mainIds } = sessionIndex(sessions);
  const path: string[] = [];
  let session = byId.get(sessionId);
  while (session && !mainIds.has(session.id)) {
    const loop = path.indexOf(session.id);
    if (loop >= 0) {
      for (const id of path.slice(loop)) mainIds.set(id, id);
      break;
    }
    path.push(session.id);
    const parent = parentChat(sessions, session);
    if (!parent) mainIds.set(session.id, session.id);
    else session = parent;
  }
  const mainId = session && mainIds.get(session.id);
  if (mainId) for (const id of path) if (!mainIds.has(id)) mainIds.set(id, mainId);
  return mainIds.get(sessionId);
}

export function delegateModelLabel(session: ChatSession, modelName: (session: ChatSession) => string | null): string {
  return modelName(session) ?? (session.model?.split("/").pop() ?? "").replace(/-free$/, "");
}
