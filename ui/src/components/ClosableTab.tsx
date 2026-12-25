import { ContextMenu } from "@base-ui/react/context-menu";
import { useContext, useRef } from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { formatForDisplay, type Hotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "../hotkeys";
import type { SplitSide } from "../panelSplits";
import { m } from "../paraglide/messages.js";
import { X } from "lucide-react";
import { MenuItem, MENU_POPUP, MENU_SEPARATOR, openContextMenuFromKeyboard } from "./ui/MenuItem";

const PREVIEW_CLASS_NAME = "italic [&_.tab-label_>_span]:pe-1 [&_.tab-label::after]:pe-1";

export function ClosableTab({
  id,
  tabKey,
  active,
  slot,
  label,
  icon,
  shimmer = false,
  preview = false,
  dirty = false,
  onSelect,
  shortcut,
  onPromote,
  onClose,
  onCloseOthers,
  onCloseAfter,
  onReopen,
  onSplit,
  onMoveToSplit,
}: {
  id: string;
  tabKey: string;
  active: boolean;
  slot?: "gap" | "away";
  label: string;
  icon?: React.ReactNode;
  shimmer?: boolean;
  preview?: boolean;
  dirty?: boolean;
  onSelect?: () => void;
  shortcut?: Hotkey | null;
  onPromote: () => void;
  onClose: () => void;
  onCloseOthers?: () => void;
  onCloseAfter?: () => void;
  onReopen?: () => void;
  onSplit?: (side: SplitSide) => void;
  onMoveToSplit?: () => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const acted = useRef(false);

  const title = preview ? m.tab_preview_title({ label, shortcut: formatForDisplay(appHotkeys["tab.keepOpen"].hotkey ?? []) }) : label;
  const menuItem = (text: string, action: (() => void) | undefined, hotkey?: Hotkey | null) => (
    <ContextMenu.Item nativeButton disabled={!action} render={<MenuItem size="compact" className="gap-6 data-highlighted:bg-surface data-disabled:bg-transparent data-disabled:opacity-45" />}
      onClick={() => {
        acted.current = action !== onPromote;
        action?.();
      }}>
      <span>{text}</span>
      {hotkey && <kbd className="font-sans text-xs text-subtext" aria-hidden="true">{formatForDisplay(hotkey)}</kbd>}
    </ContextMenu.Item>
  );

  const tab = (
    <button
      id={id}
      data-tab-key={tabKey}
      data-slot={slot}
      data-keyboard-horizontal-item
      className={`tab [&.closable]:max-w-60 [&.closable]:pe-1.5 [&_.tab-label]:grid [&_.tab-label]:grid-cols-[minmax(0,_1fr)] [&_.tab-label]:min-w-0 [&_.tab-label]:overflow-hidden [&_.tab-label_>_span]:[grid-area:1_/_1] [&_.tab-label_>_span]:overflow-hidden [&_.tab-label_>_span]:text-ellipsis [&_.tab-label_>_span]:whitespace-nowrap [&_.tab-label::after]:[grid-area:1_/_1] [&_.tab-label::after]:overflow-hidden [&_.tab-label::after]:text-ellipsis [&_.tab-label::after]:whitespace-nowrap [&_.tab-label::after]:content-[attr(data-label)] [&_.tab-label::after]:invisible [&_.tab-label::after]:font-medium [&_.tab-close]:inline-flex [&_.tab-close]:items-center [&_.tab-close]:justify-center [&_.tab-close]:size-5 [&_.tab-close]:rounded-sm [&_.tab-close]:text-muted [&_.tab-close]:shrink-0 [&_.tab-close:hover]:bg-hover-strong [&.active_.tab-close:hover]:bg-surface [&_.tab-close:hover]:text-text relative inline-flex items-center gap-1 h-8 py-0 px-2 border border-transparent border-b-border rounded-[var(--radius-md)_var(--radius-md)_0_0] text-sm font-normal text-subtext whitespace-nowrap select-none min-w-0 [&:not(.active):hover]:bg-surface [&:hover]:text-text [&:not(.active)_+_.tab:not(.active)::before]:content-[''] [&:not(.active)_+_.tab:not(.active)::before]:absolute [&:not(.active)_+_.tab:not(.active)::before]:top-2.5 [&:not(.active)_+_.tab:not(.active)::before]:bottom-2.5 [&:not(.active)_+_.tab:not(.active)::before]:-start-px [&:not(.active)_+_.tab:not(.active)::before]:w-px [&:not(.active)_+_.tab:not(.active)::before]:bg-border [&.active]:border-border [&.active]:border-b-transparent [&.active]:bg-background [&.active]:text-text [&.active]:font-medium [&.active::after]:content-[''] [&.active::after]:absolute [&.active::after]:end-0 [&.active::after]:-bottom-px [&.active::after]:start-0 [&.active::after]:h-px [&.active::after]:bg-background data-slot:pointer-events-none data-[slot=gap]:opacity-0 data-[slot=away]:absolute data-[slot=away]:opacity-0 data-[slot=closed]:absolute data-[slot=closed]:bottom-0 closable ${active ? "active" : ""} ${preview ? PREVIEW_CLASS_NAME : ""}`}
      onPointerDown={({ button, ctrlKey, pointerType, target }) => {
        const closing = target instanceof Element && target.closest(".tab-close");
        if (!closing && button === 0 && !ctrlKey && pointerType !== "touch") onSelect?.();
      }}
      onClick={onSelect}
      onDoubleClick={onPromote}
      onMouseDown={(event) => {
        if (event.button === 1) event.preventDefault();
      }}
      onAuxClick={(event) => {
        if (event.button !== 1) return;
        event.preventDefault();
        onClose();
      }}
      title={shortcut ? `${title} (${formatForDisplay(shortcut)})` : title}
      aria-label={
        dirty
          ? m.tab_unsaved_aria({ label })
          : preview
            ? m.tab_preview_aria({ label })
            : label
      }
    >
      {icon}
      <span className="tab-label" data-label={label}>
        <span className={shimmer ? "tool-running-shimmer" : ""}>{label}</span>
      </span>
      {dirty && <span className="tab-dirty size-1.5 rounded-full bg-accent-amber shrink-0" aria-hidden="true" />}
      <span
        role="button"
        className="tab-close"
        title={`${m.closable_tab_close_tab()} (${formatForDisplay(appHotkeys["tab.close"].hotkey ?? [])})`}
        onPointerDown={(event) => event.preventDefault()}
        onClick={(e) => {
          e.stopPropagation();
          onClose();
        }}
      >
        <X size={14} />
      </span>
    </button>
  );

  return (
    <ContextMenu.Root onOpenChange={(open) => { if (open) acted.current = false; }}>
      <ContextMenu.Trigger render={tab} onKeyDown={openContextMenuFromKeyboard} aria-keyshortcuts="Shift+F10 ContextMenu Control+Shift+PageUp Control+Shift+PageDown" />
      <ContextMenu.Portal container={portalContainer}>
        <ContextMenu.Positioner className="z-70" collisionPadding={8}>
          <ContextMenu.Popup aria-label={label} finalFocus={() => !acted.current} className={`${MENU_POPUP} min-w-48 max-h-(--available-height)`}
            onContextMenu={(event) => event.preventDefault()}>
            {preview && menuItem(m.menu_keep_open(), onPromote, appHotkeys["tab.keepOpen"].hotkey)}
            {menuItem(m.tab_reopen_closed(), onReopen, appHotkeys["tab.reopen"].hotkey)}
            <ContextMenu.Separator className={MENU_SEPARATOR} />
            {menuItem(m.tab_split_right(), onSplit && (() => onSplit("right")))}
            {menuItem(m.tab_split_down(), onSplit && (() => onSplit("bottom")))}
            {onMoveToSplit && menuItem(m.tab_move_next_split(), onMoveToSplit)}
            <ContextMenu.Separator className={MENU_SEPARATOR} />
            {menuItem(m.closable_tab_close_tab(), onClose, appHotkeys["tab.close"].hotkey)}
            {menuItem(m.tab_close_others(), onCloseOthers)}
            {menuItem(m.tab_close_after(), onCloseAfter)}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}
