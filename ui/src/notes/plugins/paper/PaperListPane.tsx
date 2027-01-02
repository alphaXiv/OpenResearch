import {
  useCallback, useContext, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore,
  type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type SyntheticEvent,
} from "react";
import {
  Archive, BookOpen, Check, CheckCircle2, ChevronDown, ChevronRight, FilePlus2, FileText,
  Folder, FolderOpen, FolderPlus, GitBranchPlus, Plus,
} from "lucide-react";
import { appendCopyAiPrompt } from "../../copyAiPrompt";
import { taskLocation, useWorkspace } from "../../host";
import { copyToClipboard } from "../../notesClipboard";
import { NotesHostContext } from "../../NotesContext";
import type { NoteBlockLike } from "../../notesStore";
import { CapsuleIconButton, ConfirmDeleteButton } from "../../NotesUiPrimitives";
import PaperListThirdColumn from "./PaperListThirdColumn";
import {
  DEFAULT_PAPER_LAYOUT, PAPER_LAYOUT_LIMITS, PAPER_PRIORITIES, buildPaperGroups, firstPaperIn,
  hasPaperFilters, matchesPaperFilters, paperPriority, paperStatus, paperTagsFor, parsePaperInput,
  parsePaperLayout, readPaperItems, resolvePaperColumnWidths,
  type PaperBranch, type PaperFilters, type PaperItem, type PaperLayout, type PaperPriority, type PaperStatus,
} from "./paperListModel";

interface PaperSelection { rootId: string; itemId: string; }
const PAPER_LAYOUT_CHANGED = "orx:notes-paper-layout-change";
const statusDot: Record<PaperStatus, string> = {
  待读: "bg-muted",
  在读: "bg-accent-blue",
  已读: "bg-accent-green",
  已归档: "bg-border-strong",
};
const priorityPill: Record<PaperPriority, string> = {
  urgent: "bg-accent-red-subtle text-ink-red",
  high: "bg-accent-amber-subtle text-ink-amber",
  normal: "bg-surface text-subtext",
  low: "bg-surface/60 text-muted",
};

const readLayoutRaw = (key: string | null): string => {
  if (!key || typeof window === "undefined") return "";
  try { return window.localStorage.getItem(key) ?? ""; } catch { return ""; }
};

function usePaperLayout(key: string | null) {
  const getSnapshot = useCallback(() => readLayoutRaw(key), [key]);
  const subscribe = useCallback((notify: () => void) => {
    if (!key) return () => {};
    const onStorage = (e: StorageEvent) => { if (e.key === key || e.key === null) notify(); };
    const onChange = (e: Event) => { if (e instanceof CustomEvent && e.detail === key) notify(); };
    window.addEventListener("storage", onStorage);
    window.addEventListener(PAPER_LAYOUT_CHANGED, onChange);
    return () => {
      window.removeEventListener("storage", onStorage);
      window.removeEventListener(PAPER_LAYOUT_CHANGED, onChange);
    };
  }, [key]);
  const raw = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  const layout = useMemo(() => parsePaperLayout(raw), [raw]);
  const setLayout = useCallback((update: (cur: PaperLayout) => PaperLayout) => {
    if (!key) return;
    const next = update(parsePaperLayout(readLayoutRaw(key)));
    try { window.localStorage.setItem(key, JSON.stringify(next)); } catch { return; }
    window.dispatchEvent(new CustomEvent(PAPER_LAYOUT_CHANGED, { detail: key }));
  }, [key]);
  return [layout, setLayout] as const;
}

const randomId = (prefix: string): string =>
  `${prefix}-${Array.from(crypto.getRandomValues(new Uint8Array(12)), (v) => v.toString(16).padStart(2, "0")).join("")}`;
const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

function inlinePartText(part: unknown): string {
  if (!isRecord(part)) return "";
  if (typeof part.text === "string") return part.text;
  if (Array.isArray(part.content)) {
    return part.content.map((c) => (isRecord(c) && typeof c.text === "string" ? c.text : "")).join("");
  }
  return "";
}

function noteBodyLines(blocks: readonly NoteBlockLike[] | undefined): string[] {
  const lines: string[] = [];
  const stack = [...(blocks ?? [])].reverse();
  while (stack.length) {
    const b = stack.pop();
    if (!b) continue;
    const inline: readonly unknown[] = Array.isArray(b.content) ? b.content : [];
    const line = inline.map(inlinePartText).join("");
    if (line.trim()) lines.push(line);
    if (b.children) stack.push(...[...b.children].reverse());
  }
  return lines;
}

function PaperStatusIcon({ status }: { status: PaperStatus }) {
  if (status === "已读") {
    return <CheckCircle2 size={12} aria-hidden="true" className="shrink-0 text-ink-green" />;
  }
  if (status === "已归档") {
    return <Archive size={11.5} aria-hidden="true" className="shrink-0 text-muted" />;
  }
  return <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${statusDot[status]}`} />;
}

export default function PaperListPane({
  data, editable, dark, filters, onResetFilters, createRequest, onConsumeCreate, updateItems, layoutKey, heightPx,
}: {
  data: Record<string, unknown>; editable: boolean; dark: boolean; filters: PaperFilters;
  onResetFilters: () => void; createRequest: number | null; onConsumeCreate: (request: number) => void;
  updateItems: (update: (items: PaperItem[]) => PaperItem[]) => void; layoutKey: string | null; heightPx?: number;
}) {
  const workspace = useWorkspace();
  const host = useContext(NotesHostContext);
  const draftId = useId();
  const items = useMemo(() => readPaperItems(data), [data]);
  const [selection, setSelection] = useState<PaperSelection | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [folded, setFolded] = useState<Set<string>>(() => new Set());
  const [renameId, setRenameId] = useState<string | null>(null);
  const [quickAdd, setQuickAdd] = useState<{ parentId: string } | null>(null);
  const [quickValue, setQuickValue] = useState("");
  const quickAddRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!quickAdd) return undefined;
    const frame = window.requestAnimationFrame(() => quickAddRef.current?.focus());
    return () => window.cancelAnimationFrame(frame);
  }, [quickAdd]);
  useEffect(() => {
    if (createRequest === null || !editable) return;
    setDraft("");
    onConsumeCreate(createRequest);
  }, [createRequest, editable, onConsumeCreate]);

  const { groups, byId, folderCounts } = useMemo(() => buildPaperGroups(items, filters), [items, filters]);
  const group = groups.find(({ root }) => root.id === selection?.rootId) ?? groups.at(0);
  const selected = selection && group?.visible.has(selection.itemId) ? byId.get(selection.itemId) : undefined;
  const item = selected ?? firstPaperIn(group, group?.visible ?? new Set<string>(), group?.matches) ?? group?.root;
  const filtering = hasPaperFilters(filters);

  const [storedLayout, setStoredLayout] = usePaperLayout(layoutKey);
  const [dragLayout, setDragLayout] = useState<PaperLayout | null>(null);
  const activeLayout = dragLayout ?? storedLayout;
  const [gridWidth, setGridWidth] = useState(0);
  const gridRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{
    which: "left" | "mid";
    startX: number;
    pointerId: number;
    rtl: boolean;
    cursor: string;
    userSelect: string;
    startLeft: number;
    startMid: number;
    width: number;
  } | null>(null);
  const pendingLayoutRef = useRef<PaperLayout | null>(null);
  const columns = useMemo(() => resolvePaperColumnWidths(activeLayout, gridWidth), [activeLayout, gridWidth]);
  const customHeight =
    typeof heightPx === "number" && Number.isFinite(heightPx) && heightPx > 0
      ? Math.max(240, Math.round(heightPx))
      : null;

  const gridStyle = useMemo<CSSProperties | undefined>(() => {
    const vars: Record<string, string> = {};
    if (gridWidth > 0) {
      vars["--bug-ledger-left"] = `${columns.leftPx}px`;
      vars["--bug-ledger-mid"] = `${columns.midPx}px`;
    }
    if (customHeight !== null) {
      vars["--paper-pane-h"] = `${customHeight}px`;
      vars["--paper-detail-narrow-h"] = `${Math.max(220, customHeight - 176)}px`;
    }
    return Object.keys(vars).length > 0 ? (vars as CSSProperties) : undefined;
  }, [columns.leftPx, columns.midPx, customHeight, gridWidth]);

  useEffect(() => {
    const el = gridRef.current;
    if (!el) return undefined;
    const measure = () => setGridWidth(el.getBoundingClientRect().width);
    measure();
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => () => {
    if (!dragRef.current) return;
    document.body.style.cursor = dragRef.current.cursor;
    document.body.style.userSelect = dragRef.current.userSelect;
    dragRef.current = null;
  }, []);

  const nextLayoutFromPx = (leftPx: number, midPx: number, width: number): PaperLayout => {
    const avail = Math.max(0, width - PAPER_LAYOUT_LIMITS.dividerPx * 2);
    const left = Math.min(
      Math.max(leftPx, PAPER_LAYOUT_LIMITS.minLeftPx),
      avail - PAPER_LAYOUT_LIMITS.minMidPx - PAPER_LAYOUT_LIMITS.minRightPx,
    );
    const mid = Math.min(
      Math.max(midPx, PAPER_LAYOUT_LIMITS.minMidPx),
      avail - left - PAPER_LAYOUT_LIMITS.minRightPx,
    );
    return { left: left / width, mid: mid / width };
  };

  const beginResize = (which: "left" | "mid") => (event: ReactPointerEvent<HTMLDivElement>) => {
    if (gridWidth < 590 || !event.isPrimary || event.button !== 0 || dragRef.current) return;
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      which,
      startX: event.clientX,
      pointerId: event.pointerId,
      rtl: getComputedStyle(event.currentTarget).direction === "rtl",
      cursor: document.body.style.cursor,
      userSelect: document.body.style.userSelect,
      startLeft: columns.leftPx,
      startMid: columns.midPx,
      width: gridWidth,
    };
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
  };

  const moveResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    event.preventDefault();
    event.stopPropagation();
    const dx = (event.clientX - drag.startX) * (drag.rtl ? -1 : 1);
    const next =
      drag.which === "left"
        ? nextLayoutFromPx(drag.startLeft + dx, drag.startMid, drag.width)
        : nextLayoutFromPx(drag.startLeft, drag.startMid + dx, drag.width);
    pendingLayoutRef.current = next;
    setDragLayout(next);
  };

  const endResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current || dragRef.current.pointerId !== event.pointerId) return;
    event.preventDefault();
    event.stopPropagation();
    try {
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
    } catch {
      // Ignore already released capture.
    }
    document.body.style.cursor = dragRef.current.cursor;
    document.body.style.userSelect = dragRef.current.userSelect;
    dragRef.current = null;
    const next = pendingLayoutRef.current;
    if (next && event.type === "pointerup") setStoredLayout(() => next);
    pendingLayoutRef.current = null;
    setDragLayout(null);
  };

  const nudgeResize = (which: "left" | "mid") => (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    event.stopPropagation();
    if (gridWidth < 590) return;
    const step = event.shiftKey ? 48 : 16;
    const rtl = getComputedStyle(event.currentTarget).direction === "rtl";
    const dx = ((event.key === "ArrowRight") !== rtl ? 1 : -1) * step;
    setStoredLayout(() =>
      which === "left"
        ? nextLayoutFromPx(columns.leftPx + dx, columns.midPx, gridWidth)
        : nextLayoutFromPx(columns.leftPx, columns.midPx + dx, gridWidth),
    );
  };

  const patchItem = (id: string, patch: Partial<PaperItem>) =>
    updateItems((cur) => cur.map((e) => (e.id === id ? { ...e, ...patch } : e)));

  const addItem = (entry: PaperItem, rootId: string) => {
    updateItems((cur) => [...cur, entry]);
    if (!matchesPaperFilters(entry, filters)) onResetFilters();
    setSelection({ rootId, itemId: entry.id });
    setDraft(null);
  };

  const createRoot = (event?: SyntheticEvent) => {
    event?.preventDefault();
    const title = draft?.trim();
    if (!editable || !title) return;
    const entry: PaperItem = {
      id: randomId("paper"),
      parentId: null,
      kind: "folder",
      title,
      status: "待读",
      tags: [],
      createdAt: new Date().toISOString(),
    };
    addItem(entry, entry.id);
    setRenameId(null);
  };

  const unfoldAncestors = (target: PaperItem) => {
    setFolded((cur) => {
      const next = new Set(cur);
      const seen = new Set<string>();
      for (
        let cursor: PaperItem | undefined = target;
        cursor && !seen.has(cursor.id);
        cursor = cursor.parentId ? byId.get(cursor.parentId) : undefined
      ) {
        seen.add(cursor.id);
        next.delete(cursor.id);
      }
      return next;
    });
  };

  const enclosingFolder = (): PaperItem => {
    if (item?.kind === "folder") return item;
    if (item?.parentId) {
      const parent = byId.get(item.parentId);
      if (parent) return parent;
    }
    return group?.root ?? items[0];
  };

  const addFolder = (parent: PaperItem, rootId: string) => {
    if (!editable) return;
    const entry: PaperItem = {
      id: randomId("folder"),
      parentId: parent.id,
      kind: "folder",
      title: "新文件夹",
      status: "待读",
      tags: [],
      createdAt: new Date().toISOString(),
    };
    unfoldAncestors(parent);
    addItem(entry, rootId);
    setRenameId(entry.id);
  };

  const addPaper = (
    parent: PaperItem,
    rootId: string,
    parsed: { title: string; paperId?: string; url?: string },
    focusTitle: boolean,
  ) => {
    if (!editable) return;
    const entry: PaperItem = {
      id: randomId("paper"),
      parentId: parent.id,
      kind: "paper",
      title: parsed.title || "新文献分支",
      ...(parsed.paperId ? { paperId: parsed.paperId } : {}),
      ...(parsed.url ? { url: parsed.url } : {}),
      status: "待读",
      tags: [],
      createdAt: new Date().toISOString(),
    };
    unfoldAncestors(parent);
    addItem(entry, rootId);
    setRenameId(focusTitle ? entry.id : null);
  };

  const submitQuickAdd = (event?: SyntheticEvent) => {
    event?.preventDefault();
    if (!editable || !quickAdd || !group) return;
    const raw = quickValue.trim();
    if (!raw) return;
    const parent = byId.get(quickAdd.parentId) ?? group.root;
    addPaper(parent, group.root.id, parsePaperInput(raw), false);
    setQuickValue("");
    setQuickAdd(null);
  };

  const renameItem = (target: PaperItem, title: string) => {
    const patch: Partial<PaperItem> = { title };
    if (target.kind !== "folder" && !target.paperId) {
      const parsed = parsePaperInput(title);
      if (parsed.paperId) {
        patch.title = parsed.title || title;
        patch.paperId = parsed.paperId;
        if (parsed.url && !target.url) patch.url = parsed.url;
      }
    }
    patchItem(target.id, patch);
  };

  const deleteItem = (target: PaperItem) => {
    const doomed = new Set([target.id]);
    for (let grew = true; grew;) {
      grew = false;
      for (const e of items) {
        if (e.parentId && doomed.has(e.parentId) && !doomed.has(e.id)) {
          doomed.add(e.id);
          grew = true;
        }
      }
    }
    updateItems((cur) => cur.filter((e) => !doomed.has(e.id)));
    setFolded((cur) => {
      const next = new Set(cur);
      for (const id of doomed) next.delete(id);
      return next;
    });
    setSelection((c) => (c && doomed.has(c.itemId) ? null : c));
    setRenameId((c) => (c && doomed.has(c) ? null : c));
    setDraft(null);
    setQuickAdd((c) => (c && doomed.has(c.parentId) ? null : c));
  };

  const editTags = (target: PaperItem) => {
    workspace.dialogs.showTextDialog({
      title: "编辑文献标签",
      description: "用逗号分隔标签。",
      initialValue: paperTagsFor(target).join("，"),
      validateInput: () => true,
      onCancel: "close",
      onConfirm: (v) =>
        patchItem(target.id, {
          tags: [...new Set(v.split(/[，,]/).map((p) => p.trim()).filter(Boolean))],
        }),
    });
  };

  const copyItem = (target: PaperItem) => {
    const rawCtx = data.context;
    const ctx = isRecord(rawCtx)
      ? {
          noteId: typeof rawCtx.noteId === "string" ? rawCtx.noteId : undefined,
          blockId: typeof rawCtx.blockId === "string" ? rawCtx.blockId : undefined,
        }
      : undefined;
    const link = ctx?.noteId && ctx.blockId ? `orx-note://${ctx.noteId}#${ctx.blockId}` : "当前 Noted 笔记的 paper 列表组件";
    const noteId = ctx?.noteId ?? host.currentNoteId;
    const branch = noteId ? host.getEmbeddedBranch?.(noteId) : undefined;
    const sessionId = branch?.sessionId ?? host.currentSessionId;
    const projectId = branch?.projectId || host.currentProjectId;
    const chatLink = sessionId && projectId ? window.location.origin + taskLocation(projectId, sessionId) : "";
    return copyToClipboard(
      appendCopyAiPrompt(
        [
          `文献链接：${link} · 「${target.title}」`,
          `条目 ID：${target.id}`,
          target.paperId ? `arXiv：${target.paperId}` : "",
          target.url ? `链接：${target.url}` : "",
          `阅读状态：${target.status || "待读"}`,
          paperPriority(target)
            ? `优先级：${PAPER_PRIORITIES.find(([v]) => v === target.priority)?.[1]}`
            : "",
          paperTagsFor(target).length ? `标签：${paperTagsFor(target).join("、")}` : "",
          sessionId
            ? `${branch ? `当前子对话：${branch.title}` : "当前对话"}（${sessionId}）${chatLink ? ` ${chatLink}` : ""}`
            : "",
          ...noteBodyLines(target.bodyBlocks),
          "读取组件最新的 propsJson.items，通过条目 ID 定位本条。用 update_widget_in_note 更新本条 bodyBlocks，保留已有正文、媒体、其他条目与 parentId。标明未验证的结论。",
        ]
          .filter(Boolean)
          .join("\n"),
      ),
      "已复制链接",
    );
  };

  function renderBranch(node: PaperBranch, isRoot = false) {
    if (!group?.visible.has(node.item.id)) return null;
    const row = node.item;
    const children = node.children.filter((c) => group.visible.has(c.item.id));
    const isFolded = folded.has(row.id) && !filtering;
    const disabled = !group.matches.has(row.id);
    const isFolder = row.kind === "folder";
    const counts = folderCounts.get(row.id) ?? { total: 0, read: 0 };
    const current = item?.id === row.id;
    const status = paperStatus(row);
    const actionClass = current
      ? "hidden shrink-0 @min-[220px]/mid:inline-flex group-hover/row:inline-flex group-focus-within/row:inline-flex"
      : "hidden shrink-0 group-hover/row:inline-flex group-focus-within/row:inline-flex";
    const deleteClass = `h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-text ${
      current
        ? "hidden @min-[220px]/mid:flex group-hover/row:flex group-focus-within/row:flex"
        : "hidden group-hover/row:flex group-focus-within/row:flex"
    }`;

    return (
      <li key={row.id} className="min-w-0 list-none" data-paper-branch-node={row.id}>
        <div
          className={`bug-ledger-branch group/row flex h-7.5 min-w-0 items-center gap-1.5 rounded-md px-1.5 transition-colors ${
            current ? "bg-surface font-medium text-text shadow-2xs" : "text-subtext hover:bg-surface/65 hover:text-text"
          }`}
          data-current={current || undefined}
        >
          {children.length > 0 && !filtering ? (
            <button
              type="button"
              aria-label={isFolded ? `展开分支：${row.title}` : `折叠分支：${row.title}`}
              aria-pressed={!isFolded}
              onClick={() =>
                setFolded((c) => {
                  const n = new Set(c);
                  if (n.has(row.id)) n.delete(row.id);
                  else n.add(row.id);
                  return n;
                })
              }
              className="flex size-4 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:bg-background hover:text-text"
            >
              {isFolded ? <ChevronRight size={11.5} /> : <ChevronDown size={11.5} />}
            </button>
          ) : (
            <span aria-hidden="true" className="w-1 shrink-0" />
          )}

          {isFolder ? (
            <span aria-hidden="true" className={`shrink-0 ${current ? "text-ink-amber" : "text-muted"}`}>
              {isFolded ? <Folder size={12.5} /> : <FolderOpen size={12.5} />}
            </span>
          ) : row.paperId ? (
            <span
              aria-hidden="true"
              className="inline-flex size-4 shrink-0 items-center justify-center rounded-xs bg-accent-red-subtle text-2xs leading-none font-bold text-ink-red"
            >
              α
            </span>
          ) : (
            <FileText size={12.5} aria-hidden="true" className="shrink-0 text-muted" />
          )}

          {!isFolder && <PaperStatusIcon status={status} />}

          <button
            type="button"
            disabled={disabled}
            aria-current={current ? "true" : undefined}
            title={!isFolder && row.paperId ? `${row.title} (arXiv:${row.paperId})` : row.title}
            onClick={() => {
              setSelection({ rootId: group.root.id, itemId: row.id });
              setRenameId(null);
              setDraft(null);
            }}
            className={`min-w-8 flex-1 cursor-pointer truncate text-start text-xs disabled:cursor-default disabled:text-muted ${
              isRoot || isFolder ? "font-medium" : ""
            }`}
          >
            {row.title}
          </button>

          {isFolder && counts.total > 0 && (
            <span
              data-folder-count={row.id}
              title={`${counts.total} 篇文献：已读 ${counts.read}，未读 ${counts.total - counts.read}`}
              className="shrink-0 rounded bg-surface/80 px-1 py-0.5 font-mono text-2xs tabular-nums text-muted"
            >
              {counts.read}/{counts.total}
            </span>
          )}
          {!isFolder && row.paperId && (
            <span className="hidden shrink-0 rounded bg-background/80 px-1 py-0.5 font-mono text-2xs text-muted @min-[240px]/mid:inline">
              {row.paperId}
            </span>
          )}

          {editable && !disabled && (isFolder ? (
            <>
              <CapsuleIconButton
                className={actionClass}
                ariaLabel={`在「${row.title}」下新建子文件夹`}
                onClick={() => addFolder(row, group.root.id)}
              >
                <FolderPlus size={12} />
              </CapsuleIconButton>
              <CapsuleIconButton
                className={actionClass}
                ariaLabel={`向「${row.title}」添加文献`}
                onClick={() => {
                  setQuickAdd({ parentId: row.id });
                  setQuickValue("");
                }}
              >
                <FilePlus2 size={12} />
              </CapsuleIconButton>
              <ConfirmDeleteButton
                ariaLabel={`删除分支：${row.title}`}
                iconSize={12}
                buttonClassName={deleteClass}
                onDelete={() => deleteItem(row)}
              />
            </>
          ) : (
            <>
              <CapsuleIconButton
                className={actionClass}
                ariaLabel={`为「${row.title}」新建文献分支`}
                onClick={() => addPaper(row, group.root.id, { title: "新文献分支" }, true)}
              >
                <GitBranchPlus size={12} />
              </CapsuleIconButton>
              <ConfirmDeleteButton
                ariaLabel={`删除分支：${row.title}`}
                iconSize={12}
                buttonClassName={deleteClass}
                onDelete={() => deleteItem(row)}
              />
            </>
          ))}
        </div>

        {children.length > 0 && !isFolded && (
          <ul className="m-0 ms-2.5 list-none border-s border-border-variant/70 ps-1.5">
            {children.map((c) => renderBranch(c))}
          </ul>
        )}
      </li>
    );
  }

  const columnScrollClass = `min-h-0 overflow-x-hidden overflow-y-auto px-1.5 py-1.5 [scrollbar-width:thin] ${
    customHeight !== null
      ? "max-h-44 @min-[590px]:max-h-none @min-[590px]:flex-1"
      : "max-h-52 @min-[590px]:max-h-[32rem]"
  }`;

  return (
    <div className="@container" data-paper-list-panes data-paper-custom-height={customHeight ?? undefined}>
      <div
        ref={gridRef}
        className={`bug-ledger-grid min-w-0 border-t border-border-variant/60 ${
          customHeight !== null ? "@min-[590px]:h-[var(--paper-pane-h)]" : ""
        }`}
        style={gridStyle}
      >
        {/* Left column: bookmark-directory-style topic categories */}
        <section aria-label="文献专题" className="flex min-h-0 min-w-0 flex-col overflow-hidden">
          <h3 className="bug-ledger-heading shrink-0">
            <span className="truncate">文献专题</span>
            <span className="flex shrink-0 items-center gap-1">
              <span className="bug-ledger-count">{groups.length}</span>
              {editable && (
                <CapsuleIconButton
                  className="shrink-0"
                  ariaLabel="新建专题"
                  title="新建文献专题"
                  onClick={() => setDraft("")}
                >
                  <Plus size={12.5} />
                </CapsuleIconButton>
              )}
            </span>
          </h3>
          <div className={`${columnScrollClass} flex flex-col gap-0.5`}>
            {groups.map((entry) => {
              const active = group?.root.id === entry.root.id;
              const prio = paperPriority(entry.root);
              const isFolderRoot = entry.root.kind === "folder";
              return (
                <button
                  key={entry.root.id}
                  type="button"
                  aria-current={active ? "true" : undefined}
                  onClick={() => {
                    setSelection({
                      rootId: entry.root.id,
                      itemId: firstPaperIn(entry, entry.visible)?.id ?? entry.root.id,
                    });
                    setRenameId(null);
                    setDraft(null);
                  }}
                  className={`bug-ledger-root flex w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-2 py-1.5 text-start text-xs transition-colors ${
                    active
                      ? "bg-surface font-medium text-text shadow-2xs"
                      : "text-subtext hover:bg-surface/65 hover:text-text"
                  }`}
                >
                  {isFolderRoot ? (
                    active ? (
                      <FolderOpen size={12.5} className="shrink-0 text-ink-amber" />
                    ) : (
                      <Folder size={12.5} className="shrink-0 text-muted" />
                    )
                  ) : (
                    <BookOpen size={12.5} className={`shrink-0 ${active ? "text-accent-blue-strong" : "text-muted"}`} />
                  )}
                  <span className="min-w-0 flex-1 truncate" title={entry.root.title}>
                    {entry.root.title}
                  </span>
                  {prio && (
                    <span className={`shrink-0 rounded px-1 py-0.5 text-2xs ${priorityPill[prio]}`}>
                      {PAPER_PRIORITIES.find(([v]) => v === prio)?.[1]}
                    </span>
                  )}
                  <span
                    className="shrink-0 rounded bg-surface/80 px-1 py-0.5 font-mono text-2xs tabular-nums text-muted"
                    title={`${entry.paperCount} 篇文献：已读 ${entry.readCount}`}
                  >
                    {entry.readCount}/{entry.paperCount}
                  </span>
                </button>
              );
            })}
            {groups.length === 0 && (
              <p className="px-2 py-2.5 text-xs text-muted">
                {filtering ? "没有匹配的文献" : "暂无文献专题"}
              </p>
            )}
          </div>
        </section>

        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="调整「文献专题」栏宽度"
          tabIndex={0}
          data-paper-list-divider="left"
          onPointerDown={beginResize("left")}
          onPointerMove={moveResize}
          onPointerUp={endResize}
          onPointerCancel={endResize}
          onLostPointerCapture={endResize}
          onDoubleClick={() => setStoredLayout(() => ({ ...DEFAULT_PAPER_LAYOUT }))}
          onKeyDown={nudgeResize("left")}
          className="bug-ledger-divider hidden cursor-col-resize touch-none @min-[590px]:block"
        />

        {/* Middle column: bookmark-directory-style folder tree & paper list */}
        <section
          aria-label="文件夹与文献"
          className="@container/mid flex min-h-0 min-w-0 flex-col overflow-hidden border-s border-border-variant/60 @min-[590px]:border-s-0"
        >
          <h3 className="bug-ledger-heading shrink-0">
            <span className="min-w-0 truncate" title={group?.root.title ?? "文件夹与文献"}>
              {group?.root.title ?? "文件夹与文献"}
            </span>
            <span className="flex shrink-0 items-center gap-1">
              <span className="bug-ledger-count">{group?.paperCount ?? 0}</span>
              {editable && group && (
                <>
                  <CapsuleIconButton
                    className="shrink-0"
                    ariaLabel="新建文件夹"
                    onClick={() => addFolder(enclosingFolder(), group.root.id)}
                  >
                    <FolderPlus size={13} />
                  </CapsuleIconButton>
                  <CapsuleIconButton
                    className="shrink-0"
                    ariaLabel="添加文献"
                    active={Boolean(quickAdd)}
                    onClick={() => setQuickAdd((c) => (c ? null : { parentId: enclosingFolder().id }))}
                  >
                    <FilePlus2 size={13} />
                  </CapsuleIconButton>
                </>
              )}
            </span>
          </h3>
          {quickAdd && (
            <form
              data-paper-quick-add
              onSubmit={submitQuickAdd}
              className="mx-1.5 mt-1.5 flex min-w-0 shrink-0 flex-col gap-1 rounded-lg border border-border-variant/70 bg-surface/40 px-2 py-1.5"
            >
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="min-w-0 flex-1 truncate text-2xs text-muted">
                  添加至：{byId.get(quickAdd.parentId)?.title ?? group?.root.title ?? ""}
                </span>
                <button
                  type="button"
                  className="shrink-0 cursor-pointer text-2xs text-muted hover:text-text"
                  onClick={() => {
                    setQuickAdd(null);
                    setQuickValue("");
                  }}
                >
                  取消
                </button>
              </div>
              <div className="flex min-w-0 items-center gap-1">
                <input
                  ref={quickAddRef}
                  aria-label="快速添加文献"
                  value={quickValue}
                  placeholder="粘贴 arXiv/alphaXiv 链接或输入论文标题，回车添加…"
                  onChange={(e) => setQuickValue(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.nativeEvent.isComposing && e.key === "Enter") {
                      e.preventDefault();
                      return;
                    }
                    if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      setQuickAdd(null);
                      setQuickValue("");
                    }
                  }}
                  className="orx-ghost-input h-6 min-w-0 flex-1 rounded px-1 text-xs text-text placeholder:text-muted"
                />
                <button
                  type="submit"
                  aria-label="确认添加文献"
                  disabled={!quickValue.trim()}
                  className="grid size-5 shrink-0 cursor-pointer place-items-center rounded bg-text text-background disabled:opacity-40"
                >
                  <Check size={11} />
                </button>
              </div>
            </form>
          )}
          <div className={columnScrollClass}>
            {group && <ul className="m-0 flex list-none flex-col gap-0.5 p-0">{renderBranch(group.tree, true)}</ul>}
          </div>
        </section>

        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="调整「文件夹与文献」栏宽度"
          tabIndex={0}
          data-paper-list-divider="mid"
          onPointerDown={beginResize("mid")}
          onPointerMove={moveResize}
          onPointerUp={endResize}
          onPointerCancel={endResize}
          onLostPointerCapture={endResize}
          onDoubleClick={() => setStoredLayout(() => ({ ...DEFAULT_PAPER_LAYOUT }))}
          onKeyDown={nudgeResize("mid")}
          className="bug-ledger-divider hidden cursor-col-resize touch-none @min-[590px]:block"
        />

        {/* Right column: reading pane */}
        <section
          aria-label="文献详情"
          className="col-span-2 flex min-h-0 min-w-0 flex-col overflow-hidden border-t border-border-variant/60 @min-[590px]:col-span-1 @min-[590px]:border-t-0"
        >
          {draft !== null ? (
            <form className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-y-auto p-3" onSubmit={createRoot}>
              <div className="flex items-center gap-1.5 text-xs">
                <BookOpen size={12} className="text-ink-amber" />
                <span className="font-medium text-text">新建文献专题</span>
              </div>
              <div className="rounded-xl border border-border-variant/70 bg-surface/35 p-2.5">
                <input
                  id={draftId}
                  aria-label="新专题名称"
                  autoFocus
                  value={draft}
                  placeholder="例如：三维场景重建"
                  onChange={(e) => setDraft(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.nativeEvent.isComposing && e.key === "Enter") {
                      e.preventDefault();
                      return;
                    }
                    if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      setDraft(null);
                    }
                  }}
                  className="orx-ghost-input block w-full text-sm text-text placeholder:text-muted"
                />
                <div className="mt-1.5 flex items-center justify-end gap-1.5 text-xs">
                  <button
                    type="button"
                    className="h-6.5 rounded-md px-2 text-subtext hover:bg-surface"
                    onClick={() => setDraft(null)}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    className="h-6.5 rounded-md bg-text px-2.5 font-medium text-background disabled:opacity-40"
                    disabled={!draft.trim()}
                  >
                    创建
                  </button>
                </div>
              </div>
            </form>
          ) : item && (
            <div
              data-paper-detail-shell
              className={`flex min-h-0 min-w-0 flex-col overflow-hidden ${
                customHeight !== null
                  ? "h-[var(--paper-detail-narrow-h)] @min-[590px]:h-auto @min-[590px]:flex-1"
                  : "h-[28rem] @min-[590px]:h-[34rem]"
              }`}
            >
              <PaperListThirdColumn
                key={item.id}
                item={item}
                editable={editable}
                dark={dark}
                layoutScopeKey={layoutKey}
                autofocusTitle={renameId === item.id}
                onPatchItem={patchItem}
                onRenameTitle={renameItem}
                onEditTags={editTags}
                onCopyItem={copyItem}
              />
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
