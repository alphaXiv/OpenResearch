import { useContext, useEffect, useRef, useState } from "react";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Menu } from "@base-ui/react/menu";
import {
  ChevronDown,
  ChevronRight,
  Folder,
  FolderPlus,
  MessagesSquare,
  MoreHorizontal,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  X,
} from "lucide-react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { fmtNumber } from "../i18n";
import { m } from "../paraglide/messages.js";
import {
  type ChatTabGroup,
} from "../tabGroups";
import { IconButton, MenuItem, Tooltip } from "./ui";

const SIDE_CHAT_DRAG_MIME = "application/x-openresearch-side-chat";

export interface SideChatRailItem {
  key: string;
  sessionId: string | null;
  title: string;
  busy: boolean;
  active: boolean;
}

export function SideChatTabRail({
  items,
  groups,
  collapsed,
  onToggleRail,
  onSelect,
  onClose,
  onNewSideChat,
  onCreateGroup,
  onToggleGroupCollapse,
  onRenameGroup,
  onUngroup,
  onAssignToGroup,
  onRemoveFromGroup,
}: {
  items: readonly SideChatRailItem[];
  groups: readonly ChatTabGroup[];
  collapsed: boolean;
  onToggleRail: () => void;
  onSelect: (sessionId: string | null) => void;
  onClose: (sessionId: string | null) => void;
  onNewSideChat: (groupId?: string) => void;
  onCreateGroup: (tabKey?: string) => void;
  onToggleGroupCollapse: (groupId: string) => void;
  onRenameGroup: (groupId: string, name: string) => void;
  onUngroup: (groupId: string) => void;
  onAssignToGroup: (tabKey: string, groupId: string) => void;
  onRemoveFromGroup: (tabKey: string) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [draftName, setDraftName] = useState("");
  const [groupMenu, setGroupMenu] = useState<{ group: ChatTabGroup; x: number; y: number } | null>(null);
  const [itemMenu, setItemMenu] = useState<{ item: SideChatRailItem; x: number; y: number } | null>(null);
  const [dragOverTarget, setDragOverTarget] = useState<string | null>(null);
  const renameInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!editingGroupId) return;
    renameInputRef.current?.focus();
    renameInputRef.current?.select();
  }, [editingGroupId]);

  if (collapsed) {
    return (
      <div className="flex w-10 shrink-0 flex-col items-center gap-1 border-e border-border-variant bg-background py-2">
        <Tooltip side="end" content={m.side_chat_open()}>
          <IconButton size="small" aria-label={m.side_chat_open()} onClick={onToggleRail}>
            <PanelLeftOpen size={15} />
          </IconButton>
        </Tooltip>
        <Tooltip side="end" content={m.chat_panel_new_chat()}>
          <IconButton size="small" aria-label={m.chat_panel_new_chat()} onClick={() => onNewSideChat()}>
            <Plus size={15} />
          </IconButton>
        </Tooltip>
        <div className="my-1 h-px w-5 bg-border-variant" />
        <div className="flex flex-1 flex-col items-center gap-1 overflow-y-auto py-0.5">
          {items.map((item) => {
            return (
              <Tooltip key={item.key} side="end" content={item.title}>
                <button
                  type="button"
                  onClick={() => onSelect(item.sessionId)}
                  className={`relative flex h-7 w-7 items-center justify-center rounded-md transition-colors ${
                    item.active ? "bg-panel text-text" : "text-subtext hover:bg-surface hover:text-text"
                  }`}
                >
                  <MessagesSquare size={14} className={item.busy ? "tool-running-shimmer" : ""} />
                </button>
              </Tooltip>
            );
          })}
        </div>
      </div>
    );
  }

  const itemByKey = new Map(items.map((item) => [item.key, item] as const));
  const groupedKeys = new Set<string>();
  const renderedGroups = groups.map((group) => {
    const members = group.tabKeys.map((key) => itemByKey.get(key)).filter((item): item is SideChatRailItem => Boolean(item));
    members.forEach((item) => groupedKeys.add(item.key));
    return { group, members };
  });
  const ungroupedItems = items.filter((item) => !groupedKeys.has(item.key));

  const renderChatRow = (item: SideChatRailItem) => (
    <div
      key={item.key}
      draggable
      onDragStart={(event) => {
        event.dataTransfer.setData(SIDE_CHAT_DRAG_MIME, item.key);
        event.dataTransfer.effectAllowed = "move";
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        setItemMenu({ item, x: event.clientX, y: event.clientY });
      }}
      onClick={() => onSelect(item.sessionId)}
      className={`group/side-item flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2 text-xs transition-colors select-none ${
        item.active
          ? "bg-panel font-medium text-text"
          : "text-subtext hover:bg-surface hover:text-text"
      }`}
    >
      <span className={`min-w-0 flex-1 truncate ${item.busy ? "tool-running-shimmer" : ""}`}>
        {item.title}
      </span>
      <button
        type="button"
        aria-label={m.closable_tab_close_tab()}
        onClick={(event) => {
          event.stopPropagation();
          onClose(item.sessionId);
        }}
        className="flex h-4 w-4 shrink-0 items-center justify-center rounded-sm text-muted opacity-0 transition-opacity hover:bg-hover-strong hover:text-text group-hover/side-item:opacity-100"
      >
        <X size={11} />
      </button>
    </div>
  );

  const menuItem = <MenuItem size="compact" className="data-highlighted:bg-surface" />;
  const menuActiveGroup = itemMenu ? groups.find((g) => g.tabKeys.includes(itemMenu.item.key)) : undefined;
  const otherGroups = itemMenu ? groups.filter((g) => g.id !== menuActiveGroup?.id) : [];

  return (
    <aside className="side-chat-rail flex w-50 shrink-0 flex-col border-e border-border-variant bg-background select-none">
      <div className="flex h-9 shrink-0 items-center justify-between gap-1 px-2.5">
        <span className="truncate text-xs font-medium text-subtext">{m.side_chat_open()}</span>
        <div className="flex items-center gap-0.5 text-subtext">
          <Tooltip content={m.sidebar_tab_group_new()}>
            <IconButton size="small" aria-label={m.sidebar_tab_group_new()} onClick={() => onCreateGroup()}>
              <FolderPlus size={14} />
            </IconButton>
          </Tooltip>
          <Tooltip content={m.chat_panel_new_chat()}>
            <IconButton size="small" aria-label={m.chat_panel_new_chat()} onClick={() => onNewSideChat()}>
              <Plus size={14} />
            </IconButton>
          </Tooltip>
          <Tooltip content={m.app_close_panel()}>
            <IconButton size="small" aria-label={m.app_close_panel()} onClick={onToggleRail}>
              <PanelLeftClose size={14} />
            </IconButton>
          </Tooltip>
        </div>
      </div>

      <div className="flex flex-1 flex-col gap-1.5 overflow-y-auto px-2 pb-2">
        {renderedGroups.map(({ group, members }) => {
          const isEditing = editingGroupId === group.id;
          const displayName = group.name.trim() || m.sidebar_tab_group_untitled();
          const isDragTarget = dragOverTarget === group.id;
          const expanded = !group.collapsed && members.length > 0;

          return (
            <div
              key={group.id}
              onDragOver={(event) => {
                if (event.dataTransfer.types.includes(SIDE_CHAT_DRAG_MIME)) {
                  event.preventDefault();
                  event.dataTransfer.dropEffect = "move";
                  if (dragOverTarget !== group.id) setDragOverTarget(group.id);
                }
              }}
              onDragLeave={() => {
                if (dragOverTarget === group.id) setDragOverTarget(null);
              }}
              onDrop={(event) => {
                setDragOverTarget(null);
                const tabKey = event.dataTransfer.getData(SIDE_CHAT_DRAG_MIME);
                if (tabKey) {
                  event.preventDefault();
                  onAssignToGroup(tabKey, group.id);
                }
              }}
              className={`rounded-md transition-colors ${isDragTarget ? "bg-surface" : ""}`}
            >
              <div
                className="group/group-head flex h-7 items-center justify-between gap-1 px-0.5"
                onContextMenu={(event) => {
                  event.preventDefault();
                  event.stopPropagation();
                  setGroupMenu({ group, x: event.clientX, y: event.clientY });
                }}
              >
                {isEditing ? (
                  <input
                    ref={renameInputRef}
                    value={draftName}
                    onChange={(event) => setDraftName(event.target.value)}
                    onBlur={() => {
                      setEditingGroupId(null);
                      const trimmed = draftName.trim();
                      if (trimmed !== group.name) onRenameGroup(group.id, trimmed);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        setEditingGroupId(null);
                        const trimmed = draftName.trim();
                        if (trimmed !== group.name) onRenameGroup(group.id, trimmed);
                      } else if (event.key === "Escape") {
                        event.preventDefault();
                        setEditingGroupId(null);
                      }
                    }}
                    className="h-5.5 min-w-0 flex-1 rounded-md border border-border bg-background px-2 text-xs font-medium text-text outline-none"
                  />
                ) : (
                  <button
                    type="button"
                    aria-expanded={!group.collapsed}
                    onClick={() => onToggleGroupCollapse(group.id)}
                    onDoubleClick={(event) => {
                      event.stopPropagation();
                      setDraftName(group.name);
                      setEditingGroupId(group.id);
                    }}
                    className="inline-flex h-6 max-w-full min-w-0 items-center gap-1.5 rounded-md px-1.5 text-xs font-medium text-subtext transition-colors hover:bg-surface hover:text-text"
                  >
                    <Folder size={13} className="shrink-0 text-muted" />
                    <span className="truncate">{displayName}</span>
                    {group.collapsed && members.length > 0 && (
                      <span className="shrink-0 text-muted tabular-nums">
                        {fmtNumber(members.length)}
                      </span>
                    )}
                    {group.collapsed ? (
                      <ChevronRight size={11} className="shrink-0 text-muted" />
                    ) : (
                      <ChevronDown size={11} className="shrink-0 text-muted" />
                    )}
                  </button>
                )}

                <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover/group-head:opacity-100 group-focus-within/group-head:opacity-100">
                  <button
                    type="button"
                    aria-label={m.sidebar_tab_group_new_chat()}
                    onClick={(event) => {
                      event.stopPropagation();
                      onNewSideChat(group.id);
                    }}
                    className="flex h-5 w-5 items-center justify-center rounded-sm text-muted hover:bg-surface hover:text-text"
                  >
                    <Plus size={12} />
                  </button>
                  <button
                    type="button"
                    aria-label={displayName}
                    onClick={(event) => {
                      event.stopPropagation();
                      const rect = event.currentTarget.getBoundingClientRect();
                      setGroupMenu({ group, x: rect.left, y: rect.bottom + 4 });
                    }}
                    className="flex h-5 w-5 items-center justify-center rounded-sm text-muted hover:bg-surface hover:text-text"
                  >
                    <MoreHorizontal size={12} />
                  </button>
                </div>
              </div>

              {expanded && (
                <div className="mt-0.5 flex flex-col gap-0.5 ps-3">
                  {members.map((item) => renderChatRow(item))}
                </div>
              )}
            </div>
          );
        })}

        <div
          className={`flex flex-1 flex-col gap-0.5 rounded-md pt-0.5 transition-colors ${
            dragOverTarget === "ungrouped" ? "bg-surface" : ""
          }`}
          onDragOver={(event) => {
            if (event.dataTransfer.types.includes(SIDE_CHAT_DRAG_MIME)) {
              event.preventDefault();
              event.dataTransfer.dropEffect = "move";
              if (dragOverTarget !== "ungrouped") setDragOverTarget("ungrouped");
            }
          }}
          onDragLeave={() => {
            if (dragOverTarget === "ungrouped") setDragOverTarget(null);
          }}
          onDrop={(event) => {
            setDragOverTarget(null);
            const tabKey = event.dataTransfer.getData(SIDE_CHAT_DRAG_MIME);
            if (tabKey) {
              event.preventDefault();
              onRemoveFromGroup(tabKey);
            }
          }}
        >
          {ungroupedItems.map((item) => renderChatRow(item))}
        </div>
      </div>

      {groupMenu && (
        <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
          <Menu.Root open modal={false} onOpenChange={(open) => { if (!open) setGroupMenu(null); }}>
            <Menu.Portal container={portalContainer}>
              <Menu.Positioner
                positionMethod="fixed"
                anchor={{ getBoundingClientRect: () => new DOMRect(groupMenu.x, groupMenu.y, 0, 0) }}
                side="bottom"
                align="start"
                collisionPadding={8}
                className="z-100"
              >
                <Menu.Popup
                  aria-label={groupMenu.group.name || m.sidebar_tab_group_untitled()}
                  className="option-menu min-w-44 rounded-md border border-border bg-background p-1 shadow-menu outline-none"
                  onClick={(event) => event.stopPropagation()}
                  onContextMenu={(event) => event.preventDefault()}
                >
                  <Menu.Item
                    nativeButton
                    render={menuItem}
                    onClick={() => {
                      setDraftName(groupMenu.group.name);
                      setEditingGroupId(groupMenu.group.id);
                    }}
                  >
                    {m.sidebar_tab_group_rename()}
                  </Menu.Item>
                  <Menu.Item nativeButton render={menuItem} onClick={() => onNewSideChat(groupMenu.group.id)}>
                    {m.sidebar_tab_group_new_chat()}
                  </Menu.Item>
                  <Menu.Separator className="my-1 border-t border-border" />
                  <Menu.Item
                    nativeButton
                    render={<MenuItem size="compact" danger className="data-highlighted:bg-surface" />}
                    onClick={() => onUngroup(groupMenu.group.id)}
                  >
                    {m.sidebar_tab_group_ungroup()}
                  </Menu.Item>
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        </DirectionProvider>
      )}

      {itemMenu && (
        <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
          <Menu.Root open modal={false} onOpenChange={(open) => { if (!open) setItemMenu(null); }}>
            <Menu.Portal container={portalContainer}>
              <Menu.Positioner
                positionMethod="fixed"
                anchor={{ getBoundingClientRect: () => new DOMRect(itemMenu.x, itemMenu.y, 0, 0) }}
                side="bottom"
                align="start"
                collisionPadding={8}
                className="z-100"
              >
                <Menu.Popup
                  aria-label={itemMenu.item.title}
                  className="option-menu min-w-44 rounded-md border border-border bg-background p-1 shadow-menu outline-none"
                  onClick={(event) => event.stopPropagation()}
                  onContextMenu={(event) => event.preventDefault()}
                >
                  <Menu.Item nativeButton render={menuItem} onClick={() => onCreateGroup(itemMenu.item.key)}>
                    {m.sidebar_tab_group_add_to_new()}
                  </Menu.Item>
                  {otherGroups.map((group) => {
                    const name = group.name.trim() || m.sidebar_tab_group_untitled();
                    return (
                      <Menu.Item
                        key={group.id}
                        nativeButton
                        render={menuItem}
                        onClick={() => onAssignToGroup(itemMenu.item.key, group.id)}
                      >
                        <span className="inline-flex items-center gap-2 truncate">
                          <Folder size={12} className="shrink-0 text-muted" />
                          <span className="truncate">{m.sidebar_tab_group_move_to({ name })}</span>
                        </span>
                      </Menu.Item>
                    );
                  })}
                  {menuActiveGroup && (
                    <Menu.Item nativeButton render={menuItem} onClick={() => onRemoveFromGroup(itemMenu.item.key)}>
                      {m.sidebar_tab_group_remove()}
                    </Menu.Item>
                  )}
                  <Menu.Separator className="my-1 border-t border-border" />
                  <Menu.Item
                    nativeButton
                    render={<MenuItem size="compact" danger className="data-highlighted:bg-surface" />}
                    onClick={() => onClose(itemMenu.item.sessionId)}
                  >
                    {m.closable_tab_close_tab()}
                  </Menu.Item>
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        </DirectionProvider>
      )}
    </aside>
  );
}
