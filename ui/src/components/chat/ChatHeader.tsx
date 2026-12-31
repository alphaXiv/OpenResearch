import { useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { useNavigate } from "@tanstack/react-router";
import { ArrowLeft, Search, Square, Trash2 } from "lucide-react";
import type { ChatSession, Project } from "@/api/api";
import { PaperTitle } from "@/components/projects/PaperTitle";
import { PendingProjectMove } from "@/components/projects/NoProject";
import { useShell } from "@/components/sidebar/Shell";
import { TitleReveal } from "@/components/sidebar/SidebarRows";
import { Button, IconButton, Spinner, Tooltip } from "@/components/ui";
import { TooltipIconButton } from "@/components/ui/TooltipIconButton";
import type { Chat } from "@/hooks/useChat";
import type { TurnControls } from "@/hooks/useTurnControls";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutDeleteChatSession, mutPatchChatSession } from "@/mutations/chat";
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
  chat: { activeId, embedded, sessions, openSession: session, busy, onActiveSessionChangeRef }, turn, projects, projectName, savesProject, titleReveal, leading,
  hideDelete, confirmStop, findOpen, onFind, onOpenDelegate, onTitleDone,
}: {
  chat: Chat;
  turn: TurnControls;
  projects: Project[];
  projectName: string;
  savesProject: boolean;
  titleReveal: number | undefined;
  leading: ReactNode;
  hideDelete: boolean;
  confirmStop: boolean;
  findOpen: boolean;
  onFind: () => void;
  onOpenDelegate?: (sessionId: string) => void;
  onTitleDone: () => void;
}) {
  const workspace = useWorkspace();
  const navigate = useNavigate();
  const shell = useShell();
  const parent = embedded ? parentChat(sessions, session) : undefined;
  const parentTab = parentChat(sessions, parent) && parent;
  const backLabel = m.side_chat_back({ title: autoDir(parentTab?.title?.trim() || m.side_chat_open()) });
  const savedTitle = session?.title?.replace(/\s*\n\s*/g, " ").trim() || "";
  const inHeadingRow = !shell.railDocked && !embedded;
  const headerClass = `chat-header flex items-center gap-2 py-0 ps-4 pe-[var(--toolbar-space,1rem)] ${embedded ? "" : "max-md:ps-2 max-md:pe-[var(--toolbar-space,0.5rem)]"} ${inHeadingRow ? "wide-chat:mx-[calc((100%-var(--chat-header-width))/2)] wide-chat:w-(--chat-header-width) wide-chat:max-w-none" : ""} bg-background shrink-0 h-12 mac-titlebar:h-titlebar relative z-4 w-full max-w-readable my-0 mx-auto [&::after]:content-[''] [&::after]:absolute [&::after]:top-full [&::after]:start-0 [&::after]:end-0 [&::after]:h-6 [&::after]:bg-[linear-gradient(to_bottom,_var(--base),_transparent)] [&::after]:pointer-events-none`;

  function removeSession(session: ChatSession) {
    const title = session.title?.trim() || m.chat_untitled();
    const unnamed = projects.find((project) => project.id === session.projectId)?.unnamed;
    const siblings = workspace.queryClient.getQueryData(workspace.queries.listChatSessionsQuery(session.projectId).queryKey)?.filter((row) => row.id !== session.id && !row.sideParentSessionId);
    const lastOfUnnamed = unnamed && !siblings?.length;
    workspace.dialogs.showConfirmDialog({
      title: m.chat_delete_forever(),
      description: lastOfUnnamed
        ? m.chat_delete_scratch_session_confirm({ title: autoDir(title) })
        : session.sideParentSessionId
          ? m.side_chat_delete_confirm({ title: autoDir(title) })
          : m.chat_delete_session_confirm({ title: autoDir(title) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => {
        const active = session.id === activeId;
        if (active && !lastOfUnnamed) onActiveSessionChangeRef.current(null, { replace: true });
        mutDeleteChatSession.runWithOptions(workspace, session, { onSuccessData: () => {
          if (!lastOfUnnamed) return;
          workspace.setScopedQueryData(workspace.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          workspace.invalidation.removeProject(session.projectId);
          if (active) void navigate({ to: "/projects", replace: true });
        } });
      },
    });
  }

  return (
    <div className={inHeadingRow ? "grid shrink-0 grid-cols-[4.875rem_minmax(0,1fr)_4.875rem] max-md:grid-cols-[5.75rem_minmax(0,1fr)_0] md:mac-titlebar:grid-cols-titlebar-chat items-center wide-chat:@container" : "contents"}>
      {leading}
      <div className={headerClass}>
      <div className="flex min-w-0 flex-1 items-center gap-2">
        {session && <>
          {parentTab && (
            <TooltipIconButton label={backLabel} onClick={() => onOpenDelegate?.(parentTab.id)} className="-ms-1.5">
              <ArrowLeft size={16} className="rtl:-scale-x-100" />
            </TooltipIconButton>
          )}
          {!hideDelete ? (
            <ChatTitleField
              key={session.id}
              title={savedTitle}
              label={embedded ? m.side_chat_title() : m.chat_panel_session_title()}
              revealing={titleReveal !== undefined}
              onRename={(title) => mutPatchChatSession.run(workspace, session, { title })}
              onDone={onTitleDone}
            />
          ) : savedTitle && (
            <PaperTitle variant="header" className="flex-initial" title={savedTitle}>
              <TitleReveal key={titleReveal ?? "static"} title={savedTitle} animate={titleReveal !== undefined} />
            </PaperTitle>
          )}
          {!savedTitle && busy && <Spinner />}
          {savesProject ? null : session.pendingProject ? <PendingProjectMove session={session} /> : (
            <span className="min-w-0 truncate rounded-md border border-border bg-surface px-2.5 py-0.5 text-sm font-normal text-subtext" title={projectName}>
              {projectName}
            </span>
          )}
        </>}
      </div>
      {embedded && session?.sideParentSessionId && !hideDelete && (
        <IconButton aria-label={m.side_chat_delete()} data-tip={m.side_chat_delete()} onClick={() => removeSession(session)}>
          <Trash2 size={16} />
        </IconButton>
      )}
      {embedded && session && confirmStop && (
        <Tooltip interactive content={m.swarm_stop()}>
          <Button
            type="button"
            size="small"
            variant="ghost"
            disabled={!busy}
            aria-label={m.swarm_stop()}
            className="h-7 gap-1 px-2 text-xs text-accent-red"
            onClick={turn.confirmStop}
          >
            <Square size={12} aria-hidden="true" />
            <span>{m.swarm_stop()}</span>
          </Button>
        </Tooltip>
      )}
      {embedded && (
        <IconButton
          aria-label={m.chat_search_title()} data-tip={findOpen ? undefined : m.chat_search_title()} aria-expanded={findOpen}
          aria-keyshortcuts="Control+f Meta+f" onClick={onFind}
        >
          <Search size={16} />
        </IconButton>
      )}
      </div>
    </div>
  );
}
