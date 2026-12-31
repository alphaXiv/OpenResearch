import { ChevronRight } from "lucide-react";
import { fmtNumber } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { sidebarRowHeight, type SidebarRow } from "@/utils/sidebarLayout";

export function SidebarSectionRow({ row, index, onToggle, onFocus, prefetchDone }: {
  row: Extract<SidebarRow, { kind: "section" }>;
  index: number;
  onToggle: () => void;
  onFocus: () => void;
  prefetchDone: () => void;
}) {
  return (
    <div data-index={index} className="relative" style={{ height: sidebarRowHeight(row) }}
      onFocusCapture={onFocus}>
      <button data-sidebar-keyboard-row aria-expanded={!row.collapsed} onClick={onToggle}
        onPointerEnter={row.section === "done" ? prefetchDone : undefined} onFocus={row.section === "done" ? prefetchDone : undefined}
        className="group/section flex h-full w-full items-end gap-1 rounded-md px-2.25 pb-1.5 text-start text-sm font-medium text-subtext hover:text-text">
        <span>{row.section === "inbox" ? m.sidebar_inbox() : row.section === "working" ? m.chat_inbox_working() : m.chat_inbox_done()}</span>
        {row.section === "done"
          ? row.count > 0 && <span className={`tabular-nums text-muted ${row.collapsed ? "hidden group-hover/section:inline group-focus-visible/section:inline" : ""}`}>{fmtNumber(row.count)}</span>
          : row.collapsed && <span className="tabular-nums text-muted">{fmtNumber(row.count)}</span>}
        <ChevronRight size={14} aria-hidden="true"
          className={`mb-0.5 shrink-0 text-muted transition-transform duration-120 ease-standard motion-reduce:transition-none ${row.collapsed ? "" : "rotate-90"}`} />
        <span aria-hidden="true" className="mb-2.25 ms-1.5 h-px flex-1 bg-border-variant" />
      </button>
    </div>
  );
}
