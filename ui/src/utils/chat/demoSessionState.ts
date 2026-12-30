const READ_SESSIONS_KEY = "orx:demo-read-sessions";

export function loadReadDemoSessions(): Set<string> {
  try {
    const value: unknown = JSON.parse(sessionStorage.getItem(READ_SESSIONS_KEY) ?? "[]");
    return new Set(Array.isArray(value) ? value.filter((id: unknown): id is string => typeof id === "string") : []);
  } catch {
    return new Set();
  }
}

export function markDemoSessionRead(sessionId: string): void {
  try {
    const read = loadReadDemoSessions();
    read.add(sessionId);
    sessionStorage.setItem(READ_SESSIONS_KEY, JSON.stringify([...read]));
  } catch {
  }
}

export function clearReadDemoSessions(): void {
  try {
    sessionStorage.removeItem(READ_SESSIONS_KEY);
  } catch {
  }
}
