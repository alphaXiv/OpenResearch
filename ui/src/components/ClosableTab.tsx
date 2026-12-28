import { useContext } from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { formatForDisplay, type Hotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "../hotkeys";
import { m } from "../paraglide/messages.js";
import { X } from "lucide-react";

const PREVIEW_CLASS_NAME = "italic [&_.tab-label_>_span]:pe-1 [&_.tab-label::after]:pe-1";

export function ClosableTab({
  active,
  label,
  icon,
  shimmer = false,
  preview = false,
  dirty = false,
  onSelect,
  shortcut,
  onPromote,
  onClose,
}: {
  active: boolean;
  label: string;
  icon?: React.ReactNode;
  shimmer?: boolean;
  preview?: boolean;
  dirty?: boolean;
  onSelect: () => void;
  shortcut?: Hotkey | null;
  onPromote?: () => void;
  onClose: () => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const title = preview ? m.tab_preview_title({ label, shortcut: formatForDisplay(appHotkeys["tab.keepOpen"].hotkey ?? []) }) : label;

  return (
    <button
      id={active ? elementId("active-workspace-tab") : undefined}
      data-keyboard-horizontal-item
      aria-current={active ? "page" : undefined}
      className={`tab closable relative inline-flex h-8 min-w-0 max-w-60 items-center gap-1 rounded-md border ps-2.5 pe-1 text-menu whitespace-nowrap select-none focus-visible:outline-2 focus-visible:outline-focus focus-visible:-outline-offset-2 ${active ? "active border-border-variant bg-surface-bright font-medium text-text shadow-hairline" : "border-transparent text-subtext hover:bg-panel hover:text-text"} ${preview ? PREVIEW_CLASS_NAME : ""}`}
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
      <span className="tab-label grid min-w-0 grid-cols-[minmax(0,1fr)] overflow-hidden after:invisible after:col-start-1 after:row-start-1 after:truncate after:font-medium after:content-[attr(data-label)]" data-label={label}>
        <span className={`col-start-1 row-start-1 truncate ${shimmer ? "tool-running-shimmer" : ""}`}>{label}</span>
      </span>
      {dirty && <span className="tab-dirty size-1.5 rounded-full bg-accent-amber shrink-0" aria-hidden="true" />}
      <span
        role="button"
        className="tab-close inline-flex size-6 shrink-0 items-center justify-center rounded-sm text-subtext hover:bg-hover-strong hover:text-text"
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
}
