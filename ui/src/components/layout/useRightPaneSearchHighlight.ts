import { useLayoutEffect } from "react";
import type { FocusedMessage } from "@/components/chat/Transcript";
import { chatSearchRanges } from "@/utils/chat/chatSearch";
import type { RightTab } from "@/utils/workspaceTabs";

export function useRightPaneSearchHighlight(focusedMessage: FocusedMessage | null, rightTab: RightTab) {
  useLayoutEffect(() => {
    if (!focusedMessage?.query || typeof rightTab !== "object" || !("kind" in rightTab)) return undefined;
    const relevant = rightTab.kind === "subagent" && rightTab.spawnPartId === focusedMessage.spawnPartId
      || rightTab.kind === "plan" && rightTab.promptId === focusedMessage.partId;
    const pane = document.querySelector<HTMLElement>(".right-pane");
    if (!relevant || !pane) return undefined;
    let frame = 0, anchoredAt: number | undefined;
    let holdPosition = true;
    let measuring = true, stable = 0, attempts = 0;
    let observed: HTMLElement | undefined;
    let highlight: Highlight | undefined;
    let content = pane.querySelector<HTMLElement>(".pane-content");
    if (content) content.style.visibility = "hidden";
    const finish = () => { measuring = false; if (content) content.style.visibility = ""; };
    const draw = () => {
      if (measuring) attempts++;
      const part = focusedMessage.partId ? pane.querySelector<HTMLElement>(`[data-part-id="${CSS.escape(focusedMessage.partId)}"]`) : null;
      const root = part ?? (focusedMessage.spawnPartId ? pane.querySelector<HTMLElement>(".subagent-tab-content .msg-assistant") : null);
      if (!root) {
        if (measuring && attempts < 12) frame = requestAnimationFrame(draw);
        else finish();
        return;
      }
      const scroll = root.closest<HTMLElement>(".pane-content");
      if (root !== observed) {
        resize.disconnect();
        resize.observe(root);
        if (scroll) resize.observe(scroll);
        observed = root;
      }
      const ranges = chatSearchRanges(root, focusedMessage.query ?? "");
      if ("highlights" in CSS && typeof Highlight !== "undefined") {
        highlight = new Highlight(...ranges);
        CSS.highlights.set("side-chat-search", highlight);
      }
      if (scroll !== content) {
        if (content) content.style.visibility = "";
        content = scroll;
        if (content && measuring) content.style.visibility = "hidden";
      }
      if (holdPosition && ranges[0] && scroll) {
        const bounds = ranges[0].getBoundingClientRect();
        const desired = measuring || anchoredAt === undefined
          ? Math.min(160, scroll.clientHeight / 3)
          : Math.min(anchoredAt, Math.max(0, scroll.clientHeight - bounds.height));
        scroll.scrollTop += bounds.top - scroll.getBoundingClientRect().top - desired;
        const top = ranges[0].getBoundingClientRect().top - scroll.getBoundingClientRect().top;
        if (measuring) {
          stable = anchoredAt !== undefined && Math.abs(top - anchoredAt) < 0.5 ? stable + 1 : 0;
          if (stable >= 2 || attempts >= 12) finish();
        }
        anchoredAt = top;
      }
      if (measuring) {
        if (attempts < 12) { cancelAnimationFrame(frame); frame = requestAnimationFrame(draw); }
        else finish();
      }
    };
    const schedule = () => { cancelAnimationFrame(frame); frame = requestAnimationFrame(draw); };
    const resize = new ResizeObserver(draw);
    const observer = new MutationObserver(schedule);
    observer.observe(pane, { childList: true, subtree: true, characterData: true });
    const release = () => { holdPosition = false; finish(); };
    for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) pane.addEventListener(event, release, { passive: true });
    frame = requestAnimationFrame(draw);
    return () => {
      cancelAnimationFrame(frame);
      finish();
      observer.disconnect();
      resize.disconnect();
      for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) pane.removeEventListener(event, release);
      if ("highlights" in CSS && CSS.highlights.get("side-chat-search") === highlight) CSS.highlights.delete("side-chat-search");
    };
  }, [focusedMessage, rightTab]);
}
