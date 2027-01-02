import { useWorkspace } from "@/hooks/useWorkspace";
import { type ChatSession, type WorkspacePane, timeAgo } from "@/api/api";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useContext, useRef, useState, type ComponentProps } from "react";
import { Ellipsis, NotebookText, FlaskConical, FolderOpen, Package, Cpu, MessageSquarePlus, MessagesSquare, Plus, Search, Terminal } from "lucide-react";
import { Popover } from "@base-ui/react/popover";
import { Menu } from "@base-ui/react/menu";
import { DirectionProvider } from "@base-ui/react/direction-provider";

import { m } from "@/paraglide/messages.js";
import { IconButton, MENU_POPUP, MenuItem, Spinner, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { autoDir, fmtNumber } from "@/utils/i18n";
import { mainChatId } from "@/utils/chat/delegates";
import { SwarmIcon } from "@/components/swarm/SwarmIcon";
import { formatForDisplay, useHotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "@/utils/hotkeys";
import { isImeKey } from "@/utils/imeKey";

type WorkspaceTool = {
  id: WorkspacePane | "board" | "notes";
  label: string;
  Icon: React.ComponentType<{ size: number; className?: string }>;
  menuKey?: string;
  onClick: () => void;
  shortcut?: Parameters<typeof formatForDisplay>[0] | null;
  pressed?: boolean;
};

export function WorkspaceTools({ onNotes, placement, showAddMenu, activeView, sessionId, onCompute, onFiles, onTerminal, findOpen, onFind, onArtifacts, onExperiments, onBoard, onSideChat, sessions, onSelectSideChat, onRenameSideChat, onDeleteSideChat }: {
  placement: "corner" | "tabs" | "max" | "mobile";
  showAddMenu?: boolean;
  activeView: "files" | "artifacts" | "experiments" | "terminal" | null;
  sessionId: string | null;
  onCompute: () => void;
  onFiles: () => void;
  onTerminal: () => void;
  findOpen: boolean;
  onFind: () => void;
  onArtifacts: () => void;
  onExperiments: () => void;
  onNotes?: () => void;
  onBoard?: () => void;
  onSideChat?: () => void;
  sessions: ChatSession[];
  onSelectSideChat: (sessionId: string) => void;
  onRenameSideChat: (session: ChatSession, title: string) => void;
  onDeleteSideChat: (session: ChatSession) => void;
}) {
  const { api: { captureUiEvent } } = useWorkspace();
  const opened = <A extends unknown[]>(pane: WorkspacePane, open: (...args: A) => void) => (...args: A) => {
    captureUiEvent({ name: "pane_opened", pane });
    open(...args);
  };
  const sideChat = onSideChat && opened("side_chat", onSideChat);

  const tools: WorkspaceTool[] = [
    { id: "terminal", label: m.workspace_terminal(), Icon: Terminal, menuKey: "T", onClick: opened("terminal", onTerminal), shortcut: appHotkeys["terminal.open"].hotkey, pressed: activeView === "terminal" },
    { id: "files", label: m.app_files(), Icon: FolderOpen, menuKey: "F", onClick: opened("files", onFiles), shortcut: appHotkeys["files.open"].hotkey, pressed: activeView === "files" },
    { id: "artifacts", label: m.app_artifacts(), Icon: Package, menuKey: "A", onClick: opened("artifacts", onArtifacts), shortcut: appHotkeys["artifacts.open"].hotkey, pressed: activeView === "artifacts" },
    { id: "experiments", label: m.app_progress(), Icon: FlaskConical, menuKey: "P", onClick: opened("experiments", onExperiments), shortcut: appHotkeys["experiments.open"].hotkey, pressed: activeView === "experiments" },
  ];
  if (onNotes) tools.push({ id: "notes", label: m.notes_tab_title(), Icon: NotebookText, menuKey: "N", onClick: onNotes });
  if (onBoard) tools.push({ id: "board", label: m.swarm_board_tab(), Icon: SwarmIcon, menuKey: "B", onClick: onBoard });
  if (sideChat) tools.push({ id: "side_chat", label: m.side_chat_new(), Icon: MessagesSquare, menuKey: "S", onClick: sideChat });
  tools.push({ id: "compute", label: m.workspace_default_compute(), Icon: Cpu, menuKey: "C", onClick: opened("compute", onCompute), shortcut: appHotkeys["compute.open"].hotkey });

  if (placement === "tabs") return <WorkspaceAddMenu compact tools={tools} />;

  if (placement === "mobile") {
    const search: WorkspaceTool = { id: "search", label: m.chat_search_title(), Icon: Search, onClick: opened("search", onFind), pressed: findOpen };
    const mobileTools = [search, ...(["notes", "files", "artifacts", "experiments", "terminal"] as const).flatMap((id) => tools.filter((tool) => tool.id === id))];
    return (
      <nav aria-label={m.workspace_tools_heading()} className="fixed inset-x-0 bottom-0 z-65 flex min-h-16 border-t border-border bg-background px-2 pt-1 pb-[calc(0.25rem+env(safe-area-inset-bottom))]">
        {mobileTools.map(({ id, label, Icon, onClick, pressed }) => (
          <MobileTool key={id} label={label} Icon={Icon} aria-pressed={pressed} onClick={onClick} />
        ))}
        {sideChat && (
          <MobileTool label={m.side_chat_open()} Icon={MessageSquarePlus} aria-label={m.side_chat_new()} onClick={sideChat} />
        )}
      </nav>
    );
  }

  const sideChats = sessionId ? sessions
    .filter((session) => session.sideParentSessionId && !session.delegate && session.id !== sessionId && mainChatId(sessions, session.id) === sessionId)
    .sort((a, b) => b.updatedAt - a.updatedAt || a.id.localeCompare(b.id)) : [];
  const selectSideChat = opened("side_chat", onSelectSideChat);
  let history;
  if (sideChats.length === 1) {
    const [session] = sideChats;
    const label = m.a11y_open_item({ name: autoDir(session.title?.trim() || m.side_chat_untitled()) });
    history = (
      <Tooltip interactive content={label}>
        <IconButton aria-label={label} onClick={() => selectSideChat(session.id)}>
          <MessagesSquare size={16} aria-hidden="true" />
        </IconButton>
      </Tooltip>
    );
  } else if (sideChats.length > 1) {
    history = (
      <SideChatPicker key={sessionId} sideChats={sideChats}
        onSelect={selectSideChat} onRename={onRenameSideChat} onDelete={onDeleteSideChat} />
    );
  }
  if (placement === "max") return <>{history}<WorkspaceAddMenu compact tools={tools} /></>;
  if (!showAddMenu && !history) return null;

  return (
    <div data-paired={history && showAddMenu ? true : undefined} className="workspace-tools absolute end-1.5 top-1.5 mac-titlebar:end-2 mac-titlebar:top-2 z-30 flex items-center gap-1">
      {history}
      {showAddMenu && <WorkspaceAddMenu tools={tools} />}
    </div>
  );
}

function MobileTool({ label, Icon, ...props }: { label: string; Icon: WorkspaceTool["Icon"] } & ComponentProps<"button">) {
  return (
    <button
      type="button"
      className="flex min-h-14 min-w-0 flex-1 flex-col items-center justify-center gap-1 rounded-md text-mobile-nav text-subtext focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-focus aria-pressed:bg-surface aria-pressed:text-text"
      {...props}
    >
      <Icon size={20} aria-hidden="true" />
      <span className="max-w-full truncate">{label}</span>
    </button>
  );
}

function WorkspaceAddMenu({ tools, compact = false }: { tools: WorkspaceTool[]; compact?: boolean }) {
  const label = m.workspace_new_tab();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [open, setOpen] = useState(false);
  const returnFocus = useRef(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  useHotkey(appHotkeys["tab.new"], (event) => {
    if (!triggerRef.current?.offsetParent || triggerRef.current.closest('[aria-hidden="true"], [inert]')) return;
    if (event.ctrlKey && !event.metaKey && event.target instanceof Element && event.target.closest(".xterm")) return;
    event.preventDefault();
    if (open) {
      returnFocus.current = true;
      setOpen(false);
      return;
    }
    opener.current = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
    setOpen(true);
  }, { requireReset: true, capture: true, preventDefault: false, ignoreInputs: false });
  const item = <MenuItem className="data-highlighted:bg-surface last:after:top-auto last:after:bottom-[calc(100%_+_6px)]" />;
  const runMenuKey = (event: React.KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.nativeEvent.isComposing) return;
    const key = /^[a-z]$/i.test(event.key) ? event.key.toUpperCase() : /^\p{L}$/u.test(event.key) ? event.code.replace(/^Key/, "") : null;
    const tool = tools.find((candidate) => candidate.menuKey === key);
    if (!tool) return;
    event.preventDefault();
    event.stopPropagation();
    setOpen(false);
    tool.onClick();
  };
  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root open={open} onOpenChange={(next, { reason }) => { if (next) opener.current = null; returnFocus.current = !next && reason === "escape-key"; setOpen(next); }} modal={false} loopFocus>
        <Tooltip interactive content={`${label} (${formatForDisplay(appHotkeys["tab.new"].hotkey ?? [])})`} disabled={open}>
          <Menu.Trigger ref={triggerRef} aria-keyshortcuts="Meta+T Control+T" render={<IconButton active={open} size={compact ? "small" : "default"} className={compact ? "rounded-md" : undefined} />} aria-label={label} onKeyDownCapture={(event) => { if (open) runMenuKey(event); }}>
            <Plus size={14} aria-hidden="true" />
          </Menu.Trigger>
        </Tooltip>
        <Menu.Portal container={portalContainer}>
          <Menu.Positioner className="z-70" side="bottom" align="end" sideOffset={6} collisionPadding={8} positionMethod="fixed">
            <Menu.Popup aria-label={label} finalFocus={() => returnFocus.current && (opener.current ?? true)}
              onKeyDownCapture={runMenuKey}
              className={cn(MENU_POPUP, "w-max min-w-[min(15rem,var(--available-width))] max-w-(--available-width) max-h-(--available-height) p-1.5")}>
              {tools.map(({ id, label: toolLabel, Icon, menuKey, onClick, shortcut }) => (
                <Menu.Item key={id} nativeButton render={item} aria-keyshortcuts={menuKey?.toLowerCase()} onClick={onClick}
                  data-tip={shortcut ? formatForDisplay(shortcut) : undefined}>
                  <span className="flex min-w-0 items-center gap-3"><Icon size={16} className="shrink-0" aria-hidden="true" /><span className="truncate">{toolLabel}</span></span>
                  <kbd className="flex h-5 min-w-5 shrink-0 items-center justify-center rounded-sm bg-surface px-1 font-sans text-xs text-subtext" aria-hidden="true">{menuKey}</kbd>
                </Menu.Item>
              ))}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </DirectionProvider>
  );
}

function SideChatPicker({ sideChats, onSelect, onRename, onDelete }: {
  sideChats: ChatSession[];
  onSelect: (sessionId: string) => void;
  onRename: (session: ChatSession, title: string) => void;
  onDelete: (session: ChatSession) => void;
}) {
  const [renaming, setRenaming] = useState<string | null>(null);
  const { portalContainer } = useContext(WorkspaceDomContext);
  const searchRef = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState("");
  const query = filter.trim().toLowerCase();
  const visible = sideChats.filter((session) => (session.title?.trim() || m.side_chat_untitled()).toLowerCase().includes(query));
  const count = fmtNumber(sideChats.length);
  const label = m.side_chat_list({ count });

  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Popover.Root open={open} onOpenChange={(next) => { setOpen(next); setFilter(""); setRenaming(null); }}>
        <Tooltip interactive content={label} disabled={open}>
          <Popover.Trigger aria-label={label} render={<IconButton active={open} className="w-auto gap-1 px-2 text-xs tabular-nums" />}>
            <MessagesSquare size={16} aria-hidden="true" />
            <span aria-hidden="true">{count}</span>
          </Popover.Trigger>
        </Tooltip>
        <Popover.Portal container={portalContainer}>
          <Popover.Positioner className="z-70" positionMethod="fixed" side="bottom" align="end" sideOffset={6} collisionPadding={8}>
            <Popover.Popup aria-label={label} initialFocus={searchRef}
              className="flex max-h-[min(384px,var(--available-height))] w-80 max-w-(--available-width) flex-col overflow-hidden rounded-lg border border-border bg-background p-1.5 shadow-dropdown outline-none"
              onKeyDown={(event) => {
                if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                const stops = Array.from(event.currentTarget.querySelectorAll<HTMLElement>("[data-side-chat-nav]"));
                const index = stops.findIndex((stop) => stop === event.target);
                if (index < 0) return;
                event.preventDefault();
                stops[index + (event.key === "ArrowDown" ? 1 : -1)]?.focus();
              }}>
              <div className="flex shrink-0 items-center gap-2 border-b border-border-variant px-2 py-1 focus-within:border-focus-border">
                <Search size={14} aria-hidden="true" className="shrink-0 text-muted" />
                <input ref={searchRef} data-side-chat-nav type="text" aria-label={m.side_chat_search()} placeholder={m.side_chat_search()}
                  value={filter} onChange={(event) => setFilter(event.target.value)}
                  className="min-w-0 flex-1 border-0 bg-transparent px-0 py-1 text-sm outline-none placeholder:text-muted" />
              </div>
              <div className="min-h-0 overflow-y-auto pt-1">
                {visible.length === 0 && <div className="px-2 py-2 text-sm text-subtext" role="status">{m.onboarding_not_found()}</div>}
                {visible.map((session) => {
                  const title = session.title?.trim() || m.side_chat_untitled();
                  if (renaming === session.id) {
                    return (
                      <div key={session.id} className="flex min-h-8 items-center gap-2 px-2">
                        <MessagesSquare size={14} className="shrink-0 text-text" />
                        <input
                          autoFocus
                          onFocus={(event) => event.currentTarget.select()}
                          aria-label={m.side_chat_title()}
                          defaultValue={session.title?.trim() ?? ""}
                          onBlur={(event) => {
                            const next = event.currentTarget.value.trim();
                            setRenaming(null);
                            if (next && next !== event.currentTarget.defaultValue) onRename(session, next);
                          }}
                          onKeyDown={(event) => {
                            if (isImeKey(event.nativeEvent)) return;
                            if (event.key !== "Enter" && event.key !== "Escape") return;
                            event.preventDefault();
                            event.stopPropagation();
                            if (event.key === "Escape") event.currentTarget.value = event.currentTarget.defaultValue;
                            searchRef.current?.focus();
                          }}
                          className="h-6 min-w-0 flex-1 rounded-sm border border-focus-border bg-background px-1.5 text-sm text-text outline-none"
                        />
                      </div>
                    );
                  }
                  return (
                    <div key={session.id} className="group flex items-center gap-0.5">
                      <Tooltip interactive content={title} side="top" className="min-w-0 flex-1 cursor-default">
                        <MenuItem type="button" data-side-chat-nav onClick={() => { setOpen(false); onSelect(session.id); }}>
                          <span className="flex min-w-0 items-center gap-2">
                            {session.busy ? <Spinner /> : <MessagesSquare size={14} className="shrink-0" />}
                            <span className="truncate">{title}</span>
                          </span>
                          <span className="shrink-0 text-xs text-muted">{timeAgo(session.updatedAt)}</span>
                        </MenuItem>
                      </Tooltip>
                      <SideChatMenu
                        title={title}
                        onRename={() => setRenaming(session.id)}
                        onDelete={() => onDelete(session)}
                      />
                    </div>
                  );
                })}
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
    </DirectionProvider>
  );
}

function SideChatMenu({ title, onRename, onDelete }: {
  title: string;
  onRename: () => void;
  onDelete: () => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const item = <MenuItem size="compact" className="data-highlighted:bg-surface" />;
  const acted = useRef(false);
  const act = (action: () => void) => () => {
    acted.current = true;
    action();
  };
  return (
    <Menu.Root modal={false} onOpenChange={(next) => { if (next) acted.current = false; }}>
      <Menu.Trigger
        render={<IconButton type="button" size="small" className="shrink-0 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 data-popup-open:opacity-100 [@media(hover:none)]:opacity-100" />}
        aria-label={m.side_chat_options({ title })}
      >
        <Ellipsis size={14} aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-70" positionMethod="fixed" align="end" sideOffset={4} collisionPadding={8}>
          <Menu.Popup aria-label={title} finalFocus={() => !acted.current} className="option-menu min-w-36 max-h-(--available-height) overflow-y-auto rounded-md border border-border bg-background p-1 shadow-menu outline-none">
            <Menu.Item nativeButton render={item} onClick={act(onRename)}>{m.chat_panel_rename()}</Menu.Item>
            <Menu.Separator className="my-1 border-t border-border" />
            <Menu.Item nativeButton render={<MenuItem size="compact" danger className="data-highlighted:bg-surface" />} onClick={act(onDelete)}>{m.chat_delete_forever()}</Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
