import { m } from "@/paraglide/messages.js";

export function ChatLoadingSkeleton() {
  return (
      <div className="chat-loading flex-1 min-h-0 overflow-hidden [scrollbar-gutter:stable_both-edges]" role="status" aria-label={m.chat_panel_loading_conversation()} aria-busy="true">
        <div aria-hidden="true" className="mx-auto flex h-full w-full max-w-readable flex-col gap-6 px-4 pb-8 pt-4 motion-safe:animate-pulse">
          <div className="ms-auto h-14 w-3/5 shrink-0 rounded-lg bg-panel" />
          <div className="flex shrink-0 flex-col gap-3">
            {["w-5/6", "w-full", "w-11/12", "w-2/3", "w-full", "w-3/4", "w-1/2"].map((width, index) => (
              <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />
            ))}
          </div>
          <div className="ms-auto h-10 w-2/5 shrink-0 rounded-lg bg-panel" />
          <div className="flex shrink-0 flex-col gap-3">
            {["w-full", "w-11/12", "w-3/4", "w-5/6", "w-1/2", "w-full", "w-5/6", "w-11/12", "w-2/3", "w-3/4", "w-1/3"].map((width, index) => (
              <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />
            ))}
          </div>
          <div className="ms-auto h-16 w-1/2 shrink-0 rounded-lg bg-panel" />
        </div>
      </div>
  );
}
