import { TriangleAlert } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { Badge, Tooltip } from "@/components/ui";

export function PerTokenWarning() {
  return (
    <Tooltip content={m.chat_research_per_token_about({ setting: m.settings_let_agents_keep_researching() })}>
      <Badge variant="warning" className="max-w-60 gap-1.5">
        <TriangleAlert size={14} strokeWidth={1.5} aria-hidden="true" className="shrink-0" />
        <span className="truncate @max-2xl:sr-only">{m.chat_research_per_token()}</span>
      </Badge>
    </Tooltip>
  );
}
