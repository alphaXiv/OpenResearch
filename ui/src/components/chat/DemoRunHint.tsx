import { FlaskConical, X } from "lucide-react";
import { IconButton, Tooltip } from "@/components/ui";
import { m } from "@/paraglide/messages.js";

const COMPOSER_HINT_CLASS =
  "flex items-center gap-2.5 mb-2.5 py-2 ps-3.5 pe-2 rounded-lg border border-border bg-surface text-text text-sm leading-normal";

export function DemoRunHint({ id, onDismiss }: { id: string; onDismiss: () => void }) {
  return (
    <div
      id={id}
      role="note"
      className={`composer-demo-hint ${COMPOSER_HINT_CLASS}`}
    >
      <span className="flex-1" dir="auto">
        <FlaskConical size={16} className="inline-block align-text-bottom me-2 text-subtext" />
        {m.chat_panel_demo_hint_body()}
      </span>
      <Tooltip interactive content={m.chat_panel_dismiss_demo_hint()}>
        <IconButton
          size="small"
          aria-label={m.chat_panel_dismiss_demo_hint()}
          onClick={onDismiss}
        >
          <X size={14} />
        </IconButton>
      </Tooltip>
    </div>
  );
}
