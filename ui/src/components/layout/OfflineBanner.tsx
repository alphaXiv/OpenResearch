import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { CircleAlert } from "lucide-react";
import { useSyncExternalStore } from "react";

export function OfflineBanner({ hasSidebar = false }: { hasSidebar?: boolean }) {
  const { onConnectionChange, isConnected } = useWorkspace().events;

  const connected = useSyncExternalStore(onConnectionChange, isConnected, isConnected);

  return (
    <>
      {/* Mounted whatever the state, because a live region inserted together
          with its text is missed by VoiceOver and NVDA. */}
      <span className="sr-only" role="status" aria-live="polite">
        {connected ? "" : m.offline_banner_disconnected()}
      </span>
      {/* The bar is hidden from the a11y tree because the span above carries the
          text; keep this subtree free of anything focusable. */}
      {!connected && (
        <div
          className={`offline-banner titlebar-banner flex items-center gap-2 shrink-0 min-h-11 py-1.5 px-3.5 ${hasSidebar ? "mac-titlebar:ps-titlebar-sidebar-controls" : "mac-titlebar:ps-titlebar-controls"} mac-titlebar:min-h-titlebar mac-titlebar:pt-px mac-titlebar:pb-0 win-titlebar:pe-win-controls text-sm text-text bg-accent-amber-subtle border-b border-b-accent-amber`}
          aria-hidden
        >
          <CircleAlert size={14} className="shrink-0 text-accent-amber" />
          <span dir="auto" className="min-w-0 truncate">{m.offline_banner_disconnected()}</span>
        </div>
      )}
    </>
  );
}
