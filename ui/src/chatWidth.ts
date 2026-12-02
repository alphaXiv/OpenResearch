import { useSyncExternalStore } from "react";
import { showAlert } from "./components/ui/Toast";
import { m } from "./paraglide/messages.js";

export type ChatWidth = "balanced" | "wide" | "full";

export const CHAT_WIDTHS: readonly ChatWidth[] = ["balanced", "wide", "full"];

const STORAGE_KEY = "orx:chat-width";

export function parseChatWidth(value: unknown): ChatWidth {
  return CHAT_WIDTHS.find((width) => width === value) ?? "balanced";
}

function readStoredChatWidth(): ChatWidth {
  try {
    return parseChatWidth(localStorage.getItem(STORAGE_KEY));
  } catch {
    warnStorageUnavailable();
    return "balanced";
  }
}

let storageWarningShown = false;

function warnStorageUnavailable(): void {
  if (storageWarningShown) return;
  storageWarningShown = true;
  showAlert(m.settings_chat_width_storage_unavailable(), "warning");
}

let chatWidth = readStoredChatWidth();

function applyChatWidth(next: ChatWidth): void {
  document.documentElement.dataset.chatWidth = next;
}

applyChatWidth(chatWidth);

const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function setChatWidth(next: ChatWidth): void {
  chatWidth = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    warnStorageUnavailable();
  }
  applyChatWidth(next);
  for (const listener of listeners) listener();
}

export function useChatWidth(): [ChatWidth, (next: ChatWidth) => void] {
  const value = useSyncExternalStore(
    subscribe,
    () => chatWidth,
    () => chatWidth,
  );
  return [value, setChatWidth];
}
