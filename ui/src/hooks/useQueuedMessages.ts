import { useEffect, useState } from "react";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCancelQueuedMessage, mutEditQueuedMessage, mutRetryQueuedMessage, mutSteerQueuedMessage } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";

export type QueuedMessageControls = ReturnType<typeof useQueuedMessages>;

export function useQueuedMessages(
  { activeId, messages, busy, queueItems, queued }: Chat,
  { draft, composerRef, setSettingsError }: Composer,
  { usageLimit, limitTimerStopped }: AgentChoice,
) {
  const workspace = useWorkspace();
  const compaction = messages.at(-1)?.parts.find((part) => part.tool === "compacted")?.state?.status;
  const compacting = compaction === "running" || (compaction === "completed" && !usageLimit && !limitTimerStopped);
  const sentBehindCompaction = compacting && queued[0]?.dispatchState === "queued" ? queued[0] : null;
  const parked = sentBehindCompaction ? queued.slice(1) : queued;
  const [editingQueued, setEditingQueued] = useState<{ sessionId: string; id: string; original: string; text: string } | null>(null);
  const showError = (message: (detail: { error: string }) => string) => (error: unknown) =>
    setSettingsError(message({ error: ltr(errorText(error)) }));

  useEffect(() => {
    if (!editingQueued || editingQueued.sessionId !== activeId || !queueItems || parked.some((item) => item.id === editingQueued.id)) return;
    setEditingQueued(null);
    const unsaved = editingQueued.text.trim();
    if (!unsaved || unsaved === editingQueued.original.trim()) return;
    setSettingsError(m.chat_edit_queued_sent_first());
    if (!draft.trim()) {
      composerRef.current?.setText(unsaved, unsaved.length);
      composerRef.current?.focus("end");
    }
  }, [editingQueued, activeId, queueItems, parked, draft, composerRef, setSettingsError]);

  function commitEdit() {
    if (!editingQueued) return;
    setEditingQueued(null);
    const next = editingQueued.text.trim();
    if (!next || next === editingQueued.original.trim()) return;
    setSettingsError(null);
    mutEditQueuedMessage.runWithOptions(workspace, editingQueued.sessionId, editingQueued.id, next, {
      onError: (error) => {
        showError(m.chat_edit_queued_failed)(error);
        setEditingQueued((current) => current ?? { ...editingQueued, text: next });
      },
    });
  }
  function remove(itemId: string) {
    if (activeId) mutCancelQueuedMessage.runWithOptions(workspace, activeId, itemId, { onError: showError(m.chat_remove_queued_failed) });
  }
  function retry(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutRetryQueuedMessage.runWithOptions(workspace, activeId, itemId, { onError: showError(m.chat_retry_queued_failed) });
  }
  function sendNow(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutSteerQueuedMessage.runWithOptions(workspace, activeId, itemId, busy, { onError: showError(m.chat_send_queued_failed) });
  }

  return { sentBehindCompaction, parked, editingQueued, setEditingQueued, commitEdit, remove, retry, sendNow };
}
