import { useCallback, useSyncExternalStore } from "react";
import { useWorkspace } from "./useWorkspace";

export function useDeletedChatIds(): ReadonlySet<string> {
  const { deletedSessionIds, events } = useWorkspace();
  const subscribe = useCallback((onChange: () => void) => events.listen({ "chat.session.deleted": onChange }), [events]);
  useSyncExternalStore(subscribe, () => deletedSessionIds.size);
  return deletedSessionIds;
}
