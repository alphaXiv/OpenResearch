import { TriangleAlert } from "lucide-react";
import { m } from "../paraglide/messages.js";

/** A chat whose worktree could not be made (the disk was full) works in the project's own checkout. */
export function ProjectCheckoutBanner() {
  return (
    <div role="note" className="mb-2.5 flex gap-2 rounded-lg border border-border bg-accent-amber-subtle px-3 py-2 text-sm text-text">
      <TriangleAlert size={16} className="mt-0.5 shrink-0 text-accent-amber" aria-hidden="true" />
      <div className="min-w-0">
        <div className="font-medium">{m.chat_no_worktree_title()}</div>
        <div className="text-subtext">{m.chat_no_worktree_body()}</div>
      </div>
    </div>
  );
}
