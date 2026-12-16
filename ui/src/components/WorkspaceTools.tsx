import { useWorkspace } from "../workspace";
import { EscapeScope } from "./EscapeScope";
import { type ChatSession, type WorkspacePane, timeAgo } from "../api";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronDown, ChevronRight, Ellipsis, FlaskConical, FolderOpen, Package, Cpu, MessagesSquare, Plus, Search, Terminal, type LucideIcon } from "lucide-react";
import { Menu } from "@base-ui/react/menu";
import { DirectionProvider } from "@base-ui/react/direction-provider";

import { m } from "../paraglide/messages.js";
import { IconButton, MENU_POPUP, MENU_SEPARATOR, MenuItem, Spinner, Tooltip } from "./ui";
import { usePopover } from "./ModelPicker";
import { formatForDisplay, useHotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "../hotkeys";

type WorkspaceTool = { id: Extract<WorkspacePane, "search" | "files" | "artifacts" | "experiments" | "terminal" | "side_chat" | "compute">; label: string; Icon: LucideIcon; menuKey?: string; onClick: () => void; shortcut?: Parameters<typeof formatForDisplay>[0] | null; pressed?: boolean };

export function WorkspaceTools({ placement, panelOpen, activeView, sessionId, onCompute, onFiles, onTerminal, findOpen, onFind, onArtifacts, onExperiments, onSideChat, sessions, onSelectSideChat, onRenameSideChat, onDeleteSideChat }: {
  placement: "corner" | "tabs";
  panelOpen?: boolean;
  activeView: "files" | "artifacts" | "experiments" | "terminal" | null;
  sessionId: string | null;
  onCompute: () => void;
  onFiles: () => void;
  onTerminal: () => void;
  findOpen: boolean;
  onFind: () => void;
  onArtifacts: () => void;
  onExperiments: () => void;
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
  const selectSideChat = opened("side_chat", onSelectSideChat);
  const sideChats = sessionId ? sessions.filter((session) => session.sideParentSessionId === sessionId && !session.delegate)
    .sort((a, b) => b.updatedAt - a.updatedAt || a.id.localeCompare(b.id)) : [];

  const tools: WorkspaceTool[] = [
    { id: "terminal", label: m.workspace_terminal(), Icon: Terminal, menuKey: "T", onClick: opened("terminal", onTerminal), shortcut: appHotkeys["terminal.open"].hotkey, pressed: activeView === "terminal" },
    { id: "files", label: m.app_files(), Icon: FolderOpen, menuKey: "F", onClick: opened("files", onFiles), shortcut: appHotkeys["files.open"].hotkey, pressed: activeView === "files" },
    { id: "artifacts", label: m.app_artifacts(), Icon: Package, menuKey: "A", onClick: opened("artifacts", onArtifacts), shortcut: appHotkeys["artifacts.open"].hotkey, pressed: activeView === "artifacts" },
    { id: "experiments", label: m.app_experiments(), Icon: FlaskConical, menuKey: "E", onClick: opened("experiments", onExperiments), shortcut: appHotkeys["experiments.open"].hotkey, pressed: activeView === "experiments" },
    ...(sideChat ? [{ id: "side_chat" as const, label: m.side_chat_new(), Icon: MessagesSquare, menuKey: "S", onClick: sideChat }] : []),
    { id: "compute", label: m.workspace_default_compute(), Icon: Cpu, menuKey: "C", onClick: opened("compute", onCompute), shortcut: appHotkeys["compute.open"].hotkey },
  ];

  if (placement === "tabs") return <WorkspaceAddMenu compact tools={tools} sideChats={sideChats} onSelectSideChat={selectSideChat} />;
  const search: WorkspaceTool = { id: "search", label: m.chat_search_title(), Icon: Search, onClick: opened("search", onFind), pressed: findOpen };
  const mobileTools = [search, ...(["files", "artifacts", "experiments", "terminal"] as const).flatMap((id) => tools.filter((tool) => tool.id === id))];
  return (
    <>
    <nav aria-label={m.workspace_tools_heading()} className="workspace-mobile-nav hidden">
      {mobileTools.map(({ id, label, Icon, onClick, pressed }) => (
        <button key={id} type="button" aria-pressed={pressed} onClick={onClick}>
          <Icon size={20} aria-hidden="true" />
          <span>{label}</span>
        </button>
      ))}
      {sideChat && <SideChatPicker sideChats={sideChats} onSelect={selectSideChat} onCreate={sideChat} onRename={onRenameSideChat} onDelete={onDeleteSideChat} />}
    </nav>
    {!panelOpen && (
      <div className="workspace-tools absolute end-1.5 top-1.5 mac-titlebar:end-2 mac-titlebar:top-2 z-30">
        <WorkspaceAddMenu tools={tools} sideChats={sideChats} onSelectSideChat={selectSideChat} />
      </div>
    )}
    </>
  );
}

function WorkspaceAddMenu({ tools, sideChats, onSelectSideChat, compact = false }: { tools: WorkspaceTool[]; sideChats: ChatSession[]; onSelectSideChat: (sessionId: string) => void; compact?: boolean }) {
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
  const item = <MenuItem className="data-highlighted:bg-surface" />;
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
              onKeyDownCapture={(event) => {
                const owner = event.target instanceof Element ? event.target.closest("[role=menu]") : null;
                if (!owner || owner === event.currentTarget) runMenuKey(event);
              }}
              className="w-60 max-w-[calc(100vw-1rem)] rounded-lg border border-border bg-background p-1.5 shadow-dropdown outline-none">
              {tools.map(({ id, label: toolLabel, Icon, menuKey, onClick, shortcut }) => (
                <Menu.Item key={id} nativeButton render={item} aria-keyshortcuts={menuKey?.toLowerCase()} onClick={onClick}
                  data-tip={shortcut ? formatForDisplay(shortcut) : undefined}>
                  <span className="flex min-w-0 items-center gap-3"><Icon size={16} className="shrink-0" aria-hidden="true" /><span className="truncate">{toolLabel}</span></span>
                  <kbd className="flex h-5 min-w-5 shrink-0 items-center justify-center rounded-sm bg-surface px-1 font-sans text-xs text-subtext" aria-hidden="true">{menuKey}</kbd>
                </Menu.Item>
              ))}
              {sideChats.length > 0 && (
                <>
                  <Menu.Separator className={MENU_SEPARATOR} />
                  <Menu.SubmenuRoot>
                    <Menu.SubmenuTrigger delay={0} nativeButton render={item}>
                      <span className="flex min-w-0 items-center gap-3"><MessagesSquare size={16} className="shrink-0" aria-hidden="true" /><span className="truncate">{m.side_chat_list({ count: sideChats.length })}</span></span>
                      <ChevronRight size={14} aria-hidden="true" className="shrink-0 text-muted rtl:rotate-180" />
                    </Menu.SubmenuTrigger>
                    <Menu.Portal container={portalContainer}>
                      <Menu.Positioner className="z-70" alignOffset={-6} collisionPadding={8} positionMethod="fixed">
                        <Menu.Popup aria-label={m.side_chat_list({ count: sideChats.length })} className={`${MENU_POPUP} w-72 max-w-[calc(100vw-1rem)] max-h-[min(384px,var(--available-height))] p-1.5`}>
                          {sideChats.map((session) => {
                            const title = session.title?.trim() || m.side_chat_untitled();
                            return (
                              <Menu.Item key={session.id} nativeButton render={item} data-tip={title} onClick={() => onSelectSideChat(session.id)}>
                                <span className="flex min-w-0 items-center gap-2">
                                  {session.busy ? <Spinner /> : <MessagesSquare size={14} className="shrink-0" aria-hidden="true" />}
                                  <span className="truncate">{title}</span>
                                </span>
                                <span className="shrink-0 text-xs text-muted">{timeAgo(session.updatedAt)}</span>
                              </Menu.Item>
                            );
                          })}
                        </Menu.Popup>
                      </Menu.Positioner>
                    </Menu.Portal>
                  </Menu.SubmenuRoot>
                </>
              )}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </DirectionProvider>
  );
}

function SideChatPicker({ sideChats: children, onSelect, onCreate, onRename, onDelete }: {
  sideChats: ChatSession[];
  onSelect: (sessionId: string) => void;
  onCreate: () => void;
  onRename: (session: ChatSession, title: string) => void;
  onDelete: (session: ChatSession) => void;
}) {
  const [renaming, setRenaming] = useState<{ id: string; draft: string } | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const { open, setOpen, ref } = usePopover(triggerRef);
  const [filter, setFilter] = useState("");
  const visible = children.filter((session) => (session.title?.trim() || m.side_chat_untitled()).toLowerCase().includes(filter.trim().toLowerCase()));

  useEffect(() => () => clearTimeout(closeTimer.current), []);
  useLayoutEffect(() => {
    if (!open) return;
    const position = () => {
      if (!panelRef.current) return;
      const available = (triggerRef.current?.getBoundingClientRect().top ?? 0) - 12;
      panelRef.current.style.maxHeight = `${Math.max(0, Math.min(384, available))}px`;
    };
    position();
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    return () => {
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
    };
  }, [open]);

  const openPicker = () => {
    clearTimeout(closeTimer.current);
    setFilter("");
    setOpen(true);
    requestAnimationFrame(() => (panelRef.current?.querySelector<HTMLElement>("input") ?? panelRef.current?.querySelector<HTMLElement>("button"))?.focus());
  };
  const closePicker = () => {
    setOpen(false);
    triggerRef.current?.focus();
  };
  const triggerProps = {
    ref: triggerRef,
    type: "button" as const,
    "aria-label": m.side_chat_open(),
    "data-keyboard-item": true,
    "data-keyboard-horizontal-item": true,
    onClick: () => { closePicker(); onCreate(); },
    onKeyDown: (event: React.KeyboardEvent<HTMLButtonElement>) => {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        openPicker();
      }
    },
  };

  return (
    <div ref={ref} className="workspace-side-chats relative inline-flex items-center"
      onPointerEnter={(event) => {
        if (event.pointerType !== "mouse") return;
        clearTimeout(closeTimer.current);
        if (!open) {
          setFilter("");
          setOpen(true);
        }
      }}
      onPointerLeave={() => {
        closeTimer.current = setTimeout(() => {
          if (!panelRef.current?.contains(document.activeElement)) setOpen(false);
        }, 150);
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false);
      }}>
      <button {...triggerProps} className="w-full min-w-0">
        <MessagesSquare size={20} aria-hidden="true" />
        <span>{m.side_chat_open()}</span>
      </button>
      {children.length > 0 && (
        <IconButton type="button" size="small" active={open} className="text-text"
          aria-label={m.side_chat_list({ count: children.length })} aria-haspopup="dialog" aria-expanded={open}
          data-keyboard-item data-keyboard-horizontal-item onClick={openPicker}>
          <ChevronDown size={14} />
        </IconButton>
      )}
      {open && (
        <div ref={panelRef} role="dialog" aria-label={m.side_chat_list({ count: children.length })}
          className="absolute end-0 bottom-[calc(100%_+_4px)] z-50 flex w-80 max-w-[calc(100vw-1rem)] flex-col overflow-hidden rounded-lg border border-border bg-background p-1.5 shadow-menu">
          <div className="flex shrink-0 items-center justify-between gap-2 px-2">
            <span className="text-sm font-medium text-text">{m.side_chat_list({ count: children.length })}</span>
            {children.length > 0 && (
              <Tooltip interactive content={m.side_chat_new()} className="shrink-0 cursor-default">
                <IconButton type="button" size="small" aria-label={m.side_chat_new()} onClick={() => { closePicker(); onCreate(); }}>
                  <Plus size={16} />
                </IconButton>
              </Tooltip>
            )}
          </div>
          {children.length > 0 ? (
            <>
              <input aria-label={m.side_chat_search()} placeholder={m.side_chat_search()} value={filter} onChange={(event) => setFilter(event.target.value)} onKeyDown={(event) => {
                  if (event.key === "ArrowDown") {
                    event.preventDefault();
                    panelRef.current?.querySelector<HTMLElement>("[data-side-chat-result]")?.focus();
                  }
                }}
                className="mb-1 w-full shrink-0 border-b border-border bg-background px-2 py-1.5 text-sm text-text outline-none focus-visible:outline-2 focus-visible:outline-focus" />
              <div className="min-h-0 overflow-y-auto" onKeyDown={(event) => {
                if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("[data-side-chat-result]"));
                const index = buttons.findIndex((button) => button === document.activeElement);
                if (index < 0) return;
                event.preventDefault();
                if (event.key === "ArrowUp" && index === 0) panelRef.current?.querySelector("input")?.focus();
                else buttons[Math.max(0, Math.min(buttons.length - 1, index + (event.key === "ArrowDown" ? 1 : -1)))]?.focus();
              }}>
                {visible.length === 0 && <div className="px-2 py-2 text-sm text-subtext" role="status">{m.onboarding_not_found()}</div>}
                {visible.map((session) => {
                  const title = session.title?.trim() || m.side_chat_untitled();
                  if (renaming?.id === session.id) {
                    const commit = () => {
                      const next = renaming.draft.trim();
                      setRenaming(null);
                      if (next && next !== (session.title?.trim() || "")) onRename(session, next);
                    };
                    return (
                      <div key={session.id} className="flex min-h-8 items-center gap-2 px-2">
                        <MessagesSquare size={14} className="shrink-0 text-text" />
                        <input
                          autoFocus
                          onFocus={(event) => event.currentTarget.select()}
                          aria-label={m.side_chat_title()}
                          value={renaming.draft}
                          onChange={(event) => setRenaming({ id: session.id, draft: event.target.value })}
                          onBlur={commit}
                          onKeyDown={(event) => {
                            if (event.key === "Enter" && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229) {
                              event.preventDefault();
                              commit();
                            }
                          }}
                          className="h-6 min-w-0 flex-1 rounded-sm border border-focus-border bg-background px-1.5 text-sm text-text outline-none"
                        />
                        <EscapeScope onEscape={() => setRenaming(null)} />
                      </div>
                    );
                  }
                  return (
                    <div key={session.id} className={`group flex items-center gap-0.5${menuFor === session.id ? " menu-open" : ""}`}>
                      <Tooltip interactive content={title} side="top" className="min-w-0 flex-1 cursor-default">
                        <MenuItem type="button" data-side-chat-result onClick={() => { closePicker(); onSelect(session.id); }}>
                          <span className="flex min-w-0 items-center gap-2">
                            {session.busy ? <Spinner /> : <MessagesSquare size={14} className="shrink-0" />}
                            <span className="truncate">{title}</span>
                          </span>
                          <span className="shrink-0 text-xs text-muted">{timeAgo(session.updatedAt)}</span>
                        </MenuItem>
                      </Tooltip>
                      <SideChatMenu
                        title={title}
                        container={panelRef}
                        open={menuFor === session.id}
                        onOpenChange={(next) => setMenuFor(next ? session.id : null)}
                        onRename={() => setRenaming({ id: session.id, draft: session.title?.trim() || "" })}
                        onDelete={() => onDelete(session)}
                      />
                    </div>
                  );
                })}
              </div>
            </>
          ) : (
            <MenuItem type="button" onClick={() => { closePicker(); onCreate(); }}>
              <span className="flex items-center gap-2"><Plus size={14} />{m.side_chat_new()}</span>
            </MenuItem>
          )}
        </div>
      )}
      <EscapeScope enabled={open} onEscape={() => { setOpen(false); triggerRef.current?.focus(); }} />
    </div>
  );
}

function SideChatMenu({ title, container, open, onOpenChange, onRename, onDelete }: {
  title: string;
  container: React.RefObject<HTMLDivElement | null>;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRename: () => void;
  onDelete: () => void;
}) {
  const item = <MenuItem size="compact" className="data-highlighted:bg-surface" />;
  const acted = useRef(false);
  const act = (action: () => void) => () => {
    acted.current = true;
    action();
  };
  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root open={open} modal={false} onOpenChange={(next) => {
        if (next) acted.current = false;
        onOpenChange(next);
      }}>
        <Menu.Trigger
          render={<IconButton type="button" size="small" className="shrink-0 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 group-[.menu-open]:opacity-100 [@media(hover:none)]:opacity-100" />}
          aria-label={m.side_chat_options({ title })}
        >
          <Ellipsis size={14} aria-hidden="true" />
        </Menu.Trigger>
        <Menu.Portal container={container}>
          <Menu.Positioner className="z-70" positionMethod="fixed" align="end" sideOffset={4} collisionPadding={8}>
            <Menu.Popup aria-label={title} finalFocus={() => !acted.current} className="option-menu min-w-36 max-h-(--available-height) overflow-y-auto rounded-md border border-border bg-background p-1 shadow-menu outline-none">
              <Menu.Item nativeButton render={item} onClick={act(onRename)}>{m.chat_panel_rename()}</Menu.Item>
              <Menu.Separator className="my-1 border-t border-border" />
              <Menu.Item nativeButton render={<MenuItem size="compact" danger className="data-highlighted:bg-surface" />} onClick={act(onDelete)}>{m.chat_delete_forever()}</Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </DirectionProvider>
  );
}
