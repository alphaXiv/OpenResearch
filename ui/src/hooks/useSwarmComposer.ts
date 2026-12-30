import { useState, type RefObject } from "react";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import { mutPostSwarmMessage } from "@/mutations/swarms";
import { useStableCallback } from "./useStableCallback";
import { useWorkspace } from "./useWorkspace";

export function useSwarmComposer({
  swarmId,
  starting,
  composerRef,
  stickToBottom,
  scrollToBottom,
  setBoardError,
}: {
  swarmId: string;
  starting: boolean;
  composerRef: RefObject<ComposerEditorHandle | null>;
  stickToBottom: () => void;
  scrollToBottom: (behavior?: ScrollBehavior) => void;
  setBoardError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const [draft, setDraft] = useState("");
  const [replyToId, setReplyToId] = useState<number | null>(null);
  const [posting, setPosting] = useState(false);

  const handleReplyPost = useStableCallback((postId: number) => {
    if (starting) return;
    setReplyToId(postId);
    composerRef.current?.focus();
  });

  async function sendPost() {
    const trimmed = draft.trim();
    if (starting || !trimmed || posting) return;
    setPosting(true);
    setBoardError(null);
    stickToBottom();
    try {
      await mutPostSwarmMessage.runAsHeadlessPromise(workspace, swarmId, trimmed, replyToId, {});
      setDraft("");
      setReplyToId(null);
      window.requestAnimationFrame(() => {
        scrollToBottom("smooth");
        composerRef.current?.focus();
      });
    } catch (err) {
      setBoardError(err instanceof Error ? err.message : String(err));
    } finally {
      setPosting(false);
    }
  }

  return { draft, setDraft, replyToId, setReplyToId, posting, sendPost, handleReplyPost };
}
