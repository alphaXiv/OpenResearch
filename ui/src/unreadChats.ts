/** The chats of one machine whose turn ended while the user was not looking at them. */
export function createUnreadChats() {
  let unread: ReadonlySet<string> = new Set();
  let viewing: string | null = null;
  const listeners = new Set<() => void>();

  const update = (next: ReadonlySet<string>) => {
    unread = next;
    listeners.forEach((listener) => listener());
  };
  const without = (id: string) => {
    if (!unread.has(id)) return;
    const next = new Set(unread);
    next.delete(id);
    update(next);
  };

  return {
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    get: () => unread,
    /** A turn of the chat ended. */
    finished(id: string) {
      if (id !== viewing) update(new Set(unread).add(id));
    },
    /** Marks chats unread that the user has not opened yet, such as the demo's. */
    mark(ids: string[]) {
      if (ids.some((id) => !unread.has(id))) update(new Set([...unread, ...ids]));
    },
    /** The chat on screen, or null once none is; it reads as seen. */
    view(id: string | null) {
      viewing = id;
      if (id) without(id);
    },
    forget: without,
  };
}
