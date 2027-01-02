import { lazy, Suspense, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { VALID_LINK_PROTOCOLS } from "@blocknote/core/extensions";
import type { PartialBlock } from "@blocknote/core";
import { zh } from "@blocknote/core/locales";
import { useBlockNoteEditor, useCreateBlockNote } from "@blocknote/react";
import { BlockNoteView } from "@blocknote/shadcn";
import { Menu } from "@base-ui/react/menu";
import {
  Check, ChevronDown, ExternalLink, FileText, Globe, Highlighter, Link2, ListChecks,
  Loader2, Maximize2, Minimize2, NotebookPen, Pencil, RefreshCw, Tag,
} from "lucide-react";
import { releaseNoteCardSelection } from "../../blockActionHelpers";
import { MenuItem, showAlert, WorkspaceDomContext } from "../../host";
import { NoteEditorBoundary, useEditorTables } from "../../NoteEditorBoundary";
import { NotesLinkToolbar } from "../../NotesLinkToolbar";
import { alphaXivAbsUrl, extractAlphaXivPaperId, uploadNoteMediaFile, type NoteBlockLike } from "../../notesStore";
import { CapsuleIconButton, NotesSegmentedTabs } from "../../NotesUiPrimitives";
import { extractPaperAcademicDigest, fetchPaperOverviewCached, fetchPaperOverviewRefresh } from "./PaperCitationSystem";
import {
  PAPER_PRIORITIES, PAPER_STATUSES, alphaXivPdfReaderUrl, alphaXivZhAbsUrl, appendPaperNoteLines,
  arxivAbsUrl, extractCleanPaperId, formatPdfPageTag, formatPdfSelectionQuote, paperPdfReaderMode,
  paperStatus, parsePaperInput, resolveSafePaperPdfFrameUrl,
  type PaperItem, type PaperPdfReaderMode, type PaperPdfSelection, type PaperStatus, type PaperThirdTab,
} from "./paperListModel";
import { PaperOverview } from "./PaperOverview";
import { normalizeCleanPaperId, prefetchPaperPdf } from "./paperPdfPrefetch";
import { PaperQuickAskWidget } from "./PaperQuickAskWidget";

const LazyFastPaperPdfViewer = lazy(() =>
  import("./FastPaperPdfViewer").then((mod) => ({ default: mod.FastPaperPdfViewer })),
);

const THIRD_TABS: readonly { id: PaperThirdTab; label: string; icon: React.ReactNode }[] = [
  { id: "alphaxiv", label: "导读 / 摘要", icon: <Globe size={11.5} /> },
  { id: "pdf", label: "原文 PDF", icon: <FileText size={11.5} /> },
  { id: "notes", label: "文献笔记", icon: <NotebookPen size={11.5} /> },
];

const statusDot: Record<PaperStatus, string> = {
  待读: "bg-muted",
  在读: "bg-accent-blue",
  已读: "bg-accent-green",
  已归档: "bg-border-strong",
};

const statusTone: Record<PaperStatus, string> = {
  待读: "border-border-variant bg-surface/60 text-subtext",
  在读: "border-accent-blue-border bg-accent-blue-subtle text-accent-blue-strong",
  已读: "border-accent-green-border bg-accent-green-subtle text-ink-green",
  已归档: "border-border-variant bg-surface/40 text-muted",
};

const paperNewId = (): string => `pb-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
const toEditorPartialBlocks = (blocks: readonly unknown[]): PartialBlock[] => {
  const ok = (v: readonly unknown[]): v is PartialBlock[] => Array.isArray(v);
  return ok(blocks) ? blocks : [];
};
const toNoteBlocks = (blocks: readonly unknown[]): NoteBlockLike[] => {
  const ok = (v: readonly unknown[]): v is NoteBlockLike[] => Array.isArray(v);
  return ok(blocks) ? blocks : [];
};

function PaperTitle({
  item, autofocus, onRename,
}: {
  item: PaperItem; autofocus: boolean; onRename: (title: string) => void;
}) {
  const [value, setValue] = useState(item.title);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => { setValue(item.title); }, [item.id, item.title]);
  useEffect(() => {
    if (autofocus) {
      input.current?.focus();
      input.current?.select();
    }
  }, [autofocus, item.id]);
  const commit = () => {
    const next = value.trim();
    if (next && next !== item.title) onRename(next);
    else setValue(item.title);
  };
  return (
    <input
      ref={input}
      aria-label="文献标题"
      value={value}
      title={item.title}
      onChange={(e) => setValue(e.currentTarget.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Enter") {
          e.preventDefault();
          commit();
          e.currentTarget.blur();
        } else if (e.key === "Escape") {
          e.preventDefault();
          setValue(item.title);
          e.currentTarget.blur();
        }
      }}
      className="orx-ghost-input min-w-0 flex-1 truncate text-xs font-semibold text-text"
    />
  );
}

function PaperNoteEditor({
  item, editable, dark, onSave,
}: {
  item: PaperItem; editable: boolean; dark: boolean; onSave: (blocks: NoteBlockLike[]) => void;
}) {
  const { schema } = useBlockNoteEditor();
  const rawBody = useMemo<NoteBlockLike[]>(
    () => (Array.isArray(item.bodyBlocks) ? item.bodyBlocks : []),
    [item.bodyBlocks],
  );
  const { blocks: body, notice } = useEditorTables(rawBody);
  const editor = useCreateBlockNote({
    schema,
    dictionary: zh,
    initialContent: body.length ? toEditorPartialBlocks(body) : undefined,
    uploadFile: async (file) => (await uploadNoteMediaFile(file)).url,
    links: {
      isValidLink: (href) => {
        if (/^orx-note:\/\/[\w-]+(?:#[\w-]+)?$/.test(href)) return true;
        try {
          return VALID_LINK_PROTOCOLS.includes(new URL(href, window.location.href).protocol.slice(0, -1));
        } catch {
          return false;
        }
      },
    },
  });
  const source = useRef(JSON.stringify(body));
  const replacing = useRef(false);
  useEffect(() => {
    const next = JSON.stringify(body);
    if (next === source.current) return;
    source.current = next;
    replacing.current = true;
    try {
      editor.replaceBlocks(editor.document, toEditorPartialBlocks(body.length ? body : [{ type: "paragraph" }]));
    } finally {
      replacing.current = false;
    }
  }, [body, editor]);

  return (
    <div
      className="orx-notes-editor orx-note-content min-w-0 flex-1 [&_.bn-editor]:px-3.5 [&_.bn-editor]:pt-2"
      data-paper-note-editor
      onFocusCapture={(e) => releaseNoteCardSelection(editor, e.target)}
    >
      {notice}
      <BlockNoteView
        editor={editor}
        editable={editable}
        theme={dark ? "dark" : "light"}
        sideMenu={false}
        linkToolbar={false}
        onChange={() => {
          if (!editable || replacing.current) return;
          const blocks = toNoteBlocks(editor.document);
          const next = JSON.stringify(blocks);
          if (next === source.current) return;
          source.current = next;
          onSave(blocks);
        }}
      >
        <NotesLinkToolbar />
      </BlockNoteView>
    </div>
  );
}

function PaperBindField({
  initial, placeholder, onSubmit, onCancel,
}: {
  initial: string; placeholder: string; onSubmit: (raw: string) => void; onCancel: () => void;
}) {
  const [value, setValue] = useState(initial);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);
  return (
    <input
      ref={input}
      aria-label="绑定 arXiv 或 PDF 链接"
      value={value}
      placeholder={placeholder}
      className="orx-ghost-input h-6 min-w-0 flex-1 rounded border border-border-variant bg-background px-1.5 font-mono text-xs text-text placeholder:font-sans placeholder:text-muted focus-visible:outline-2 focus-visible:outline-focus"
      onChange={(e) => setValue(e.currentTarget.value)}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Enter") {
          e.preventDefault();
          e.stopPropagation();
          const next = value.trim();
          if (next) onSubmit(next);
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onCancel();
        }
      }}
    />
  );
}

export default function PaperListThirdColumn({
  item, editable, dark, autofocusTitle, onPatchItem, onRenameTitle, onEditTags, onCopyItem,
}: {
  item: PaperItem; editable: boolean; dark: boolean; autofocusTitle: boolean; layoutScopeKey: string | null;
  onPatchItem: (id: string, patch: Partial<PaperItem>) => void;
  onRenameTitle: (item: PaperItem, title: string) => void;
  onEditTags: (item: PaperItem) => void;
  onCopyItem: (item: PaperItem) => Promise<boolean>;
}) {
  const workspaceDom = useContext(WorkspaceDomContext);
  const columnRef = useRef<HTMLDivElement>(null);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const [fullscreen, setFullscreen] = useState(false);
  const portalContainer = fullscreen ? columnRef.current ?? undefined : workspaceDom.portalContainer;
  useEffect(() => {
    const sync = () => setFullscreen(document.fullscreenElement === columnRef.current);
    document.addEventListener("fullscreenchange", sync);
    return () => document.removeEventListener("fullscreenchange", sync);
  }, []);

  const toggleFullscreen = async () => {
    const col = columnRef.current;
    if (!col) return;
    try {
      if (document.fullscreenElement === col) await document.exitFullscreen();
      else await col.requestFullscreen();
    } catch {
      showAlert("当前浏览器无法切换全屏", "error");
    }
  };

  const resolvedId = useMemo(
    () =>
      extractCleanPaperId(item.paperId) ||
      extractCleanPaperId(item.url) ||
      extractCleanPaperId(item.pdfUrl) ||
      item.paperId ||
      extractAlphaXivPaperId(item.url || "") ||
      "",
    [item.paperId, item.pdfUrl, item.url],
  );
  const cleanId = normalizeCleanPaperId(resolvedId);
  const cleanIdRef = useRef(cleanId);
  cleanIdRef.current = cleanId;
  const directPdfUrl = useMemo(
    () => resolveSafePaperPdfFrameUrl(item.pdfUrl) || resolveSafePaperPdfFrameUrl(item.url, { requirePdfPath: true }),
    [item.pdfUrl, item.url],
  );

  const [tab, setTab] = useState<PaperThirdTab>(
    () => item.activeView || (item.kind !== "folder" && resolvedId ? "alphaxiv" : "notes"),
  );
  const [pdfMode, setPdfMode] = useState<PaperPdfReaderMode>(() => paperPdfReaderMode(item.pdfReaderMode));
  useEffect(() => {
    if (item.pdfReaderMode) setPdfMode(paperPdfReaderMode(item.pdfReaderMode));
  }, [item.pdfReaderMode]);

  const [binding, setBinding] = useState(false);
  const [nearViewport, setNearViewport] = useState(false);
  useEffect(() => {
    const col = columnRef.current;
    if (!col || typeof IntersectionObserver === "undefined") {
      setNearViewport(true);
      return undefined;
    }
    const rect = col.getBoundingClientRect();
    const viewH = typeof window !== "undefined" ? window.innerHeight || 900 : 900;
    if (rect.top < viewH + 240 && rect.bottom >= -240) {
      setNearViewport(true);
      return undefined;
    }
    const obs = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setNearViewport(true);
          obs.disconnect();
        }
      },
      { rootMargin: "240px 0px" },
    );
    obs.observe(col);
    return () => obs.disconnect();
  }, []);

  const [alphaXivView, setAlphaXivView] = useState<"overview" | "embed">("overview");
  const [frameNonce, setFrameNonce] = useState(0);
  const [overviewMd, setOverviewMd] = useState(() => item.overviewCache ?? "");
  const [zhTitle, setZhTitle] = useState("");
  const [overviewError, setOverviewError] = useState<string | null>(null);
  const [overviewRefreshing, setOverviewRefreshing] = useState(false);
  const [pdfPage, setPdfPage] = useState<{ page: number; totalPages: number }>({ page: 1, totalPages: 0 });
  const [livePdfSelection, setLivePdfSelection] = useState<PaperPdfSelection | null>(null);
  const [latchedPdfSelection, setLatchedPdfSelection] = useState<PaperPdfSelection | null>(null);
  const [quickAskOpen, setQuickAskOpen] = useState(false);
  const [copiedLink, setCopiedLink] = useState(false);

  const overviewReqSeq = useRef(0);
  const cacheRef = useRef(item.overviewCache ?? "");
  const requestedFor = useRef("");
  const activePdfSelection = latchedPdfSelection ?? livePdfSelection;

  useEffect(() => {
    if (nearViewport && cleanId) prefetchPaperPdf(cleanId);
  }, [cleanId, nearViewport]);
  useEffect(() => {
    if (typeof item.overviewCache === "string" && item.overviewCache !== cacheRef.current) {
      cacheRef.current = item.overviewCache;
    }
  }, [item.overviewCache]);

  const persistCache = useCallback(
    (forId: string, markdown: string) => {
      if (!editable || !markdown || !mountedRef.current || cleanIdRef.current !== forId) return;
      const next = markdown.slice(0, 12000);
      if (next === cacheRef.current) return;
      cacheRef.current = next;
      onPatchItem(item.id, { overviewCache: next });
    },
    [editable, item.id, onPatchItem],
  );

  // Race-safe overview fetch: checks `reqId === overviewReqSeq.current && cleanIdRef.current === targetId`.
  const loadOverview = useCallback(
    async (targetId: string, refresh: boolean) => {
      if (!targetId) return;
      const reqId = (overviewReqSeq.current += 1);
      if (refresh) setOverviewRefreshing(true);
      setOverviewError(null);
      try {
        const res = refresh ? await fetchPaperOverviewRefresh(targetId) : await fetchPaperOverviewCached(targetId);
        if (!mountedRef.current || reqId !== overviewReqSeq.current || cleanIdRef.current !== targetId) return;
        setOverviewMd(res.markdown || "");
        setZhTitle(res.zhTitle || "");
        setOverviewError(null);
        persistCache(targetId, res.markdown || "");
      } catch (err) {
        if (!mountedRef.current || reqId !== overviewReqSeq.current || cleanIdRef.current !== targetId) return;
        const msg = err instanceof Error ? err.message : String(err);
        setOverviewError(msg);
        if (refresh) showAlert(`刷新导读失败：${msg}`, "error");
      } finally {
        if (mountedRef.current && reqId === overviewReqSeq.current) setOverviewRefreshing(false);
      }
    },
    [persistCache],
  );

  useEffect(() => {
    setZhTitle("");
    setOverviewError(null);
    setLivePdfSelection(null);
    setLatchedPdfSelection(null);
    if (!cleanId) {
      overviewReqSeq.current += 1;
      requestedFor.current = "";
      setOverviewMd("");
      setOverviewRefreshing(false);
      return;
    }
    if (!nearViewport || requestedFor.current === cleanId) return;
    requestedFor.current = cleanId;
    setOverviewMd(cacheRef.current);
    void loadOverview(cleanId, false);
  }, [cleanId, loadOverview, nearViewport]);

  const switchTab = useCallback(
    (next: PaperThirdTab) => {
      setNearViewport(true);
      setTab(next);
      if (editable && item.activeView !== next) onPatchItem(item.id, { activeView: next });
    },
    [editable, item.activeView, item.id, onPatchItem],
  );

  const switchPdfMode = useCallback(
    (nextMode: PaperPdfReaderMode) => {
      setPdfMode(nextMode);
      if (editable && item.pdfReaderMode !== nextMode) onPatchItem(item.id, { pdfReaderMode: nextMode });
    },
    [editable, item.id, item.pdfReaderMode, onPatchItem],
  );

  const applyBinding = useCallback(
    (raw: string) => {
      const parsed = parsePaperInput(raw);
      const nextPdf =
        resolveSafePaperPdfFrameUrl(raw, { requirePdfPath: true }) ||
        (parsed.url ? resolveSafePaperPdfFrameUrl(parsed.url, { requirePdfPath: true }) : "");
      const nextId = parsed.paperId ? normalizeCleanPaperId(parsed.paperId) : "";
      if (!nextId && !nextPdf) {
        showAlert("请输入 arXiv 编号（如 2410.24221）或有效的 .pdf 链接", "error");
        return;
      }
      const patch: Partial<PaperItem> = nextId
        ? { paperId: nextId, url: parsed.url || alphaXivAbsUrl(nextId), pdfUrl: "", overviewCache: "" }
        : { pdfUrl: nextPdf, url: nextPdf, paperId: "", overviewCache: "" };
      if (parsed.title && (!item.title || item.title === "新文献分支")) patch.title = parsed.title;
      cacheRef.current = "";
      requestedFor.current = "";
      cleanIdRef.current = nextId;
      setOverviewMd("");
      setZhTitle("");
      setBinding(false);
      onPatchItem(item.id, patch);
    },
    [item.id, item.title, onPatchItem],
  );

  const appendTextToNotes = useCallback(
    (text: string, alertMsg: string) => {
      if (!editable) return;
      const nextBlocks = appendPaperNoteLines(item.bodyBlocks, text, paperNewId);
      if (nextBlocks) onPatchItem(item.id, { bodyBlocks: nextBlocks });
      showAlert(alertMsg, "success");
    },
    [editable, item.bodyBlocks, item.id, onPatchItem],
  );

  const excerptPdfSelectionToNotes = useCallback(
    (sel: PaperPdfSelection) => {
      appendTextToNotes(formatPdfSelectionQuote(sel), `已摘录 ${formatPdfPageTag(sel.page, sel.endPage)} 到文献笔记`);
      setLatchedPdfSelection(null);
      setLivePdfSelection(null);
    },
    [appendTextToNotes],
  );

  const handleAskPdfSelection = useCallback((sel: PaperPdfSelection) => {
    setLatchedPdfSelection(sel);
    setQuickAskOpen(true);
  }, []);

  const digest = useMemo(() => extractPaperAcademicDigest(overviewMd, zhTitle || item.title), [item.title, overviewMd, zhTitle]);
  const alphaXivPdfHref = cleanId ? alphaXivPdfReaderUrl(cleanId) : "";
  const alphaXivEmbedUrl = cleanId ? alphaXivZhAbsUrl(cleanId) : "";
  const absHref = cleanId ? alphaXivAbsUrl(cleanId) : item.url || "";
  const arxivHref = cleanId ? arxivAbsUrl(cleanId) : "";

  const bindGuide = (hint: string) => (
    <div className="rounded-lg border border-dashed border-border-variant bg-surface/30 p-2.5" data-paper-bind-guide>
      <p className="mb-1.5 text-2xs text-muted">{hint}</p>
      {editable && (
        <PaperBindField
          initial={cleanId || directPdfUrl}
          placeholder="粘贴 arXiv 编号或 PDF 链接，回车绑定"
          onSubmit={applyBinding}
          onCancel={() => setBinding(false)}
        />
      )}
    </div>
  );

  const status = paperStatus(item);

  return (
    <WorkspaceDomContext.Provider value={{ ...workspaceDom, portalContainer }}>
      <div
        ref={columnRef}
        className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden fullscreen:bg-background"
        data-paper-third-column
      >
        {/* Clean frameless-consistent item heading */}
        <div className="bug-ledger-heading bug-ledger-detail-heading shrink-0">
          {editable ? (
            <PaperTitle item={item} autofocus={autofocusTitle} onRename={(t) => onRenameTitle(item, t)} />
          ) : (
            <span className="min-w-0 flex-1 truncate text-xs font-semibold text-text">{item.title}</span>
          )}
          {editable ? (
            <>
              <Menu.Root>
                <Menu.Trigger
                  aria-label="设置优先级"
                  className="inline-flex h-6 shrink-0 cursor-pointer items-center rounded border border-border-variant bg-surface/60 px-1.5 text-2xs text-subtext hover:border-border hover:text-text"
                >
                  {PAPER_PRIORITIES.find(([k]) => k === item.priority)?.[1] ?? "优先级"}
                </Menu.Trigger>
                <Menu.Portal container={portalContainer}>
                  <Menu.Positioner align="end" sideOffset={4} className="z-100">
                    <Menu.Popup
                      aria-label="优先级"
                      className="option-menu min-w-32 rounded-md border border-border bg-background p-1 shadow-menu"
                    >
                      {PAPER_PRIORITIES.map(([k, label]) => (
                        <MenuItem key={k} onClick={() => onPatchItem(item.id, { priority: k })}>
                          <span className="flex-1">{label}</span>
                          {item.priority === k && <Check size={12} />}
                        </MenuItem>
                      ))}
                      {item.priority && (
                        <MenuItem onClick={() => onPatchItem(item.id, { priority: undefined })}>清除优先级</MenuItem>
                      )}
                    </Menu.Popup>
                  </Menu.Positioner>
                </Menu.Portal>
              </Menu.Root>
              <Menu.Root>
                <Menu.Trigger
                  aria-label="设置状态"
                  className={`inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-full border px-2 text-2xs font-medium hover:opacity-85 ${statusTone[status]}`}
                >
                  <span className={`size-1.5 rounded-full ${statusDot[status]}`} />
                  <span>{status}</span>
                  <ChevronDown size={10} className="opacity-65" />
                </Menu.Trigger>
                <Menu.Portal container={portalContainer}>
                  <Menu.Positioner align="end" sideOffset={4} className="z-100">
                    <Menu.Popup
                      aria-label="状态"
                      className="option-menu min-w-32 rounded-md border border-border bg-background p-1 shadow-menu"
                    >
                      {PAPER_STATUSES.map((st) => (
                        <MenuItem key={st} onClick={() => onPatchItem(item.id, { status: st })}>
                          <span className={`size-1.5 rounded-full ${statusDot[st]}`} />
                          <span className="flex-1">{st}</span>
                          {status === st && <Check size={12} />}
                        </MenuItem>
                      ))}
                    </Menu.Popup>
                  </Menu.Positioner>
                </Menu.Portal>
              </Menu.Root>
            </>
          ) : (
            <span className={`inline-flex h-6 shrink-0 items-center gap-1 rounded-full border px-2 text-2xs font-medium ${statusTone[status]}`}>
              <span className={`size-1.5 rounded-full ${statusDot[status]}`} />
              {status}
            </span>
          )}
          <button
            type="button"
            data-paper-copy-link
            aria-label="复制链接"
            title="复制链接"
            onClick={() => {
              void onCopyItem(item).then((ok) => {
                if (ok) {
                  setCopiedLink(true);
                  window.setTimeout(() => setCopiedLink(false), 1400);
                }
              });
            }}
            className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded border border-border-variant bg-surface/60 px-1.5 text-2xs text-subtext hover:border-border hover:text-text"
          >
            {copiedLink ? <Check size={11} className="text-ink-green" /> : <Link2 size={11} />}
            <span>复制链接</span>
          </button>
          {editable && (
            <CapsuleIconButton
              className="shrink-0"
              ariaLabel="编辑标签"
              title="编辑标签"
              onClick={() => onEditTags(item)}
            >
              <Tag size={12} />
            </CapsuleIconButton>
          )}
          <CapsuleIconButton
            className="shrink-0"
            ariaLabel={fullscreen ? "退出全屏" : "全屏阅读"}
            title={fullscreen ? "退出全屏" : "全屏阅读"}
            onClick={() => void toggleFullscreen()}
          >
            {fullscreen ? <Minimize2 size={12} /> : <Maximize2 size={12} />}
          </CapsuleIconButton>
        </div>

        {/* Mode switcher + direct alphaXiv /pdf & /abs links */}
        <div className="flex min-h-8.5 shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-border-variant/70 bg-surface/25 px-2.5 py-1">
          <NotesSegmentedTabs<PaperThirdTab> size="xs" value={tab} onChange={switchTab} items={THIRD_TABS} />
          <div className="ms-auto flex min-w-0 shrink-0 items-center gap-1">
            {binding ? (
              <PaperBindField
                initial={cleanId || directPdfUrl}
                placeholder="arXiv 编号或 PDF 链接，回车绑定"
                onSubmit={applyBinding}
                onCancel={() => setBinding(false)}
              />
            ) : cleanId || directPdfUrl ? (
              <>
                <span data-paper-binding-badge className="shrink-0 rounded bg-surface px-1.5 py-0.5 font-mono text-2xs text-subtext">
                  {cleanId ? `arXiv:${cleanId}` : "PDF 直链"}
                </span>
                {editable && (
                  <CapsuleIconButton
                    ariaLabel="编辑 arXiv 编号或 PDF 链接"
                    title="编辑 arXiv 编号或 PDF 链接"
                    onClick={() => setBinding(true)}
                  >
                    <Pencil size={11} />
                  </CapsuleIconButton>
                )}
                {alphaXivPdfHref && (
                  <a
                    href={alphaXivPdfHref}
                    target="_blank"
                    rel="noopener noreferrer"
                    data-paper-open-alphaxiv-pdf
                    aria-label="在 alphaXiv 阅读器打开 (/pdf)"
                    title="在 alphaXiv 阅读器打开 (/pdf)，已登录用户可直接在线批注并同步助手"
                    className="inline-flex h-6 shrink-0 items-center gap-1 rounded border border-accent-blue-border bg-accent-blue-subtle/60 px-1.5 text-2xs font-medium text-accent-blue-strong no-underline hover:bg-accent-blue-subtle"
                  >
                    <Highlighter size={10.5} />
                    <span>在 alphaXiv 阅读器打开 (/pdf)</span>
                  </a>
                )}
                {absHref && (
                  <a
                    href={absHref}
                    target="_blank"
                    rel="noopener noreferrer"
                    data-paper-open-alphaxiv-abs
                    aria-label="外部打开 alphaXiv (/abs)"
                    title="在 alphaXiv 摘要页打开 (/abs)"
                    className="inline-flex h-6 shrink-0 items-center gap-0.5 rounded px-1.5 text-2xs text-muted no-underline hover:bg-surface hover:text-text"
                  >
                    <span>/abs</span>
                    <ExternalLink size={10} />
                  </a>
                )}
                {arxivHref && (
                  <a
                    href={arxivHref}
                    target="_blank"
                    rel="noopener noreferrer"
                    data-paper-open-arxiv-abs
                    aria-label="外部打开 arXiv 原站"
                    title="在 arXiv 原站打开"
                    className="hidden h-6 shrink-0 items-center gap-0.5 rounded px-1.5 text-2xs text-muted no-underline hover:bg-surface hover:text-text sm:inline-flex"
                  >
                    <span>arXiv</span>
                    <ExternalLink size={10} />
                  </a>
                )}
              </>
            ) : editable ? (
              <button
                type="button"
                onClick={() => setBinding(true)}
                className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded border border-border-variant bg-surface/60 px-1.5 text-2xs text-subtext hover:border-border hover:text-text"
              >
                <Link2 size={10.5} />
                <span>绑定 arXiv / PDF</span>
              </button>
            ) : null}
          </div>
        </div>

        {/* Reading pane body + bottom-right floating 问 OpenResearch quick-ask widget (stays accessible in fullscreen!) */}
        <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden" data-paper-third-body>
          {nearViewport && tab === "alphaxiv" && (
            <div data-paper-view="alphaxiv" className="flex min-h-0 flex-1 flex-col overflow-hidden">
              {cleanId ? (
                <>
                  <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border-variant/60 bg-background/80 px-2.5 py-1 text-2xs">
                    <div className="flex items-center gap-1">
                      <button
                        type="button"
                        onClick={() => setAlphaXivView("overview")}
                        className={`cursor-pointer rounded px-2 py-0.5 ${
                          alphaXivView === "overview" ? "bg-text font-medium text-background" : "text-subtext hover:bg-surface"
                        }`}
                      >
                        中文 AI 导读
                      </button>
                      <button
                        type="button"
                        onClick={() => setAlphaXivView("embed")}
                        className={`cursor-pointer rounded px-2 py-0.5 ${
                          alphaXivView === "embed" ? "bg-text font-medium text-background" : "text-subtext hover:bg-surface"
                        }`}
                      >
                        alphaXiv 原页
                      </button>
                    </div>
                    <div className="flex items-center gap-1">
                      {editable && overviewMd && alphaXivView === "overview" && (
                        <button
                          type="button"
                          onClick={() =>
                            appendTextToNotes(
                              [
                                "【四要素精读】",
                                `任务：${digest.task}`,
                                `问题：${digest.problem}`,
                                `方法：${digest.method}`,
                                `结果：${digest.results}`,
                              ].join("\n"),
                              "已沉淀四要素到文献笔记",
                            )
                          }
                          className="inline-flex h-5.5 cursor-pointer items-center gap-1 rounded px-1.5 text-subtext hover:bg-surface hover:text-text"
                        >
                          <ListChecks size={10} />
                          <span>沉淀四要素</span>
                        </button>
                      )}
                      <button
                        type="button"
                        data-paper-alphaxiv-reload
                        aria-label="重新加载 alphaXiv 页面"
                        onClick={() => {
                          if (alphaXivView === "overview") void loadOverview(cleanId, true);
                          else setFrameNonce((n) => n + 1);
                        }}
                        className="inline-flex h-5.5 cursor-pointer items-center gap-1 rounded px-1.5 text-subtext hover:bg-surface hover:text-text"
                      >
                        <RefreshCw size={10} className={overviewRefreshing ? "motion-safe:animate-spin" : undefined} />
                        <span>刷新</span>
                      </button>
                    </div>
                  </div>
                  {alphaXivView === "overview" ? (
                    <div className="min-h-0 flex-1 overflow-y-auto p-3 pb-14 [scrollbar-width:thin]">
                      {zhTitle && <h4 className="mb-2 text-xs font-semibold text-text">{zhTitle}</h4>}
                      {overviewMd ? (
                        <PaperOverview markdown={overviewMd} />
                      ) : overviewError ? (
                        <div className="py-6 text-center text-xs text-subtext">{overviewError}</div>
                      ) : (
                        <div className="flex items-center gap-1.5 py-6 text-xs text-muted">
                          <Loader2 size={13} className="motion-safe:animate-spin" />
                          <span>正在拉取中文 AI 导读…</span>
                        </div>
                      )}
                    </div>
                  ) : (
                    <iframe
                      key={`${cleanId}:${frameNonce}`}
                      data-paper-alphaxiv-frame
                      title={`alphaXiv · ${item.title}`}
                      src={alphaXivEmbedUrl}
                      className="min-h-0 w-full flex-1 border-0 bg-background"
                    />
                  )}
                </>
              ) : (
                <div className="flex flex-col gap-2 overflow-y-auto p-3 text-xs">
                  <div className="rounded-lg border border-border-variant bg-surface/40 p-2.5 text-subtext">
                    <span className="font-medium text-text">这篇文献还没有绑定 arXiv 编号。</span>
                    <p className="mt-1 text-muted">粘贴编号或 alphaXiv 链接即可直接查看中文 AI 导读与原文 PDF。</p>
                  </div>
                  {bindGuide("例如：2410.24221，或 https://www.alphaxiv.org/zh/abs/2410.24221")}
                </div>
              )}
            </div>
          )}

          {nearViewport && tab === "pdf" && (
            <div data-paper-view="pdf" className="flex min-h-0 flex-1 flex-col overflow-hidden">
              {cleanId ? (
                <Suspense fallback={null}>
                  <LazyFastPaperPdfViewer
                    paperId={cleanId}
                    title={zhTitle || item.title}
                    className="min-h-0 flex-1"
                    readerMode={pdfMode}
                    onReaderModeChange={switchPdfMode}
                    onPageChange={(page, totalPages) => setPdfPage({ page, totalPages })}
                    onSelectionChange={setLivePdfSelection}
                    onAskSelection={handleAskPdfSelection}
                    onExcerptSelection={editable ? excerptPdfSelectionToNotes : undefined}
                    onInsertAnnotationsMarkdown={
                      editable ? (md) => appendTextToNotes(md, "已汇总批注到文献笔记") : undefined
                    }
                  />
                </Suspense>
              ) : directPdfUrl ? (
                <iframe title={item.title} src={directPdfUrl} className="min-h-0 w-full flex-1 border-0" />
              ) : (
                <div className="min-h-0 flex-1 overflow-y-auto p-3 text-xs">
                  {bindGuide("绑定 arXiv 编号或 .pdf 直链以打开原文阅读器。")}
                </div>
              )}
            </div>
          )}

          {tab === "notes" && (
            <div data-paper-view="notes" className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto pb-14 [scrollbar-width:thin]">
              <NoteEditorBoundary key={item.id} id={item.id}>
                <PaperNoteEditor
                  item={item}
                  editable={editable}
                  dark={dark}
                  onSave={(blocks) => onPatchItem(item.id, { bodyBlocks: blocks })}
                />
              </NoteEditorBoundary>
            </div>
          )}

          <PaperQuickAskWidget
            paperTitle={zhTitle || item.title}
            arxivId={cleanId}
            currentPage={tab === "pdf" ? pdfPage.page : undefined}
            selectedExcerpt={activePdfSelection}
            overviewMarkdown={overviewMd}
            open={quickAskOpen}
            onOpenChange={setQuickAskOpen}
            onClearSelection={() => {
              setLatchedPdfSelection(null);
              setLivePdfSelection(null);
            }}
          />
        </div>
      </div>
    </WorkspaceDomContext.Provider>
  );
}
