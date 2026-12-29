import type { ChatSession } from "@/api/api";

export type DelegateStatus = "running" | "asking" | "approval" | "finished" | "failed" | "stopped";

export type DelegateRow = { session: ChatSession; status: DelegateStatus };

export function delegateStatus(session: ChatSession, sessions: ChatSession[]): DelegateStatus {
  if (session.delegate?.asking === "question" || session.delegate?.asking === "env") return "asking";
  if (session.delegate?.asking) return "approval";
  if (session.busy || delegatesOf(sessions, session.id).some((child) => delegateStatus(child, sessions) === "running")) {
    return "running";
  }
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

export function delegatesOf(sessions: ChatSession[], parentId: string): ChatSession[] {
  return sessions
    .filter((session) => session.delegate?.parentId === parentId)
    .sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id));
}

export function parentChatId(session: ChatSession | undefined) {
  if (!session || session.swarmId) return undefined;
  return session.delegate?.parentId ?? session.sideParentSessionId;
}

export function parentChat(sessions: ChatSession[], session: ChatSession | undefined): ChatSession | undefined {
  const parentId = parentChatId(session);
  return parentId ? sessions.find((row) => row.id === parentId) : undefined;
}

export function mainChatId(sessions: ChatSession[], sessionId: string): string | undefined {
  const session = sessions.find((row) => row.id === sessionId);
  const parent = parentChat(sessions, session);
  return parent ? mainChatId(sessions, parent.id) : session?.id;
}

export function delegateModelLabel(session: ChatSession, modelName: (session: ChatSession) => string | null): string {
  return modelName(session) ?? (session.model?.split("/").pop() ?? "").replace(/-free$/, "");
}
