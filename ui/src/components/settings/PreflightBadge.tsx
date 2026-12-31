import { m } from "@/paraglide/messages.js";
import { Badge } from "@/components/ui";

export function PreflightBadge({ test }: { test: "testing" | { reachable: boolean } | null }) {
  if (test === null) return null;
  if (test === "testing") return <Badge>{m.settings_page_testing()}</Badge>;
  if (test.reachable) return <Badge variant="success">{m.settings_page_reachable()}</Badge>;
  return <Badge variant="error">{m.settings_page_failed()}</Badge>;
}
