import { Dialog as BaseDialog } from "@base-ui/react/dialog";
import { useContext, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  Blocks,
  FilePlus2,
  FileText,
  Hash,
  History,
  Link2,
  Palette,
  Puzzle,
  Search,
  Trash2,
} from "lucide-react";
import { EscapeScope } from "./host";
import { WorkspaceDomContext } from "./host";
import { modShortcut, notesLabels } from "./labels";
import { searchNotesRanked } from "./notesSearch";
import type { KnowledgeNote, NoteFolder } from "./notesStore";
import {
  filterNotesByTagPrefix,
  noteLocationPath,
  parsePaletteQuery,
  useTrackBaseDialog,
} from "./NotesUiPrimitives";

interface PaletteItem {
  id: string;
  group: "notes" | "actions";
  title: string;
  subtitle?: string;
  badge?: string;
  icon: React.ReactNode;
  onSelect: () => void;
}

const MATCH_BADGE: Record<string, string> = {
  title: "标题",
  tag: "标签",
  prop: "属性",
  block: "正文",
  recent: "最近",
  semantic: "语义",
  hybrid: "混合",
};

export function NotesCommandPalette({
  notes,
  folders = [],
  trashedCount,
  onSelectNote,
  onNewNote,
  onToggleBacklinks,
  onOpenComponents,
  onOpenExtensions,
  onOpenHistory,
  onCycleSurface,
  onOpenTrash,
  onClose,
}: {
  notes: readonly KnowledgeNote[];
  folders?: readonly NoteFolder[];
  trashedCount: number;
  onSelectNote: (noteId: string, opts?: { blockId?: string }) => void;
  onNewNote: () => void;
  onToggleBacklinks: () => void;
  onOpenComponents?: () => void;
  onOpenExtensions?: () => void;
  onOpenHistory: () => void;
  onCycleSurface: () => void;
  onOpenTrash: () => void;
  onClose: () => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  useTrackBaseDialog(true);

  const [query, setQuery] = useState("");
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const activeOptionRef = useRef<HTMLButtonElement | null>(null);
  const listboxId = useId();
  const cmdKLabel = useMemo(() => modShortcut("K"), []);
  const untitledLabel = notesLabels().untitled;

  useEffect(() => {
    const raf = window.requestAnimationFrame(() => inputRef.current?.focus());
    return () => window.cancelAnimationFrame(raf);
  }, []);

  const notesById = useMemo(() => new Map(notes.map((n) => [n.id, n])), [notes]);
  const folderNameById = useMemo(
    () => new Map(folders.map((f) => [f.id, f.name])),
    [folders],
  );

  const parsedQuery = useMemo(() => parsePaletteQuery(query), [query]);

  const items = useMemo<PaletteItem[]>(() => {
    const { mode, text } = parsedQuery;
    const q = text.toLowerCase();

    const noteItems: PaletteItem[] = [];
    if (mode === "tag") {
      const tagNotes = filterNotesByTagPrefix(notes, text, 20);
      for (const n of tagNotes) {
        const matchedTags = (n.tags ?? [])
          .filter((t) => t.toLowerCase().startsWith(q))
          .map((t) => `#${t}`)
          .join(" ");
        const loc = noteLocationPath(n, notesById, folderNameById, untitledLabel);
        noteItems.push({
          id: `note:${n.id}`,
          group: "notes",
          title: n.title || untitledLabel,
          subtitle: [matchedTags, loc].filter(Boolean).join(" · ") || undefined,
          badge: "标签",
          icon: <Hash size={14} className="text-subtext" />,
          onSelect: () => {
            onSelectNote(n.id);
            onClose();
          },
        });
      }
    } else if (mode === "all") {
      // Keep empty query to 5 recent notes so quick commands stay visible above the fold.
      const hits = searchNotesRanked(notes, text, { limit: q ? 12 : 5 });
      for (const h of hits) {
        const loc = noteLocationPath(h.note, notesById, folderNameById, untitledLabel);
        noteItems.push({
          id: `note:${h.note.id}`,
          group: "notes",
          title: h.note.title || untitledLabel,
          subtitle: h.snippet ?? (loc || undefined),
          badge: h.note.kind === "database" ? "数据表" : MATCH_BADGE[h.matchField] ?? "",
          icon: h.note.icon ? (
            <span className="text-sm leading-none">{h.note.icon}</span>
          ) : (
            <FileText size={14} className="text-subtext" />
          ),
          onSelect: () => {
            onSelectNote(h.note.id, h.matchedBlockId ? { blockId: h.matchedBlockId } : undefined);
            onClose();
          },
        });
      }
    }

    const allActions: Array<PaletteItem & { keywords: string }> = [
      {
        id: "act:new-note",
        group: "actions" as const,
        title: "新建空白笔记",
        subtitle: "创建一篇标准 BlockNote 笔记",
        badge: "命令",
        keywords: "new note 新建 笔记 页面",
        icon: <FilePlus2 size={14} className="text-subtext" />,
        onSelect: () => {
          onNewNote();
          onClose();
        },
      },
      {
        id: "act:backlinks",
        group: "actions" as const,
        title: "切换右侧反向链接面板",
        subtitle: "查看反链、未链接提及与本页待建断链",
        badge: "双链",
        keywords: "backlinks 反链 双链 提及",
        icon: <Link2 size={14} className="text-subtext" />,
        onSelect: () => {
          onToggleBacklinks();
          onClose();
        },
      },
      ...(onOpenExtensions ? [{
        id: "act:extensions",
        group: "actions" as const,
        title: "打开插件中心（安装 / 管理 .orxplugin 扩展）",
        subtitle: "一键安装官方扩展、拖入 .orxplugin 包或启用/停用已装插件",
        badge: "插件",
        keywords: "plugin extension orxplugin zotero 插件 扩展 商店 安装",
        icon: <Puzzle size={14} className="text-subtext" />,
        onSelect: () => {
          onClose();
          onOpenExtensions();
        },
      }] : []),
      ...(onOpenComponents ? [{
        id: "act:components",
        group: "actions" as const,
        title: "打开笔记组件仓库与性能 Bench",
        subtitle: "预览内置组件、MCP 组件与实时延迟/内存基准",
        badge: "组件",
        keywords: "widget component bench 组件 仓库 性能",
        icon: <Blocks size={14} className="text-subtext" />,
        onSelect: () => {
          onClose();
          onOpenComponents();
        },
      }] : []),
      {
        id: "act:history",
        group: "actions" as const,
        title: "查看当前笔记版本历史",
        subtitle: "查看快照、行级 Diff 并一键恢复",
        badge: "历史",
        keywords: "history diff 版本 历史 恢复",
        icon: <History size={14} className="text-subtext" />,
        onSelect: () => {
          onClose();
          onOpenHistory();
        },
      },
      {
        id: "act:surface",
        group: "actions" as const,
        title: "切换纸张配色",
        subtitle: "纯白学术纸 / 暖白宣纸 / 跟随暗色主题",
        badge: "外观",
        keywords: "theme surface 主题 纸张 暗色 配色",
        icon: <Palette size={14} className="text-subtext" />,
        onSelect: () => {
          onCycleSurface();
          onClose();
        },
      },
      {
        id: "act:trash",
        group: "actions" as const,
        title: `打开回收站 (${trashedCount})`,
        subtitle: "恢复误删笔记或永久清理",
        badge: "回收站",
        keywords: "trash delete restore 回收站 恢复 删除",
        icon: <Trash2 size={14} className="text-subtext" />,
        onSelect: () => {
          onOpenTrash();
          onClose();
        },
      },
    ];

    const matchedActions =
      mode === "tag"
        ? []
        : q
          ? allActions.filter((a) =>
              `${a.title} ${a.subtitle ?? ""} ${a.keywords}`.toLowerCase().includes(q),
            )
          : mode === "command"
            ? allActions
            : allActions.slice(0, 6);

    return [...noteItems, ...matchedActions];
  }, [
    folderNameById,
    notes,
    notesById,
    onClose,
    onCycleSurface,
      onNewNote,
    onOpenComponents,
    onOpenExtensions,
    onOpenHistory,
    onOpenTrash,
    onSelectNote,
    onToggleBacklinks,
    parsedQuery,
    trashedCount,
    untitledLabel,
  ]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [query]);

  const clampedIdx = Math.min(selectedIdx, Math.max(0, items.length - 1));
  const activeOptionId = items.length > 0 ? `${listboxId}-opt-${clampedIdx}` : undefined;

  useEffect(() => {
    activeOptionRef.current?.scrollIntoView({ block: "nearest" });
  }, [clampedIdx, items.length]);

  return (
    <EscapeScope onEscape={() => {}} enabled>
      <BaseDialog.Root
        open
        onOpenChange={(nextOpen) => {
          if (!nextOpen) onClose();
        }}
      >
        <BaseDialog.Portal container={portalContainer}>
          <BaseDialog.Backdrop className="fixed inset-0 z-200 bg-modal-backdrop motion-safe:transition-opacity motion-safe:duration-150" />
          <BaseDialog.Viewport className="fixed inset-0 z-200 flex items-start justify-center px-4 pt-[12vh]">
            <BaseDialog.Popup
              aria-label="笔记命令面板与全文搜索"
              initialFocus={inputRef}
              className="flex w-full max-w-xl flex-col overflow-hidden rounded-xl border border-border bg-background text-text shadow-modal outline-none motion-safe:transition-[opacity,scale] motion-safe:duration-150 motion-safe:ease-standard data-ending-style:scale-97 data-ending-style:opacity-0 data-starting-style:scale-97 data-starting-style:opacity-0"
            >
              <div className="flex items-center gap-2 border-b border-border-variant px-3.5 py-2.5">
                <Search size={15} className="shrink-0 text-muted" />
                <input
                  ref={inputRef}
                  value={query}
                  role="combobox"
                  aria-label="搜索笔记或输入命令"
                  aria-expanded={items.length > 0}
                  aria-controls={listboxId}
                  aria-activedescendant={activeOptionId}
                  aria-autocomplete="list"
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowDown") {
                      e.preventDefault();
                      setSelectedIdx((i) => (items.length ? (i + 1) % items.length : 0));
                    } else if (e.key === "ArrowUp") {
                      e.preventDefault();
                      setSelectedIdx((i) =>
                        items.length ? (i - 1 + items.length) % items.length : 0,
                      );
                    } else if (e.key === "Home" && items.length > 0 && e.ctrlKey) {
                      e.preventDefault();
                      setSelectedIdx(0);
                    } else if (e.key === "End" && items.length > 0 && e.ctrlKey) {
                      e.preventDefault();
                      setSelectedIdx(items.length - 1);
                    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      items[clampedIdx]?.onSelect();
                    }
                  }}
                  placeholder="搜索笔记、输入 > 筛选命令，或输入 #标签…"
                  className="orx-ghost-input min-w-0 flex-1 bg-transparent text-sm text-text outline-none placeholder:text-muted"
                />
                <kbd className="rounded border border-border-variant px-1.5 py-0.5 font-mono text-2xs text-muted">
                  ESC
                </kbd>
              </div>

              <div
                id={listboxId}
                role="listbox"
                aria-label="搜索与命令结果"
                className="max-h-[54vh] overflow-y-auto p-1.5 [scrollbar-width:thin]"
              >
                {items.length === 0 ? (
                  <div role="status" className="px-3 py-8 text-center text-xs text-muted">
                    未找到匹配的笔记或命令
                  </div>
                ) : (
                  items.map((item, idx) => {
                    const prevGroup = idx > 0 ? items[idx - 1].group : null;
                    const active = idx === clampedIdx;
                    return (
                      <div key={item.id} role="none">
                        {item.group !== prevGroup && (
                          <div className="px-2.5 pb-1 pt-2 text-2xs font-medium text-muted">
                            {item.group === "notes"
                              ? parsedQuery.mode === "tag"
                                ? "按标签筛选"
                                : parsedQuery.text
                                  ? "匹配笔记"
                                  : "最近访问"
                              : "快捷命令"}
                          </div>
                        )}
                        <button
                          id={`${listboxId}-opt-${idx}`}
                          ref={active ? activeOptionRef : undefined}
                          type="button"
                          role="option"
                          aria-selected={active}
                          onMouseEnter={() => setSelectedIdx(idx)}
                          onClick={item.onSelect}
                          className={`flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 text-start motion-safe:transition-colors motion-safe:duration-120 ${
                            active
                              ? "bg-surface text-text"
                              : "text-subtext hover:bg-surface/60 hover:text-text"
                          }`}
                        >
                          <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-background/80">
                            {item.icon}
                          </span>
                          <span className="min-w-0 flex-1">
                            <span
                              className="block truncate text-xs font-medium text-text"
                              title={item.title}
                            >
                              {item.title}
                            </span>
                            {item.subtitle && (
                              <span
                                className="block truncate text-2xs text-muted"
                                title={item.subtitle}
                              >
                                {item.subtitle}
                              </span>
                            )}
                          </span>
                          {item.badge && (
                            <span className="shrink-0 rounded border border-border-variant px-1.5 py-0.5 text-2xs text-muted">
                              {item.badge}
                            </span>
                          )}
                        </button>
                      </div>
                    );
                  })
                )}
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border-variant px-3 py-1.5 text-2xs text-muted">
                <span>支持中文分词检索 · &gt; 命令 · #标签</span>
                <span className="font-mono">{cmdKLabel} · ↑↓ 选择 · ↵ 打开</span>
              </div>
            </BaseDialog.Popup>
          </BaseDialog.Viewport>
        </BaseDialog.Portal>
      </BaseDialog.Root>
    </EscapeScope>
  );
}
