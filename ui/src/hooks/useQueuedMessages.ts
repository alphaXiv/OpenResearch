import { useEffect, useState, type RefObject } from "react";
import type { QueuedMessage } from "@/api/api.gen";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import { m } from "@/paraglide/messages.js";
import { mutSteerQueuedMessage, mutRetryQueuedMessage, mutEditQueuedMessage, mutCancelQueuedMessage } from "@/mutations/chat";
import { ltr } from "@/utils/i18n";
import type { ActiveChat } from "./useActiveChat";
import { useWorkspace } from "./useWorkspace";

export type QueuedMessageActions = ReturnType<typeof useQueuedMessages>;

export function useQueuedMessages({ chat, parked, draft, composerRef, setSettingsError }: {
  chat: ActiveChat;
  parked: QueuedMessage[];
  draft: string;
  composerRef: RefObject<ComposerEditorHandle | null>;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { activeId, queueItems, queued, busy } = chat;
  const [editingQueued, setEditingQueued] = useState<{ sessionId: string; id: string; original: string; text: string } | null>(null);
  const hasRetryingQueue = queued.some((item) => item.dispatchState === "retrying");
  const nextQueueRetryAt = queued.reduce<number | null>((latest, item) => {
    if (item.dispatchState !== "retrying" || typeof item.nextRetryAt !== "number") return latest;
    return latest === null ? item.nextRetryAt : Math.min(latest, item.nextRetryAt);
  }, null);
  const [queueClock, setQueueClock] = useState(() => Date.now());
  useEffect(() => {
    if (!hasRetryingQueue || nextQueueRetryAt === null) return undefined;
    setQueueClock(Date.now());
    if (nextQueueRetryAt <= Date.now()) return undefined;
    const timer = window.setInterval(() => {
      const current = Date.now();
      setQueueClock(current);
      if (current >= nextQueueRetryAt) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [hasRetryingQueue, nextQueueRetryAt]);

  function cancelQueued(itemId: string) {
    if (!activeId) return;
    mutCancelQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_remove_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function retryQueued(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutRetryQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_retry_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function commitQueuedEdit() {
    const editing = editingQueued;
    if (!editing) return;
    setEditingQueued(null);
    const next = editing.text.trim();
    if (!next || next === editing.original.trim()) return;
    setSettingsError(null);
    mutEditQueuedMessage.runWithOptions(workspace, editing.sessionId, editing.id, next, {
      onError: (error) => {
        setSettingsError(m.chat_edit_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }));
        setEditingQueued((current) => current ?? { ...editing, text: next });
      },
    });
  }

  useEffect(() => {
    const editing = editingQueued;
    if (!editing || editing.sessionId !== activeId || !queueItems || parked.some((item) => item.id === editing.id)) return;
    setEditingQueued(null);
    const unsaved = editing.text.trim();
    if (!unsaved || unsaved === editing.original.trim()) return;
    setSettingsError(m.chat_edit_queued_sent_first());
    if (!draft.trim()) {
      composerRef.current?.setText(unsaved, unsaved.length);
      composerRef.current?.focus("end");
    }
  }, [editingQueued, activeId, queueItems, parked, draft, composerRef, setSettingsError]);

  function sendQueuedNow(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutSteerQueuedMessage.runWithOptions(workspace, activeId, itemId, busy, {
      onError: (error) => setSettingsError(m.chat_send_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  return { queueClock, editingQueued, setEditingQueued, cancelQueued, retryQueued, commitQueuedEdit, sendQueuedNow };
}
