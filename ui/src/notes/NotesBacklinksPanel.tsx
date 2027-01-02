import { useMemo } from "react";
import { ArrowUpRight, FilePlus2, Link2, Network, Unlink2 } from "lucide-react";
import {
  findUnlinkedMentions,
  type NotesIndex,
} from "./notesIndex";
import type { KnowledgeNote } from "./notesStore";

export function NotesBacklinksPanel({
  note,
  index,
  onSelectNote,
  onCreateNoteFromLink,
  onOpenGraph,
}: {
  note: KnowledgeNote;
  index: NotesIndex;
  onSelectNote: (noteId: string, opts?: { blockId?: string; anchor?: string }) => void;
  onCreateNoteFromLink: (title: string) => void;
  onOpenGraph?: () => void;
}) {
  const backlinks = index.backlinks[note.id] ?? [];
  const unresolvedEntries = useMemo(
    () => Object.entries(index.unresolved[note.id] ?? {}),
    [index.unresolved, note.id],
  );
  const unlinkedMentions = useMemo(
    () => findUnlinkedMentions(note, index, 25),
    [index, note],
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto [scrollbar-width:thin]">
      {/* Linked Backlinks */}
      <div>
        <div className="mb-1.5 flex items-center justify-between text-2xs font-medium text-muted">
          <span className="flex items-center gap-1">
            <Link2 size={11} />
            <span>反向链接 ({backlinks.length})</span>
          </span>
          {onOpenGraph && (
            <button
              type="button"
              onClick={onOpenGraph}
              title="打开知识关系图谱"
              className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-2xs text-subtext hover:bg-surface hover:text-text"
            >
              <Network size={11} />
              <span>图谱</span>
            </button>
          )}
        </div>

        {backlinks.length === 0 ? (
          <div className="rounded-md border border-dashed border-border-variant/70 px-2.5 py-3 text-xs leading-relaxed text-muted">
            暂无其他笔记链接到本页。在任意笔记中输入{" "}
            <code className="font-mono">[[{note.title || "标题"}]]</code> 或{" "}
            <code className="font-mono">@</code> 即可建立双链。
          </div>
        ) : (
          <div className="flex flex-col gap-1.5">
            {backlinks.map((grp) => (
              <button
                key={grp.sourceNoteId}
                type="button"
                onClick={() =>
                  onSelectNote(
                    grp.sourceNoteId,
                    grp.refs[0]?.sourceBlockId ? { blockId: grp.refs[0].sourceBlockId } : undefined,
                  )
                }
                className="group flex cursor-pointer flex-col gap-0.5 rounded-lg border border-border-variant/70 bg-background/70 px-2.5 py-2 text-start motion-safe:transition-colors motion-safe:duration-120 hover:border-border hover:bg-surface/60 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:-outline-offset-2"
              >
                <div className="flex items-center justify-between gap-1 text-xs font-medium text-text">
                  <span className="truncate" title={grp.sourceTitle}>
                    {grp.sourceTitle}
                  </span>
                  <span className="flex shrink-0 items-center gap-0.5 font-mono text-2xs text-muted">
                    <span>{grp.count}</span>
                    <ArrowUpRight
                      size={10}
                      className="opacity-0 motion-safe:transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
                    />
                  </span>
                </div>
                {grp.refs[0]?.context && (
                  <p className="line-clamp-2 text-2xs leading-relaxed text-subtext">
                    {grp.refs[0].context}
                  </p>
                )}
              </button>
            ))}
          </div>
        )}
      </div>

      {/* Unlinked Mentions */}
      <div>
        <div className="mb-1.5 flex items-center gap-1 text-2xs font-medium text-muted">
          <span>未链接提及 ({unlinkedMentions.length})</span>
        </div>
        {unlinkedMentions.length === 0 ? (
          <div className="text-xs text-muted/80">未检测到其他笔记中提及本页标题</div>
        ) : (
          <div className="flex flex-col gap-1">
            {unlinkedMentions.map((m, idx) => (
              <button
                key={`${m.sourceNoteId}_${m.sourceBlockId}_${idx}`}
                type="button"
                onClick={() =>
                  onSelectNote(
                    m.sourceNoteId,
                    m.sourceBlockId ? { blockId: m.sourceBlockId } : undefined,
                  )
                }
                className="flex cursor-pointer flex-col gap-0.5 rounded-md border border-border-variant/50 bg-surface/25 px-2 py-1.5 text-start motion-safe:transition-colors motion-safe:duration-120 hover:border-border hover:bg-surface/60 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:-outline-offset-2"
              >
                <span className="truncate text-xs font-medium text-text" title={m.sourceTitle}>
                  {m.sourceTitle}
                </span>
                <span className="line-clamp-2 text-2xs leading-relaxed text-muted">
                  {m.context}
                </span>
              </button>
            ))}
          </div>
        )}
      </div>

      {/* Unresolved Links inside Current Note */}
      {unresolvedEntries.length > 0 && (
        <div>
          <div className="mb-1.5 flex items-center gap-1 text-2xs font-medium text-muted">
            <Unlink2 size={11} />
            <span>本页待建断链 ({unresolvedEntries.length})</span>
          </div>
          <div className="flex flex-col gap-1">
            {unresolvedEntries.map(([raw, count]) => (
              <div
                key={raw}
                className="flex items-center justify-between gap-1.5 rounded-md border border-dashed border-accent-amber/45 bg-accent-amber-subtle/50 px-2 py-1.5 text-xs"
              >
                <span className="min-w-0 truncate text-text" title={raw}>
                  {raw}
                  {count > 1 ? ` (${count})` : ""}
                </span>
                <button
                  type="button"
                  onClick={() => onCreateNoteFromLink(raw)}
                  className="inline-flex shrink-0 cursor-pointer items-center gap-0.5 rounded border border-border-variant bg-background px-1.5 py-0.5 text-2xs font-medium text-text shadow-2xs motion-safe:transition-colors hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-1"
                >
                  <FilePlus2 size={10} />
                  <span>新建</span>
                </button>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
