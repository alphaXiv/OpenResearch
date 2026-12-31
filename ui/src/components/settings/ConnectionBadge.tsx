import { m } from "@/paraglide/messages.js";
import { Badge } from "@/components/ui";

export function ConnectingBadge() {
  return <Badge className="rounded-sm border-accent-blue bg-accent-blue-subtle text-accent-blue">{m.settings_connecting()}</Badge>;
}

export function NotCheckedBadge() {
  return <Badge className="rounded-sm border-border-strong bg-surface text-subtext">{m.settings_page_not_checked()}</Badge>;
}
