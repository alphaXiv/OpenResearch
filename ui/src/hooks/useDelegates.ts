import { useMemo, useRef } from "react";
import type { ChatSession } from "@/api/api";
import { delegateStatus, delegatesOf, type DelegateRow } from "@/utils/chat/delegates";

const EMPTY_DELEGATES: DelegateRow[] = [];

export function useDelegates(sessions: ChatSession[], activeId: string | null) {
  const delegatesRef = useRef<DelegateRow[]>(EMPTY_DELEGATES);
  return useMemo(() => {
    const next = activeId
      ? delegatesOf(sessions, activeId).map((session) => ({ session, status: delegateStatus(session, sessions) }))
      : EMPTY_DELEGATES;
    const previous = delegatesRef.current;
    const changed = next.length !== previous.length
      || next.some((row, index) => row.session !== previous[index].session || row.status !== previous[index].status);
    if (changed) delegatesRef.current = next;
    return delegatesRef.current;
  }, [sessions, activeId]);
}
