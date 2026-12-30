import type { Chat } from "@/hooks/useChat";
import type { QueuedMessageControls } from "@/hooks/useQueuedMessages";
import { m } from "@/paraglide/messages.js";
import { AgentMessageCard } from "./AgentMessageCard";
import { USER_MESSAGE_BUBBLE_CLASS_NAME } from "./AssistantTurn";
import { ChatLinksContext, type ChatLinks } from "./ChatLinks";
import { SteerUserBubble } from "./MessageAttachments";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "./ActivityLabel";

export function PendingSentMessages({
  chat: { unreadSteers }, queue: { sentBehindCompaction, remove }, chatLinks, runExperimentName, onOpenFile, onOpenRun,
}: {
  chat: Chat;
  queue: QueuedMessageControls;
  chatLinks: ChatLinks | null;
  runExperimentName?: (runId: string) => string;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
}) {
  const pendingSent = sentBehindCompaction ? [sentBehindCompaction, ...unreadSteers] : unreadSteers;
  if (pendingSent.length === 0) return null;
  return (
    <div className="msg-steer-pending flex flex-col gap-4">
      {pendingSent.map((item) => item.orx ? (
        <ChatLinksContext key={item.id} value={chatLinks}>
          <AgentMessageCard
            part={{ id: item.id, type: "steer", text: item.text, orx: item.orx }}
            runExperimentName={runExperimentName}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
          />
        </ChatLinksContext>
      ) : (
        <SteerUserBubble
          key={item.id}
          text={item.text}
          images={item.images}
          annotations={item.annotations?.map((text, idx) => ({ id: `${item.id}-ann-${idx}`, text }))}
          className="ms-auto w-fit max-w-[88%]"
          bubbleClassName={USER_MESSAGE_BUBBLE_CLASS_NAME}
        />
      ))}
      {unreadSteers.length > 0 || !sentBehindCompaction ? (
        <span role="status" className="tool-running-shimmer -mt-3 ms-auto px-1 text-xs">{m.chat_steering()}</span>
      ) : (
        <div className="-mt-3 ms-auto flex items-center gap-2 px-1 text-xs">
          <span role="status" className="tool-running-shimmer">{m.chat_sends_after_compacting()}</span>
          <button
            onClick={() => remove(sentBehindCompaction.id)}
            aria-label={m.a11y_remove_queued_message({ text: sentBehindCompaction.text })}
            className="p-0 border-0 text-muted bg-transparent cursor-pointer [&:hover]:text-text"
          >
            {m.chat_panel_remove()}
          </button>
        </div>
      )}
    </div>
  );
}
