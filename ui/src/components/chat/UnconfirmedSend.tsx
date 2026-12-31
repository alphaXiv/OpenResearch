import { TriangleAlert } from "lucide-react";
import { useId } from "react";
import { withoutAttachmentTokens, type ComposerStash, type SendAttempt } from "@/utils/chat/composerStash";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { Button } from "@/components/ui";

function excerptOf({ draft, attachments, missing }: ComposerStash): string {
  const text = withoutAttachmentTokens(draft).replace(/\s+/g, " ").trim();
  const start = /^.{0,60}/u.exec(text)?.[0];
  if (start) return start === text ? text : `${start.trimEnd()}…`;

  const files = [...attachments.map(({ name }) => name || m.chat_pasted_image()), ...missing];
  return files.length ? new Intl.ListFormat(getLocale()).format(files) : m.chat_asked_about_selection();
}

export function UnconfirmedSend({ attempt, onPutBack, onDiscard }: {
  attempt: SendAttempt;
  onPutBack?: () => void;
  onDiscard: () => void;
}) {
  const id = useId();
  return (
    <div className="mb-2.5 flex flex-wrap items-center gap-x-2 gap-y-1 rounded-sm border border-border bg-background px-2.5 py-1.5 text-sm">
      <TriangleAlert size={14} aria-hidden="true" className="shrink-0 text-accent-amber" />
      <div role="alert" className="min-w-48 flex-1 text-subtext">
        <div className="flex items-center gap-x-2">
          <span id={id} dir="auto" className="min-w-0 truncate text-text">{excerptOf(attempt.stash)}</span>
          <span className="ms-auto shrink-0">
            {attempt.status === "refused" ? m.chat_send_not_sent() : m.chat_send_not_confirmed()}
          </span>
        </div>
        {attempt.reason && <div dir="auto">{attempt.reason}</div>}
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {onPutBack && <Button id={`${id}-back`} type="button" size="compact" aria-labelledby={`${id}-back ${id}`} onClick={onPutBack}>{m.chat_put_back()}</Button>}
        <Button id={`${id}-discard`} type="button" size="compact" aria-labelledby={`${id}-discard ${id}`} onClick={onDiscard}>{m.chat_discard_message()}</Button>
      </div>
    </div>
  );
}
