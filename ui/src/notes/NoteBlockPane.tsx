import { memo, useEffect, useMemo, useRef } from "react";
import { VALID_LINK_PROTOCOLS } from "@blocknote/core/extensions";
import { zh as blockNoteZh } from "@blocknote/core/locales";
import { useCreateBlockNote } from "@blocknote/react";
import { BlockNoteView } from "@blocknote/shadcn";
import { showAlert } from "./host";
import { parseComponentLink, parseInternalNoteLink, releaseNoteCardSelection } from "./blockActionHelpers";
import { useEditorTables } from "./NoteEditorBoundary";
import { NoteLinkContext, notesSchema } from "./notesBlocks";
import type { KnowledgeNote, NoteBlockLike } from "./notesStore";

export interface OpenNoteBlockTab {
  noteId: string;
  blockId: string;
  label: string;
}

function isValidNotesLink(href: string): boolean {
  if (/^orx-note:\/\/[\w-]+(?:#[\w-]+)?$/.test(href)) return true;
  if (parseComponentLink(href)) return true;
  try {
    return VALID_LINK_PROTOCOLS.includes(new URL(href, window.location.href).protocol.slice(0, -1));
  } catch {
    return false;
  }
}

interface LooseBlockEditor {
  document: unknown[];
  replaceBlocks(toRemove: unknown[], replacements: unknown[]): unknown;
  updateBlock(blockToUpdate: unknown, update: unknown): unknown;
}

function isNotesPartialBlock(v: unknown): v is typeof notesSchema.PartialBlock {
  return Boolean(v && typeof v === "object");
}

function toInitialContent(blocks: readonly unknown[]): (typeof notesSchema.PartialBlock)[] | undefined {
  const valid = blocks.filter(isNotesPartialBlock);
  return valid.length > 0 ? valid : undefined;
}

export const NoteBlockPane = memo(({
  block,
  note,
  activeNotes,
  dark,
  onOpenNote,
}: {
  block: NoteBlockLike;
  note: KnowledgeNote;
  activeNotes: readonly KnowledgeNote[];
  dark: boolean;
  onOpenNote: (noteId: string, opts?: { blockId?: string; anchor?: string }) => void;
}) => {
  const source = useMemo(() => [block], [block]);
  const { blocks, notice } = useEditorTables(source);
  const editor = useCreateBlockNote({
    schema: notesSchema,
    dictionary: blockNoteZh,
    links: { isValidLink: isValidNotesLink },
    initialContent: toInitialContent(blocks),
  });
  const renderedBlock = useRef(block);
  useEffect(() => {
    if (renderedBlock.current === block) return;
    const previous = renderedBlock.current;
    const loose: LooseBlockEditor = editor;
    if (
      block.id &&
      block.type === "widget" &&
      previous.type === block.type &&
      previous.props?.componentId === block.props?.componentId &&
      JSON.stringify(previous.children) === JSON.stringify(block.children)
    ) {
      loose.updateBlock(block.id, { props: block.props });
    } else {
      loose.replaceBlocks(loose.document, [...blocks]);
    }
    renderedBlock.current = block;
  }, [block, blocks, editor]);

  const noteLinkContext = useMemo(
    () => ({
      notes: activeNotes,
      currentFolderId: note.folderId,
      onOpenNote,
      onCreateNoteFromLink: () => showAlert("请在原笔记中创建关联笔记", "info"),
    }),
    [activeNotes, note.folderId, onOpenNote],
  );

  return (
    <div
      className="orx-notes-editor orx-note-content pt-2"
      onFocusCapture={(event) => releaseNoteCardSelection(editor, event.target)}
      onClickCapture={(event) => {
        const anchor = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>("a[href]") : null;
        const href = anchor?.getAttribute("href") ?? "";
        if (parseComponentLink(href)) {
          event.preventDefault();
          event.stopPropagation();
          showAlert("请回到原笔记点击组件链接，以打开组件仓库", "info");
          return;
        }
        const ref = parseInternalNoteLink(href);
        if (!ref) return;
        event.preventDefault();
        event.stopPropagation();
        if (activeNotes.some((entry) => entry.id === ref.noteId)) {
          onOpenNote(ref.noteId, ref.blockId ? { blockId: ref.blockId } : undefined);
        } else {
          showAlert("被引用的笔记已不存在", "info");
        }
      }}
    >
      {notice}
      <NoteLinkContext.Provider value={noteLinkContext}>
        <BlockNoteView editor={editor} editable={false} theme={dark ? "dark" : "light"} sideMenu={false} slashMenu={false} linkToolbar={false} formattingToolbar={false} />
      </NoteLinkContext.Provider>
    </div>
  );
});
