import { useState } from "react";
import { flushSync } from "react-dom";
import { ArrowLeft, Search, Square, Trash2 } from "lucide-react";
import type { ChatSession } from "@/api/api";
import { PaperTitle } from "@/components/projects/PaperTitle";
import { PendingProjectMove } from "@/components/projects/NoProject";
import { useShell } from "@/components/sidebar/Shell";
import { TitleReveal } from "@/components/sidebar/SidebarRows";
import { Button, IconButton, Spinner, Tooltip } from "@/components/ui";
import { m } from "@/paraglide/messages.js";
import { parentChat } from "@/utils/chat/delegates";
import { autoDir } from "@/utils/i18n";
import { isImeKey } from "@/utils/imeKey";


function ChatTitleField({ title, label, revealing, onRename, onDone }: {
  title: string;
  label: string;
  revealing: boolean;
  onRename: (title: string) => void;
  onDone: () => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? title;

  return (
    <span className="-ms-1.5 grid min-w-0 grid-cols-1 text-ellipsis text-base font-semibold text-text">
      <span aria-hidden="true" className="invisible col-start-1 row-start-1 overflow-hidden whitespace-pre border border-transparent ps-1.5 pe-2">
        {shown || m.chat_untitled()}
      </span>
      <input
        dir="auto"
        size={1}
        aria-label={label}
        title={title || undefined}
        placeholder={m.chat_untitled()}
        value={shown}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={() => {
          const next = draft?.trim();
          setDraft(null);
          if (next && next !== title) onRename(next);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") event.stopPropagation();
          if (isImeKey(event.nativeEvent)) return;
          if (event.key === "Escape") flushSync(() => setDraft(null));
          else if (event.key !== "Enter") return;
          event.preventDefault();
          event.currentTarget.blur();
          onDone();
        }}
        className={`col-start-1 row-start-1 h-7 w-full min-w-0 rounded-sm border border-transparent bg-transparent px-1.5 text-ellipsis text-text outline-none [font:inherit] transition-colors duration-120 ease-standard placeholder:text-muted hover:border-border focus:border-focus-border focus:bg-background ${revealing ? "motion-safe:animate-[title-reveal_700ms_cubic-bezier(0.4,0,0.2,1)_backwards]" : ""}`}
      />
    </span>
  );
}

export function ChatHeader({
  railClosedControls, activeSession, sessions, activeTitleReveal, busy, projectName, savesProject, embedded, hideDelete, confirmStop, findOpen,
  onOpenDelegate, onRename, onTitleDone, onRemove, onStop, onFind,
}: {
  railClosedControls: React.ReactNode;
  activeSession: ChatSession | undefined;
  sessions: ChatSession[];
  activeTitleReveal: number | undefined;
  busy: boolean;
  projectName: string;
  savesProject: boolean;
  embedded: boolean;
  hideDelete: boolean;
  confirmStop: boolean;
  findOpen: boolean;
  onOpenDelegate?: (sessionId: string) => void;
  onRename: (session: ChatSession, title: string) => void;
  onTitleDone: () => void;
  onRemove: (session: ChatSession) => void;
  onStop: () => void;
  onFind: () => void;
}) {
  const shell = useShell();
  const parent = embedded ? parentChat(sessions, activeSession) : undefined;
  const parentTab = parentChat(sessions, parent) && parent;
  const backLabel = m.side_chat_back({ title: autoDir(parentTab?.title?.trim() || m.side_chat_open()) });
  const savedTitle = activeSession?.title?.replace(/\s*\n\s*/g, " ").trim() || "";
  const inHeadingRow = !shell.railDocked && !embedded;
  const headerClass = `chat-header flex items-center gap-2 py-0 ps-4 pe-[var(--toolbar-space,1rem)] ${embedded ? "" : "max-md:ps-2 max-md:pe-[var(--toolbar-space,0.5rem)]"} ${inHeadingRow ? "wide-chat:mx-[calc((100%-var(--chat-header-width))/2)] wide-chat:w-(--chat-header-width) wide-chat:max-w-none" : ""} bg-background shrink-0 h-12 mac-titlebar:h-titlebar relative z-4 w-full max-w-readable my-0 mx-auto [&::after]:content-[''] [&::after]:absolute [&::after]:top-full [&::after]:start-0 [&::after]:end-0 [&::after]:h-6 [&::after]:bg-[linear-gradient(to_bottom,_var(--base),_transparent)] [&::after]:pointer-events-none`;

  return (
    <div className={inHeadingRow ? "grid shrink-0 grid-cols-[4.875rem_minmax(0,1fr)_4.875rem] max-md:grid-cols-[5.75rem_minmax(0,1fr)_0] md:mac-titlebar:grid-cols-titlebar-chat items-center wide-chat:@container" : "contents"}>
      {railClosedControls}
      <div className={headerClass}>
      <div className="flex min-w-0 flex-1 items-center gap-2">
        {activeSession && <>
          {parentTab && (
            <Tooltip interactive content={backLabel}>
              <IconButton aria-label={backLabel} onClick={() => onOpenDelegate?.(parentTab.id)} className="-ms-1.5">
                <ArrowLeft size={16} className="rtl:-scale-x-100" />
              </IconButton>
            </Tooltip>
          )}
          {!hideDelete ? (
            <ChatTitleField
              key={activeSession.id}
              title={savedTitle}
              label={embedded ? m.side_chat_title() : m.chat_panel_session_title()}
              revealing={activeTitleReveal !== undefined}
              onRename={(title) => onRename(activeSession, title)}
              onDone={onTitleDone}
            />
          ) : savedTitle && (
            <PaperTitle variant="header" className="flex-initial" title={savedTitle}>
              <TitleReveal key={activeTitleReveal ?? "static"} title={savedTitle} animate={activeTitleReveal !== undefined} />
            </PaperTitle>
          )}
          {!savedTitle && busy && <Spinner />}
          {savesProject ? null : activeSession.pendingProject ? <PendingProjectMove session={activeSession} /> : (
            <span className="min-w-0 truncate rounded-md border border-border bg-surface px-2.5 py-0.5 text-sm font-normal text-subtext" title={projectName}>
              {projectName}
            </span>
          )}
        </>}
      </div>
      {embedded && activeSession?.sideParentSessionId && !hideDelete && (
        <IconButton aria-label={m.side_chat_delete()} data-tip={m.side_chat_delete()} onClick={() => onRemove(activeSession)}>
          <Trash2 size={16} />
        </IconButton>
      )}
      {embedded && activeSession && confirmStop && (
        <Tooltip interactive content={m.swarm_stop()}>
          <Button
            type="button"
            size="small"
            variant="ghost"
            disabled={!busy}
            aria-label={m.swarm_stop()}
            className="h-7 gap-1 px-2 text-xs text-accent-red"
            onClick={onStop}
          >
            <Square size={12} aria-hidden="true" />
            <span>{m.swarm_stop()}</span>
          </Button>
        </Tooltip>
      )}
      {embedded && <IconButton aria-label={m.chat_search_title()} data-tip={findOpen ? undefined : m.chat_search_title()} aria-expanded={findOpen} aria-keyshortcuts="Control+f Meta+f" onClick={onFind}><Search size={16} /></IconButton>}
      </div>
    </div>
  );
}
