import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Bookmark,
  BookmarkPlus,
  Bot,
  Camera,
  ChevronDown,
  Clock,
  CopyPlus,
  Diff,
  Eye,
  History,
  Loader2,
  RotateCcw,
  Undo2,
} from "lucide-react";
import { Button, showAlert } from "./host";
import {
  computeLineDiff,
  createNoteVersionSnapshot,
  deleteNoteVersionSnapshot,
  fetchNoteHistory,
  noteSnapshotPlainText,
  type NoteVersionSnapshot,
} from "./noteHistoryStore";
import { countNoteStats, type KnowledgeNote, type NoteBlockLike } from "./notesStore";
import { ConfirmDeleteButton, NotesModal, NotesSegmentedTabs } from "./NotesUiPrimitives";

type NoteDiffLine = ReturnType<typeof computeLineDiff>[number];
const CURRENT = "__current__";
const DIFF_CONTEXT_LINES = 3;
const DIFF_COLLAPSE_THRESHOLD = 8;

interface NumberedDiffLine {
  idx: number;
  kind: NoteDiffLine["kind"];
  text: string;
  oldLine: number | null;
  newLine: number | null;
}

type DiffDisplayChunk =
  | { type: "line"; line: NumberedDiffLine }
  | { type: "collapsed"; id: string; lines: NumberedDiffLine[] };

function buildDiffDisplayChunks(raw: readonly NoteDiffLine[], expanded: ReadonlySet<string>): DiffDisplayChunk[] {
  let oldNo = 0;
  let newNo = 0;
  const numbered: NumberedDiffLine[] = raw.map((row, idx) => ({
    idx,
    kind: row.kind,
    text: row.text,
    oldLine: row.kind === "add" ? null : ++oldNo,
    newLine: row.kind === "del" ? null : ++newNo,
  }));
  const chunks: DiffDisplayChunk[] = [];
  let i = 0;
  while (i < numbered.length) {
    if (numbered[i].kind !== "same") {
      chunks.push({ type: "line", line: numbered[i++] });
      continue;
    }
    const start = i;
    while (i < numbered.length && numbered[i].kind === "same") i += 1;
    const run = numbered.slice(start, i);
    const id = `same:${start}-${i}`;
    if (run.length < DIFF_COLLAPSE_THRESHOLD || expanded.has(id)) {
      for (const line of run) chunks.push({ type: "line", line });
    } else {
      const lead = start === 0 ? 0 : DIFF_CONTEXT_LINES;
      const tail = i === numbered.length ? 0 : DIFF_CONTEXT_LINES;
      const middle = run.slice(lead, run.length - tail);
      if (middle.length < 3) {
        for (const line of run) chunks.push({ type: "line", line });
      } else {
        for (const line of run.slice(0, lead)) chunks.push({ type: "line", line });
        chunks.push({ type: "collapsed", id, lines: middle });
        for (const line of run.slice(run.length - tail)) chunks.push({ type: "line", line });
      }
    }
  }
  return chunks;
}

function formatClock(ts: number): string {
  const d = new Date(ts);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function sourceLabel(source: NoteVersionSnapshot["source"]): string {
  if (source === "manual") return "手动快照";
  if (source === "mcp") return "AI / MCP";
  if (source === "restore-backup") return "恢复前备份";
  return "自动快照";
}

function SourceIcon({ source }: { source: NoteVersionSnapshot["source"] }) {
  if (source === "manual") return <Bookmark size={11} className="shrink-0 text-accent" />;
  if (source === "mcp") return <Bot size={11} className="shrink-0 text-accent-teal" />;
  if (source === "restore-backup") return <Undo2 size={11} className="shrink-0 text-muted" />;
  return <Clock size={11} className="shrink-0 text-muted" />;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return Boolean(v && typeof v === "object" && !Array.isArray(v));
}

function extractInlinePreview(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .map((item) => {
      if (typeof item === "string") return item;
      if (!isRecord(item)) return "";
      if (typeof item.text === "string") return item.text;
      if (item.type === "inlineMath" && isRecord(item.props)) {
        const { latex } = item.props;
        return typeof latex === "string" ? `$${latex}$` : "";
      }
      return "";
    })
    .join("");
}

function SnapshotBlocksPreview({ blocks }: { blocks: readonly NoteBlockLike[] }) {
  if (blocks.length === 0) return <p className="text-xs text-muted">（空白页面）</p>;
  return (
    <div className="space-y-1.5 text-sm leading-relaxed text-text">
      {blocks.map((b, idx) => {
        const key = b.id || `blk_${idx}`;
        const text = extractInlinePreview(b.content);
        if (b.type === "heading") {
          const level = Number(b.props?.level ?? 2);
          const cls = level === 1 ? "text-lg font-semibold" : level === 2 ? "text-base font-semibold" : "text-sm font-semibold";
          return <div key={key} className={cls}>{text || "（空标题）"}</div>;
        }
        if (b.type === "codeBlock") {
          return <pre key={key} className="overflow-x-auto rounded-md border border-border bg-surface/60 p-2 font-mono text-xs">{text}</pre>;
        }
        if (b.type === "math") {
          const latex = typeof b.props?.latex === "string" ? b.props.latex : "";
          return <div key={key} className="rounded-md border border-border-variant bg-surface/40 px-2.5 py-1.5 font-mono text-xs">{`$$ ${latex} $$`}</div>;
        }
        if (b.type === "widget") {
          const cid = typeof b.props?.componentId === "string" ? b.props.componentId : "widget";
          return <div key={key} className="rounded-md border border-border-variant bg-surface/40 px-2.5 py-1 text-xs text-subtext">{`[组件: ${cid}]`}</div>;
        }
        return (
          <div key={key}>
            <p className="whitespace-pre-wrap">{text || (b.type && b.type !== "paragraph" ? `[${b.type}]` : "")}</p>
            {b.children && b.children.length > 0 && (
              <div className="mt-1 border-s border-border ps-3">
                <SnapshotBlocksPreview blocks={b.children} />
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

export function NoteHistoryModal({
  note,
  liveBlocks,
  onClose,
  onRestoreVersion,
  onForkVersionAsNewNote,
}: {
  note: KnowledgeNote;
  liveBlocks: NoteBlockLike[];
  onClose: () => void;
  onRestoreVersion: (snapshot: NoteVersionSnapshot) => Promise<void>;
  onForkVersionAsNewNote: (snapshot: NoteVersionSnapshot) => void;
}) {
  const [loading, setLoading] = useState(true);
  const [versions, setVersions] = useState<NoteVersionSnapshot[]>([]);
  const [selectedId, setSelectedId] = useState<string>(CURRENT);
  const [viewMode, setViewMode] = useState<"diff" | "preview">("diff");
  const [expandedHunks, setExpandedHunks] = useState<ReadonlySet<string>>(() => new Set());
  const [labelDraft, setLabelDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const mountedRef = useRef(true);
  const isMounted = () => mountedRef.current;

  useEffect(() => {
    mountedRef.current = true;
    setLoading(true);
    void fetchNoteHistory(note.id)
      .then((list) => {
        if (!isMounted()) return;
        setVersions(list);
        if (list[0]) setSelectedId(list[0].id);
      })
      .finally(() => {
        if (isMounted()) setLoading(false);
      });
    return () => {
      mountedRef.current = false;
    };
  }, [note.id]);

  const selectedVersion = useMemo(
    () => (selectedId === CURRENT ? null : versions.find((v) => v.id === selectedId) ?? null),
    [selectedId, versions],
  );

  const liveStats = useMemo(() => countNoteStats(liveBlocks), [liveBlocks]);
  const livePlain = useMemo(() => noteSnapshotPlainText(note.title, liveBlocks), [liveBlocks, note.title]);

  const diffRows = useMemo(() => {
    if (!selectedVersion) return [];
    const oldPlain = noteSnapshotPlainText(selectedVersion.title, selectedVersion.blocks);
    return computeLineDiff(oldPlain, livePlain);
  }, [livePlain, selectedVersion]);

  const diffChunks = useMemo(
    () => buildDiffDisplayChunks(diffRows, expandedHunks),
    [diffRows, expandedHunks],
  );

  const handleSaveSnapshot = useCallback(async () => {
    if (saving) return;
    setSaving(true);
    try {
      const created = await createNoteVersionSnapshot(
        { id: note.id, title: note.title, blocks: liveBlocks },
        { source: "manual", label: labelDraft.trim() || undefined },
      );
      if (!isMounted()) return;
      setLabelDraft("");
      const refreshed = await fetchNoteHistory(note.id);
      if (!isMounted()) return;
      setVersions(refreshed);
      setSelectedId(created.id);
      showAlert("已保存手动快照", "success");
    } finally {
      if (isMounted()) setSaving(false);
    }
  }, [labelDraft, liveBlocks, note.id, note.title, saving]);

  const handleRestore = useCallback(async () => {
    if (!selectedVersion || restoring) return;
    setRestoring(true);
    try {
      await onRestoreVersion(selectedVersion);
      onClose();
    } finally {
      if (isMounted()) setRestoring(false);
    }
  }, [onClose, onRestoreVersion, restoring, selectedVersion]);

  const handleDelete = useCallback(
    async (versionId: string) => {
      const next = await deleteNoteVersionSnapshot(note.id, versionId);
      if (!isMounted()) return;
      setVersions(next);
      if (selectedId === versionId) setSelectedId(next[0]?.id ?? CURRENT);
    },
    [note.id, selectedId],
  );

  return (
    <NotesModal
      ariaLabel="版本历史"
      icon={<History size={15} className="text-subtext" />}
      title={`版本历史 · ${note.title || "无标题"}`}
      maxWidthClass="max-w-5xl"
      onClose={onClose}
      headerCenter={
        <NotesSegmentedTabs
          size="xs"
          ariaLabel="历史视图模式"
          value={viewMode}
          onChange={setViewMode}
          items={[
            { id: "diff", label: "对比差异", icon: <Diff size={12} /> },
            { id: "preview", label: "快照预览", icon: <Eye size={12} /> },
          ]}
        />
      }
      headerRight={
        <div className="flex items-center gap-1.5">
          <input
            value={labelDraft}
            onChange={(e) => setLabelDraft(e.target.value)}
            placeholder="快照备注（可选）"
            className="h-7 w-40 rounded-md border border-border bg-surface/50 px-2 text-xs text-text outline-none focus:border-accent"
          />
          <Button size="small" variant="ghost" disabled={saving} onClick={() => void handleSaveSnapshot()}>
            <Camera size={12} />
            <span>{saving ? "保存中…" : "立即快照"}</span>
          </Button>
        </div>
      }
    >
      <div className="grid min-h-[60vh] grid-cols-1 gap-3 md:grid-cols-[260px_1fr]">
        <div className="flex flex-col gap-1 overflow-y-auto rounded-lg border border-border-variant bg-surface/25 p-2">
          <button
            type="button"
            onClick={() => setSelectedId(CURRENT)}
            className={`flex w-full cursor-pointer items-center justify-between rounded-md px-2.5 py-2 text-left text-xs ${
              selectedId === CURRENT ? "bg-surface font-medium text-text" : "text-subtext hover:bg-surface/60"
            }`}
          >
            <span className="flex items-center gap-1.5">
              <BookmarkPlus size={12} className="text-accent" />
              <span>当前编辑版本</span>
            </span>
            <span className="font-mono text-2xs text-muted">{liveStats.chars}字</span>
          </button>

          {loading ? (
            <div className="flex items-center justify-center gap-1.5 py-8 text-xs text-muted">
              <Loader2 size={13} className="animate-spin" />
              <span>读取历史快照…</span>
            </div>
          ) : versions.length === 0 ? (
            <p className="px-2 py-6 text-center text-xs text-muted">暂无历史快照，点击右上角可手动保存</p>
          ) : (
            versions.map((v) => {
              const active = selectedId === v.id;
              return (
                <div
                  key={v.id}
                  className={`group flex items-center justify-between gap-1 rounded-md px-2.5 py-1.5 text-xs ${
                    active ? "bg-surface font-medium text-text" : "text-subtext hover:bg-surface/60"
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => {
                      setSelectedId(v.id);
                      setExpandedHunks(new Set());
                    }}
                    className="flex min-w-0 flex-1 cursor-pointer flex-col text-left"
                  >
                    <span className="flex items-center gap-1.5">
                      <SourceIcon source={v.source} />
                      <span className="truncate">{v.label || sourceLabel(v.source)}</span>
                    </span>
                    <span className="mt-0.5 font-mono text-2xs text-muted">
                      {formatClock(v.ts)} · {v.chars}字
                    </span>
                  </button>
                  <ConfirmDeleteButton
                    ariaLabel="删除此快照"
                    onDelete={() => void handleDelete(v.id)}
                  />
                </div>
              );
            })
          )}
        </div>

        <div className="flex min-w-0 flex-col overflow-hidden rounded-lg border border-border-variant bg-background">
          <div className="flex items-center justify-between gap-2 border-b border-border-variant bg-surface/35 px-3 py-2 text-xs">
            <span className="truncate font-medium text-text">
              {selectedVersion
                ? `${selectedVersion.title || "无标题"} · ${formatClock(selectedVersion.ts)}`
                : `${note.title || "无标题"} · 当前实时内容`}
            </span>
            {selectedVersion && (
              <div className="flex shrink-0 items-center gap-1.5">
                <Button
                  size="small"
                  variant="ghost"
                  onClick={() => {
                    onForkVersionAsNewNote(selectedVersion);
                    onClose();
                  }}
                >
                  <CopyPlus size={12} />
                  <span>另存为新笔记</span>
                </Button>
                <Button size="small" variant="primary" disabled={restoring} onClick={() => void handleRestore()}>
                  <RotateCcw size={12} />
                  <span>{restoring ? "恢复中…" : "恢复到此版本"}</span>
                </Button>
              </div>
            )}
          </div>

          <div className="min-h-0 flex-1 overflow-auto p-3">
            {!selectedVersion || viewMode === "preview" ? (
              <SnapshotBlocksPreview blocks={selectedVersion ? selectedVersion.blocks : liveBlocks} />
            ) : diffChunks.length === 0 ? (
              <p className="py-8 text-center text-xs text-muted">与当前版本文本完全一致</p>
            ) : (
              <div className="font-mono text-xs leading-relaxed">
                {diffChunks.map((chunk) => {
                  if (chunk.type === "collapsed") {
                    return (
                      <button
                        key={chunk.id}
                        type="button"
                        onClick={() => setExpandedHunks((prev) => new Set([...prev, chunk.id]))}
                        className="my-1 flex w-full cursor-pointer items-center justify-center gap-1 rounded bg-surface/60 py-1 text-2xs text-muted hover:text-text"
                      >
                        <ChevronDown size={11} />
                        <span>展开 {chunk.lines.length} 行未变更内容</span>
                      </button>
                    );
                  }
                  const { line } = chunk;
                  const rowTone =
                    line.kind === "add"
                      ? "bg-accent-teal/10 text-text"
                      : line.kind === "del"
                        ? "bg-accent-red/10 text-subtext line-through"
                        : "text-subtext";
                  return (
                    <div key={line.idx} className={`grid grid-cols-[36px_36px_16px_1fr] px-1.5 ${rowTone}`}>
                      <span className="select-none text-right pe-2 text-2xs text-muted">{line.oldLine ?? ""}</span>
                      <span className="select-none text-right pe-2 text-2xs text-muted">{line.newLine ?? ""}</span>
                      <span className="select-none">{line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}</span>
                      <span className="whitespace-pre-wrap break-words">{line.text || " "}</span>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </div>
    </NotesModal>
  );
}
