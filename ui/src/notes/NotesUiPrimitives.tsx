import { Dialog as BaseDialog } from "@base-ui/react/dialog";
import { useCallback, useContext, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { SquareArrowOutUpRight, Trash2, X } from "lucide-react";
import { EscapeScope, IconButton, Tooltip, WorkspaceDomContext } from "./host";
import { BlockMenuActionsContext } from "./NotionDragHandleMenu";

export interface NoteNavHistory { stack: string[]; index: number; }
export const NOTE_NAV_HISTORY_LIMIT = 100;

export function pushNoteNavHistory(history: NoteNavHistory, noteId: string): NoteNavHistory {
  if (!noteId || history.stack[history.index] === noteId) return history;
  const stack = [...history.stack.slice(0, history.index + 1), noteId].slice(-NOTE_NAV_HISTORY_LIMIT);
  return { stack, index: stack.length - 1 };
}

export function stepNoteNavHistory(history: NoteNavHistory, direction: -1 | 1, exists: (id: string) => boolean): { history: NoteNavHistory; noteId: string } | null {
  for (let i = history.index + direction; i >= 0 && i < history.stack.length; i += direction) {
    const id = history.stack[i];
    if (exists(id)) return { history: { stack: history.stack, index: i }, noteId: id };
  }
  return null;
}

export function placePopup(anchor: { x: number; y: number }, size: { width: number; height: number }, viewport: { width: number; height: number }, margin = 8): { left: number; top: number } {
  const clamp = (v: number, s: number, lim: number) => Math.round(Math.max(margin, Math.min(v + s > lim - margin ? v - s : v, Math.max(margin, lim - s - margin))));
  return { left: clamp(anchor.x, size.width, viewport.width), top: clamp(anchor.y, size.height, viewport.height) };
}

export type PaletteMode = "all" | "command" | "tag";
export function parsePaletteQuery(raw: string): { mode: PaletteMode; text: string } {
  const trimmed = raw.trimStart();
  if (trimmed.startsWith(">")) return { mode: "command", text: trimmed.slice(1).trim() };
  if (trimmed.startsWith("#")) return { mode: "tag", text: trimmed.slice(1).trim() };
  return { mode: "all", text: raw.trim() };
}

export function filterNotesByTagPrefix<T extends { tags?: readonly string[] }>(notes: readonly T[], prefix: string, limit = 20): T[] {
  const p = prefix.toLowerCase();
  return notes.filter((n) => (n.tags ?? []).some((t) => t.toLowerCase().startsWith(p))).slice(0, limit);
}

export function noteLocationPath(
  note: { id: string; parentId?: string | null; folderId?: string | null },
  notesById: ReadonlyMap<string, { id: string; title: string; parentId?: string | null; folderId?: string | null }>,
  folderNameById: ReadonlyMap<string, string>,
  untitled = "无标题",
): string {
  const parts: string[] = [];
  const seen = new Set<string>([note.id]);
  let root: { folderId?: string | null } = note;
  let parentId = note.parentId ?? null;
  while (parentId && !seen.has(parentId)) {
    const parent = notesById.get(parentId);
    if (!parent) break;
    seen.add(parentId);
    parts.unshift(parent.title.trim() || untitled);
    root = parent;
    parentId = parent.parentId ?? null;
  }
  const folderName = root.folderId ? folderNameById.get(root.folderId) : undefined;
  if (folderName) parts.unshift(folderName);
  return parts.join(" › ");
}

interface ModalLayerEntry { id: number; onClose: () => void; containerRef?: React.RefObject<HTMLElement | null>; trapFocus: boolean; }
let modalLayerSeq = 0;
let baseDialogCount = 0;
const modalLayerStack: ModalLayerEntry[] = [];
let modalListenerOn = false;
const FOCUSABLE = "button:not([disabled]),[href],input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex='-1'])";

function onModalKeyDown(event: KeyboardEvent) {
  const top = modalLayerStack.at(-1);
  if (!top) return;
  if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); top.onClose(); return; }
  if (event.key === "Tab" && top.trapFocus && top.containerRef?.current) {
    const items = Array.from(top.containerRef.current.querySelectorAll<HTMLElement>(FOCUSABLE)).filter((el) => el.offsetParent !== null);
    if (!items.length) return;
    if (event.shiftKey && document.activeElement === items[0]) { event.preventDefault(); items[items.length - 1].focus(); }
    else if (!event.shiftKey && document.activeElement === items[items.length - 1]) { event.preventDefault(); items[0].focus(); }
  }
}

export function useTrackBaseDialog(open = true): void {
  useEffect(() => {
    if (!open) return undefined;
    baseDialogCount += 1;
    return () => { baseDialogCount = Math.max(0, baseDialogCount - 1); };
  }, [open]);
}
export function hasOpenModalLayer(): boolean { return modalLayerStack.length > 0 || baseDialogCount > 0; }

export function useModalLayer({ enabled = true, onClose, containerRef, autoFocus = true, restoreFocus = true, trapFocus = true }: {
  enabled?: boolean; onClose: () => void; containerRef?: React.RefObject<HTMLElement | null>; autoFocus?: boolean; restoreFocus?: boolean; trapFocus?: boolean;
}): void {
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (!enabled) return undefined;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const entry: ModalLayerEntry = { id: ++modalLayerSeq, onClose: () => closeRef.current(), containerRef, trapFocus };
    modalLayerStack.push(entry);
    if (!modalListenerOn) { window.addEventListener("keydown", onModalKeyDown); modalListenerOn = true; }
    const raf = autoFocus ? window.requestAnimationFrame(() => {
      const root = containerRef?.current;
      if (!root || root.contains(document.activeElement)) return;
      (root.querySelector<HTMLElement>("[autofocus],[data-autofocus]") ?? root.querySelector<HTMLElement>(FOCUSABLE) ?? root).focus({ preventScroll: true });
    }) : 0;
    return () => {
      window.cancelAnimationFrame(raf);
      const idx = modalLayerStack.findIndex((l) => l.id === entry.id);
      if (idx !== -1) modalLayerStack.splice(idx, 1);
      if (!modalLayerStack.length && modalListenerOn) { window.removeEventListener("keydown", onModalKeyDown); modalListenerOn = false; }
      if (restoreFocus && opener?.isConnected) opener.focus({ preventScroll: true });
    };
  }, [autoFocus, containerRef, enabled, restoreFocus, trapFocus]);
}

export interface SegmentedTabItem<T extends string> { id: T; label: ReactNode; icon?: ReactNode; badge?: ReactNode; }

export function NotesSegmentedTabs<T extends string>({ value, items, onChange, size = "sm", ariaLabel }: {
  value: T; items: readonly SegmentedTabItem<T>[]; onChange: (next: T) => void; size?: "xs" | "sm"; ariaLabel?: string;
}) {
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  return (
    <div role="tablist" aria-label={ariaLabel} className="inline-flex items-center gap-0.5 rounded-md border border-border-variant bg-surface/60 p-0.5 text-xs"
      onKeyDown={(e) => {
        if (!items.length) return;
        const cur = Math.max(0, items.findIndex((it) => it.id === value));
        const next = e.key === "ArrowRight" ? (cur + 1) % items.length : e.key === "ArrowLeft" ? (cur - 1 + items.length) % items.length : e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : -1;
        if (next >= 0) { e.preventDefault(); onChange(items[next].id); tabRefs.current[next]?.focus(); }
      }}
    >
      {items.map((item, idx) => {
        const active = item.id === value;
        return (
          <button key={item.id} ref={(el) => { tabRefs.current[idx] = el; }} type="button" role="tab" tabIndex={active ? 0 : -1} aria-selected={active} onClick={() => onChange(item.id)}
            className={`inline-flex cursor-pointer items-center gap-1 rounded px-2.5 ${size === "xs" ? "h-6 px-2" : "py-1"} ${active ? "bg-background font-medium text-text shadow-2xs" : "text-subtext hover:text-text"}`}>
            {item.icon}<span>{item.label}</span>{item.badge}
          </button>
        );
      })}
    </div>
  );
}

export function NotesModal({ ariaLabel, icon, title, headerCenter, headerRight, maxWidthClass = "max-w-xl", onClose, closeAriaLabel = "关闭", footer, children }: {
  ariaLabel: string; icon?: ReactNode; title: ReactNode; headerCenter?: ReactNode; headerRight?: ReactNode; maxWidthClass?: string; onClose: () => void; closeAriaLabel?: string; footer?: ReactNode; children: ReactNode;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  useTrackBaseDialog(true);
  return (
    <EscapeScope onEscape={() => {}} enabled>
      <BaseDialog.Root open onOpenChange={(nextOpen) => { if (!nextOpen) onClose(); }}>
        <BaseDialog.Portal container={portalContainer}>
          <BaseDialog.Backdrop className="fixed inset-0 z-200 bg-modal-backdrop" />
          <BaseDialog.Viewport className="fixed inset-0 z-200 flex items-center justify-center p-4">
            <BaseDialog.Popup aria-label={ariaLabel} className={`flex max-h-[85vh] w-full ${maxWidthClass} flex-col overflow-hidden rounded-xl border border-border bg-background text-text shadow-modal outline-none`}>
              <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-2.5">
                <div className="flex min-w-0 flex-wrap items-center gap-3">
                  <BaseDialog.Title className="m-0 flex items-center gap-1.5 text-sm font-semibold text-text">{icon}<span>{title}</span></BaseDialog.Title>
                  {headerCenter}
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  {headerRight}
                  <Tooltip interactive content={closeAriaLabel}><IconButton size="small" aria-label={closeAriaLabel} onClick={onClose}><X size={14} /></IconButton></Tooltip>
                </div>
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto p-4 [scrollbar-width:thin]">{children}</div>
              {footer && <div className="flex shrink-0 items-center justify-end gap-2 border-t border-border px-4 py-2.5">{footer}</div>}
            </BaseDialog.Popup>
          </BaseDialog.Viewport>
        </BaseDialog.Portal>
      </BaseDialog.Root>
    </EscapeScope>
  );
}

export function BlockFullscreenOverlay({ ariaLabel, onClose, darkBackdrop = false, children }: { ariaLabel: string; onClose: () => void; darkBackdrop?: boolean; children: ReactNode; }) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  useTrackBaseDialog(true);
  return (
    <EscapeScope onEscape={() => {}} enabled>
      <BaseDialog.Root open onOpenChange={(nextOpen) => { if (!nextOpen) onClose(); }}>
        <BaseDialog.Portal container={portalContainer}>
          <BaseDialog.Backdrop className={`fixed inset-0 z-200 ${darkBackdrop ? "bg-image-backdrop" : "bg-background/98 backdrop-blur-xs"}`} />
          <BaseDialog.Viewport className="fixed inset-0 z-200 flex">
            <BaseDialog.Popup aria-label={ariaLabel} onClick={darkBackdrop ? (e) => { if (e.target === e.currentTarget) onClose(); } : undefined}
              className={darkBackdrop ? "relative flex h-full w-full items-center justify-center p-6 outline-none" : "flex h-full w-full flex-col bg-background text-text outline-none"}>
              {children}
            </BaseDialog.Popup>
          </BaseDialog.Viewport>
        </BaseDialog.Portal>
      </BaseDialog.Root>
    </EscapeScope>
  );
}

export function CapsuleIconButton({ onClick, title, ariaLabel, active = false, disabled = false, ariaPressed, ariaExpanded, ariaControls, className = "", children }: {
  onClick: (e: ReactMouseEvent<HTMLButtonElement>) => void; title?: string; ariaLabel?: string; active?: boolean; disabled?: boolean; ariaPressed?: boolean; ariaExpanded?: boolean; ariaControls?: string; className?: string; children: ReactNode;
}) {
  return (
    <button type="button" disabled={disabled} onClick={onClick} title={title} aria-label={ariaLabel ?? title} aria-pressed={ariaPressed} aria-expanded={ariaExpanded} aria-controls={ariaControls}
      className={`flex h-6 w-6 cursor-pointer items-center justify-center rounded hover:bg-surface hover:text-text disabled:opacity-45 ${active ? "bg-surface text-text" : "text-muted"} ${className}`}>{children}</button>
  );
}

export function OpenBlockTabButton({ blockId, className }: { blockId?: string; className?: string }) {
  const openBlockTab = useContext(BlockMenuActionsContext)?.onOpenBlockTab;
  if (!blockId || !openBlockTab) return null;
  return <CapsuleIconButton title="在独立标签页打开" className={className} onClick={(e) => { e.stopPropagation(); openBlockTab(blockId); }}><SquareArrowOutUpRight size={13} aria-hidden="true" /></CapsuleIconButton>;
}

export function BlockHoverPill({ visibleClass = "opacity-0 group-hover/media:opacity-100 focus-within:opacity-100", className = "", children }: { visibleClass?: string; className?: string; children: ReactNode; }) {
  return <div onMouseDown={(e) => e.stopPropagation()} className={`absolute end-2 top-2 z-20 flex items-center gap-0.5 rounded-md border border-white/12 bg-black/72 p-0.5 text-white/90 shadow-sm backdrop-blur-xs ${visibleClass} ${className}`}>{children}</div>;
}

export function LatexFigureCaption({ value, editable, editing, onEditingChange, onCommit, placeholder = "输入学术图注（Enter 保存，清空移除）…", inputAriaLabel = "编辑素材备注", className = "mt-2" }: {
  value: string; editable: boolean; editing: boolean; onEditingChange: (next: boolean) => void; onCommit: (cleaned: string) => void; placeholder?: string; inputAriaLabel?: string; className?: string;
}) {
  const [draft, setDraft] = useState(value);
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => setDraft(value), [value]);
  useEffect(() => {
    if (!editing) return undefined;
    const raf = window.requestAnimationFrame(() => inputRef.current?.focus());
    return () => window.cancelAnimationFrame(raf);
  }, [editing]);
  const finish = useCallback((raw: string) => {
    onEditingChange(false);
    if (!editable) return;
    const cleaned = raw.trim();
    setDraft(cleaned);
    if (cleaned !== value) onCommit(cleaned);
  }, [editable, onCommit, onEditingChange, value]);
  if (!draft.trim() && !editing) return null;
  return (
    <figcaption className={`${className} flex items-baseline justify-center gap-1 px-2 text-center text-menu leading-relaxed text-subtext`} onKeyDown={(e) => e.stopPropagation()}>
      <span className="orx-latex-fig-prefix shrink-0 select-none text-xs" />
      {editable && editing ? (
        <input ref={inputRef} value={draft} aria-label={inputAriaLabel} size={Math.min(Math.max(draft.length + 6, 14), 64)} onChange={(e) => setDraft(e.target.value)} onBlur={() => finish(draft)} placeholder={placeholder}
          onKeyDown={(e) => { e.stopPropagation(); if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); finish(draft); } else if (e.key === "Escape") { e.preventDefault(); setDraft(value); onEditingChange(false); } }}
          className="orx-ghost-input max-w-full text-center text-menu text-text placeholder:text-muted/60" />
      ) : <span onClick={() => { if (editable) onEditingChange(true); }} className={editable ? "cursor-text hover:text-text" : undefined}>{draft}</span>}
    </figcaption>
  );
}

export function ResizableEdgeHandles({ variant = "capsule", enableHeight = true, dragWidthPx = null, dragHeightPx = null, sizeLabel, hoverVisibilityClass = "opacity-0 group-hover/capsule:opacity-100", leftAriaLabel = "左侧拖拽调节宽度", rightAriaLabel = "右侧拖拽调节宽度", bottomAriaLabel = "拖拽调节高度", onResizeStart, onResetSize }: {
  variant?: "capsule" | "media"; enableHeight?: boolean; dragWidthPx?: number | null; dragHeightPx?: number | null; sizeLabel?: string; hoverVisibilityClass?: string; leftAriaLabel?: string; rightAriaLabel?: string; bottomAriaLabel?: string;
  onResizeStart: (axis: "left" | "right" | "height", e: ReactPointerEvent<HTMLDivElement>) => void; onResetSize?: () => void;
}) {
  const pill = variant === "media" ? "h-9 w-1 rounded-full bg-black/65 shadow-xs ring-1 ring-white/80" : "h-9 w-1 rounded-full bg-border-strong";
  const stop = (e: ReactMouseEvent) => { e.preventDefault(); e.stopPropagation(); };
  return (
    <>
      {enableHeight && <div role="separator" aria-orientation="horizontal" aria-label={bottomAriaLabel} title="上下拖拽调节高度 · 双击还原" onMouseDown={stop} onPointerDown={(e) => onResizeStart("height", e)} onDoubleClick={onResetSize} className={`relative z-20 ms-2.5 flex h-3.5 cursor-ns-resize touch-none select-none items-center justify-center ${dragHeightPx !== null ? "opacity-100" : hoverVisibilityClass}`}><span className="h-0.5 w-10 rounded-full bg-border-strong" /></div>}
      {(["left", "right"] as const).map((side) => (
        <div key={side} role="separator" aria-orientation="vertical" aria-label={side === "left" ? leftAriaLabel : rightAriaLabel} title="左右拖拽调节宽度 · 双击还原" onMouseDown={stop} onPointerDown={(e) => onResizeStart(side, e)} onDoubleClick={onResetSize}
          className={`absolute ${side === "left" ? (variant === "media" ? "-start-2" : "-start-2.5") : (variant === "media" ? "-end-2" : "-end-2.5")} top-1/2 z-20 flex h-14 w-4 -translate-y-1/2 cursor-ew-resize touch-none select-none items-center justify-center ${dragWidthPx !== null ? "opacity-100" : hoverVisibilityClass}`}><span className={pill} /></div>
      ))}
      {(dragWidthPx !== null || dragHeightPx !== null) && sizeLabel && <div className={variant === "media" ? "pointer-events-none absolute end-2.5 bottom-2 z-20 rounded bg-black/75 px-1.5 py-0.5 font-mono text-2xs text-white" : "pointer-events-none absolute end-4 bottom-3 z-40 rounded border border-border bg-background/95 px-2 py-0.5 font-mono text-2xs text-text shadow-md"}>{sizeLabel}</div>}
    </>
  );
}

export function ConfirmDeleteButton({ requireConfirm = true, onDelete, ariaLabel, confirmAriaLabel = "确认删除", title, iconSize = 11, buttonClassName = "flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted hover:bg-hover-strong hover:text-text", onArmChange, icon, label, confirmLabel = "确认", tabIndex }: {
  requireConfirm?: boolean; onDelete: () => void; ariaLabel: string; confirmAriaLabel?: string; title?: string; iconSize?: number; buttonClassName?: string; onArmChange?: (armed: boolean) => void; icon?: ReactNode; label?: ReactNode; confirmLabel?: ReactNode; tabIndex?: number;
}) {
  const [armed, setArmed] = useState(false);
  const armRef = useRef(onArmChange);
  armRef.current = onArmChange;
  useEffect(() => {
    armRef.current?.(armed);
    if (!armed) return undefined;
    const t = window.setTimeout(() => setArmed(false), 5000);
    return () => window.clearTimeout(t);
  }, [armed]);
  if (armed) {
    return <button type="button" tabIndex={tabIndex} aria-label={confirmAriaLabel} title={confirmAriaLabel} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setArmed(false); } }} onClick={(e) => { e.stopPropagation(); setArmed(false); onDelete(); }} className="cursor-pointer rounded bg-accent-red px-1.5 py-0.5 text-2xs font-medium whitespace-nowrap text-white hover:opacity-90">{confirmLabel}</button>;
  }
  return <button type="button" tabIndex={tabIndex} aria-label={ariaLabel} title={title ?? ariaLabel} onClick={(e) => { e.stopPropagation(); if (!requireConfirm) onDelete(); else setArmed(true); }} className={buttonClassName}>{label ?? icon ?? <Trash2 size={iconSize} />}</button>;
}

export function InlineRenameInput({ initialValue, ariaLabel, placeholder, className = "h-6 min-w-0 flex-1 rounded-md border border-border bg-background px-1.5 text-xs font-medium text-text outline-none select-text", onCommit, onCancel }: {
  initialValue: string; ariaLabel: string; placeholder?: string; className?: string; onCommit: (value: string) => void; onCancel: () => void;
}) {
  const [draft, setDraft] = useState(initialValue);
  const inputRef = useRef<HTMLInputElement>(null);
  const cancelledRef = useRef(false);
  useEffect(() => { const raf = window.requestAnimationFrame(() => { inputRef.current?.focus(); inputRef.current?.select(); }); return () => window.cancelAnimationFrame(raf); }, []);
  return (
    <input ref={inputRef} value={draft} aria-label={ariaLabel} placeholder={placeholder} className={className} onClick={(e) => e.stopPropagation()} onChange={(e) => setDraft(e.target.value)}
      onBlur={() => { if (cancelledRef.current) { cancelledRef.current = false; return; } onCommit(draft); }}
      onKeyDown={(e) => { e.stopPropagation(); if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); onCommit(draft); } else if (e.key === "Escape") { e.preventDefault(); cancelledRef.current = true; onCancel(); } }} />
  );
}

export function SuggestionMenuFrame({ widthClass = "w-72", maxHeightClass = "max-h-68", footerLeft, footerRight, children }: { widthClass?: string; maxHeightClass?: string; footerLeft: ReactNode; footerRight: ReactNode; children: ReactNode; }) {
  return (
    <div className={`orx-opencode-menu relative z-50 ${widthClass} overflow-hidden rounded-lg border border-border bg-background text-text shadow-dropdown`} onMouseDown={(e) => e.preventDefault()}>
      <div className={`${maxHeightClass} overflow-y-auto p-1 [scrollbar-width:thin]`}>{children}</div>
      <div className="flex items-center justify-between border-t border-border-variant/60 bg-surface/35 px-2.5 py-1 text-2xs text-muted select-none"><span>{footerLeft}</span><span>{footerRight}</span></div>
    </div>
  );
}

export function handleMarkdownTextareaShortcut(event: ReactKeyboardEvent<HTMLTextAreaElement>, value: string, onChange: (next: string) => void): boolean {
  if (!(event.metaKey || event.ctrlKey) || event.altKey) return false;
  const k = event.key.toLowerCase();
  const spec: [string, string, string] | null = !event.shiftKey && k === "b" ? ["**", "**", "加粗文本"] : !event.shiftKey && k === "i" ? ["*", "*", "斜体文本"] : !event.shiftKey && k === "e" ? ["`", "`", "code"] : !event.shiftKey && k === "k" ? ["[", "](https://)", "链接文本"] : event.shiftKey && (k === "s" || k === "x") ? ["~~", "~~", "删除线"] : null;
  if (!spec) return false;
  event.preventDefault(); event.stopPropagation();
  const [pre, suf, ph] = spec;
  const el = event.currentTarget;
  const { selectionStart: s, selectionEnd: e } = el;
  const sel = value.slice(s, e);
  if (pre === suf && sel && s >= pre.length && value.slice(s - pre.length, s) === pre && value.slice(e, e + suf.length) === suf) {
    onChange(value.slice(0, s - pre.length) + sel + value.slice(e + suf.length));
    window.requestAnimationFrame(() => el.setSelectionRange(s - pre.length, e - pre.length));
    return true;
  }
  const inner = sel || ph;
  onChange(value.slice(0, s) + pre + inner + suf + value.slice(e));
  window.requestAnimationFrame(() => el.setSelectionRange(s + pre.length, s + pre.length + inner.length));
  return true;
}
