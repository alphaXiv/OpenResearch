import { useLayoutEffect, useRef, type KeyboardEvent, type RefObject } from "react";
import { sidebarRowHeight, sidebarRowKey, type SidebarRow } from "@/utils/sidebarLayout";

export function useSidebarKeyboard({ rows, railTops, sidebarScrollable, railBodyRef, setFocusedSidebarRow }: {
  rows: SidebarRow[];
  railTops: number[];
  sidebarScrollable: boolean;
  railBodyRef: RefObject<HTMLDivElement | null>;
  setFocusedSidebarRow: (key: string) => void;
}) {
  const pendingSidebarFocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (pendingSidebarFocus.current === null) return;
    const rows = railBodyRef.current?.parentElement?.querySelectorAll<HTMLElement>(`[data-index="${pendingSidebarFocus.current}"] [data-sidebar-keyboard-row]`) ?? [];
    const row = [...rows].find((el) => getComputedStyle(el).visibility !== "hidden");
    if (row) {
      pendingSidebarFocus.current = null;
      row.focus();
    }
  });
  return (event: KeyboardEvent) => {
    if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const { target } = event;
    if (!(target instanceof HTMLElement) || (target !== railBodyRef.current && !target.hasAttribute("data-sidebar-keyboard-row"))) return;
    const indexes = rows.flatMap((row, index) => row.kind === "project" || row.kind === "chat" || row.kind === "inbox" || row.kind === "section" || row.kind === "done" || row.kind === "host" ? [index] : []);
    if (indexes.length === 0) return;
    const rowIndex = Number(target.closest("[data-index]")?.getAttribute("data-index") ?? -1);
    const position = indexes.indexOf(rowIndex);
    let next: number;
    if (event.key === "ArrowDown") next = position < 0 ? 0 : Math.min(position + 1, indexes.length - 1);
    else if (event.key === "ArrowUp") next = position < 0 ? indexes.length - 1 : Math.max(position - 1, 0);
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = indexes.length - 1;
    else if (target instanceof HTMLButtonElement && event.key === "ArrowRight" && target.getAttribute("aria-expanded") === "false") {
      event.preventDefault();
      target.click();
      return;
    } else if (target instanceof HTMLButtonElement && event.key === "ArrowLeft" && target.getAttribute("aria-expanded") === "true") {
      event.preventDefault();
      target.click();
      return;
    } else return;
    event.preventDefault();
    const index = indexes[next];
    if (index === rowIndex) return;
    pendingSidebarFocus.current = index;
    setFocusedSidebarRow(sidebarRowKey(rows[index]));
    const body = railBodyRef.current;
    if (sidebarScrollable && body && rows[index].kind !== "section") {
      const covered = Number.parseFloat(body.style.getPropertyValue("--rail-pinned")) || 0;
      const top = railTops[index];
      const bottom = top + sidebarRowHeight(rows[index]);
      if (top < body.scrollTop) body.scrollTop = top;
      else if (bottom > body.scrollTop + body.clientHeight - covered) body.scrollTop = bottom - body.clientHeight + covered;
    }
  };
}
