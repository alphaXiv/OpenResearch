import { useState } from "react";
import { Check, Copy, Play } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";

const PILL_BUTTON_CLASS_NAME = "inline-flex items-center p-0.5 border-0 rounded-xs bg-none bg-transparent text-muted cursor-pointer [&:hover]:bg-surface [&:hover]:text-text";

function CommandPill({ cmd, onRun }: { cmd: string; onRun?: () => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <span className="cmd-inline inline-flex items-center gap-1 align-baseline">
      <code dir="ltr" className="font-mono text-sm">{cmd}</code>
      {onRun && (
        <button
          type="button"
          className={`cmd-inline-run ${PILL_BUTTON_CLASS_NAME}`}
          onClick={onRun}
          aria-label={m.a11y_run_command({ value: ltr(cmd) })}
          title={m.a11y_run_command({ value: ltr(cmd) })}
        >
          <Play size={12} />
        </button>
      )}
      <button
        type="button"
        className={`cmd-inline-copy ${PILL_BUTTON_CLASS_NAME}`}
        onClick={() => {
          void navigator.clipboard
            .writeText(cmd)
            .then(() => {
              setCopied(true);
              setTimeout(() => setCopied(false), 1500);
            })
            .catch(() => {});
        }}
        aria-label={copied ? m.common_copied() : m.a11y_copy_value({ value: ltr(cmd) })}
        title={copied ? m.common_copied() : m.md_copy()}
      >
        {copied ? <Check size={12} strokeWidth={2.5} /> : <Copy size={12} />}
      </button>
    </span>
  );
}

export function renderNote(
  note: string | undefined,
  runnable?: { canRun: (command: string) => boolean; onRun: (command: string) => void },
) {
  if (!note) return null;
  return note.split(/`([^`]+)`/).map((part, i) =>
    i % 2 === 1 ? (
      <CommandPill key={i} cmd={part} onRun={runnable?.canRun(part) ? () => runnable.onRun(part) : undefined} />
    ) : (
      part
    ),
  );
}
