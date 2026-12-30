import { useCallback, useEffect, useLayoutEffect, useRef, useState, type Dispatch, type RefObject, type SetStateAction } from "react";
import type { ChatPart } from "@/api/api";
import type { FocusedMessage } from "@/components/chat/Transcript";
import type { Chat } from "@/hooks/useChat";
import { chatSearchRanges } from "@/utils/chat/chatSearch";
import type { TabOpenIntent } from "@/utils/tabPreview";

let openedSearchNonce: number | undefined;
let handedOffSearchNonce: number | undefined;

export function useChatSearch(
  { activeId, embedded, allMessages, activeLeafId, messages, busy, historyLoading }: Chat,
  { find, onClearSearch, threadRef, focusedMessage, searchedPart, contentLoading, question, selectBranch, openPlan, openSubagent }: {
    find?: readonly [number | null, Dispatch<SetStateAction<number | null>>];
    onClearSearch: () => void;
    threadRef: RefObject<HTMLElement | null>;
    focusedMessage: FocusedMessage | null;
    searchedPart: ChatPart | null | undefined;
    contentLoading: boolean;
    question: ChatPart | null;
    selectBranch: (leafId: string) => void;
    openPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
    openSubagent?: (spawnPartId: string, label: string | undefined, intent: TabOpenIntent) => void;
  },
) {
  const localFind = useState<number | null>(null);
  const [findRequest, setFindRequest] = find ?? localFind;
  const [branchReturn, setBranchReturn] = useState<{ sessionId: string; leafId: string } | null>(null);
  const closeFind = useCallback(() => {
    const anchor = threadRef.current?.querySelector<HTMLElement>("[data-search-target=true]");
    const top = anchor?.getBoundingClientRect().top;
    setFindRequest(null);
    setBranchReturn(null);
    requestAnimationFrame(() => {
      const scroll = threadRef.current;
      if (scroll && anchor?.isConnected && top !== undefined) scroll.scrollTop += anchor.getBoundingClientRect().top - top;
      const pane = scroll?.closest(".chat-pane");
      const target = pane?.querySelector<HTMLElement>("[data-search-target=true][data-part-id]") ?? pane?.querySelector<HTMLElement>("[data-search-target=true]");
      target?.focus({ preventScroll: true });
    });
  }, [threadRef, setFindRequest]);
  const findOpen = findRequest !== null;
  const unmounting = useRef(false);
  useLayoutEffect(() => {
    unmounting.current = false;
    return () => { unmounting.current = true; };
  }, []);
  useLayoutEffect(() => {
    if (!findOpen) return undefined;
    return () => { if (!unmounting.current || handedOffSearchNonce !== openedSearchNonce) onClearSearch(); };
  }, [findOpen, onClearSearch]);

  const forkedForNonce = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (!focusedMessage || !activeId || busy || forkedForNonce.current === focusedMessage.nonce) return;
    const { messageId } = focusedMessage;
    if (messages.some((message) => message.id === messageId)) {
      forkedForNonce.current = focusedMessage.nonce;
      return;
    }
    if (!allMessages.some((message) => message.id === messageId)) return;
    forkedForNonce.current = focusedMessage.nonce;
    if (focusedMessage.query && activeLeafId) {
      setBranchReturn((current) => current?.sessionId === activeId ? current : { sessionId: activeId, leafId: activeLeafId });
    }
    selectBranch(messageId);
  }, [focusedMessage, activeId, busy, messages, allMessages, activeLeafId, selectBranch]);

  useEffect(() => {
    if (contentLoading || historyLoading || !focusedMessage?.query || openedSearchNonce === focusedMessage.nonce) return;
    if (!messages.some((message) => message.id === focusedMessage.messageId)) return;
    openedSearchNonce = focusedMessage.nonce;
    const plan = searchedPart?.prompt?.kind === "plan" ? searchedPart : undefined;
    handedOffSearchNonce = (focusedMessage.spawnPartId ? openSubagent : plan && openPlan) ? focusedMessage.nonce : undefined;
    if (focusedMessage.spawnPartId) openSubagent?.(focusedMessage.spawnPartId, undefined, "preview");
    else if (plan) openPlan?.(plan.prompt?.plan ?? "", plan.id, "preview");
  }, [contentLoading, historyLoading, focusedMessage, searchedPart, messages, openSubagent, openPlan]);
  useLayoutEffect(() => {
    if (!focusedMessage?.query || !focusedMessage.partId) return undefined;
    const root = threadRef.current?.closest(".chat-pane")?.querySelector<HTMLElement>(`.chat-prompt-questions [data-part-id="${CSS.escape(focusedMessage.partId)}"]`);
    if (!root || !("highlights" in CSS) || typeof Highlight === "undefined") return undefined;
    const name = embedded ? "side-chat-search-prompt" : "chat-search-prompt";
    const highlight = new Highlight(...chatSearchRanges(root, focusedMessage.query));
    CSS.highlights.set(name, highlight);
    root.scrollIntoView({ block: "nearest" });
    return () => { if (CSS.highlights.get(name) === highlight) CSS.highlights.delete(name); };
  }, [threadRef, focusedMessage, question, embedded]);

  return {
    findRequest, openFind: () => setFindRequest(Date.now()), closeFind,
    returnToBranch: branchReturn?.sessionId === activeId && !busy
      ? () => {
        selectBranch(branchReturn.leafId);
        setBranchReturn(null);
      }
      : undefined,
  };
}
