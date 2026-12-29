import {
  useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState,
  type Dispatch, type RefObject, type SetStateAction,
} from "react";
import type { ChatPart } from "@/api/api";
import type { FocusedMessage } from "@/components/chat/Transcript";
import { findPartById } from "@/utils/chat/chatRendering";
import { chatSearchRanges } from "@/utils/chat/chatSearch";
import type { TabOpenIntent } from "@/utils/tabPreview";
import type { ActiveChat } from "./useActiveChat";

let openedSearchNonce: number | undefined;
let handedOffSearchNonce: number | undefined;

export function useChatSearch({
  find, onClearSearch, threadRef, embedded, chat, contentLoading, focusedMessage, questionPart, showQuestion, selectBranch, openPlan, openSubagent,
}: {
  find?: readonly [number | null, Dispatch<SetStateAction<number | null>>];
  onClearSearch: () => void;
  threadRef: RefObject<HTMLDivElement | null>;
  embedded: boolean;
  chat: ActiveChat;
  contentLoading: boolean;
  focusedMessage: FocusedMessage | null | undefined;
  questionPart: ChatPart | null;
  showQuestion: (partId: string) => void;
  selectBranch: (leafId: string) => void;
  openPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
  openSubagent?: (spawnPartId: string, label: string | undefined, intent: TabOpenIntent) => void;
}) {
  const { activeId, activeLeafId, allMessages, messages, busy, historyLoading } = chat;
  const localFind = useState<number | null>(null);
  const [findRequest, setFindRequest] = find ?? localFind;
  const [branchReturn, setBranchReturn] = useState<{ sessionId: string; leafId: string } | null>(null);
  const openFind = useCallback(() => setFindRequest(Date.now()), [setFindRequest]);
  const closeFind = useCallback(() => {
    const anchor = threadRef.current?.querySelector<HTMLElement>("[data-search-target=true]");
    const top = anchor?.getBoundingClientRect().top;
    setFindRequest(null);
    setBranchReturn(null);
    requestAnimationFrame(() => {
      const scroll = threadRef.current;
      if (scroll && anchor?.isConnected && top !== undefined) scroll.scrollTop += anchor.getBoundingClientRect().top - top;
      const pane = threadRef.current?.closest(".chat-pane");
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
  const activeLeafRef = useRef<string | null>(null);
  activeLeafRef.current = activeLeafId;
  const forkedForNonce = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (!focusedMessage || focusedMessage.sessionId !== activeId || busy) return;
    if (forkedForNonce.current === focusedMessage.nonce) return;
    const { messageId } = focusedMessage;
    if (messages.some((message) => message.id === messageId)) {
      forkedForNonce.current = focusedMessage.nonce;
      return;
    }
    if (!allMessages.some((message) => message.id === messageId)) return;
    forkedForNonce.current = focusedMessage.nonce;
    const previous = activeLeafRef.current;
    if (focusedMessage.query && previous) {
      setBranchReturn((current) => current?.sessionId === activeId ? current : { sessionId: activeId, leafId: previous });
    }
    selectBranch(messageId);
  }, [focusedMessage, activeId, busy, messages, allMessages, selectBranch]);
  const restoreSearchBranch = useCallback(() => {
    if (!branchReturn || branchReturn.sessionId !== activeId) return;
    selectBranch(branchReturn.leafId);
    setBranchReturn(null);
  }, [branchReturn, activeId, selectBranch]);
  const searchedPart = useMemo(() => {
    if (focusedMessage?.sessionId !== activeId || !focusedMessage.partId) return undefined;
    const message = allMessages.find((message) => message.id === focusedMessage.messageId);
    return message && findPartById(message.parts, focusedMessage.partId);
  }, [focusedMessage, activeId, allMessages]);
  const searchedPartId = focusedMessage?.sessionId === activeId ? focusedMessage.partId : undefined;
  useEffect(() => {
    if (searchedPartId) showQuestion(searchedPartId);
  }, [searchedPartId, showQuestion]);

  useEffect(() => {
    if (contentLoading || historyLoading || !focusedMessage?.query || focusedMessage.sessionId !== activeId || openedSearchNonce === focusedMessage.nonce) return;
    const message = messages.find((message) => message.id === focusedMessage.messageId);
    if (!message) return;
    openedSearchNonce = focusedMessage.nonce;
    const part = focusedMessage.partId ? findPartById(message.parts, focusedMessage.partId) : undefined;
    handedOffSearchNonce = (focusedMessage.spawnPartId ? openSubagent : part?.prompt?.kind === "plan" && openPlan) ? focusedMessage.nonce : undefined;
    if (focusedMessage.spawnPartId) openSubagent?.(focusedMessage.spawnPartId, undefined, "preview");
    else if (part?.prompt?.kind === "plan") openPlan?.(part.prompt.plan ?? "", part.id, "preview");
  }, [contentLoading, historyLoading, focusedMessage, activeId, messages, openSubagent, openPlan]);
  useLayoutEffect(() => {
    if (!focusedMessage?.query || !focusedMessage.partId || focusedMessage.sessionId !== activeId) return undefined;
    const root = threadRef.current?.closest(".chat-pane")?.querySelector<HTMLElement>(`.chat-prompt-questions [data-part-id="${CSS.escape(focusedMessage.partId)}"]`);
    if (!root || !("highlights" in CSS) || typeof Highlight === "undefined") return undefined;
    const name = embedded ? "side-chat-search-prompt" : "chat-search-prompt";
    const highlight = new Highlight(...chatSearchRanges(root, focusedMessage.query));
    CSS.highlights.set(name, highlight);
    root.scrollIntoView({ block: "nearest" });
    return () => { if (CSS.highlights.get(name) === highlight) CSS.highlights.delete(name); };
  }, [focusedMessage, activeId, questionPart, embedded, threadRef]);

  return { searchedPart, findRequest, openFind, closeFind, branchReturn, restoreSearchBranch };
}
