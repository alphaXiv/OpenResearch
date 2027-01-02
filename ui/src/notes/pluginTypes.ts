import type { PointerEvent as ReactPointerEvent, ReactElement, ReactNode } from "react";
import type { KnowledgeNote, NoteBlockLike } from "./notesStore.ts";
import type { CoreNativeComponentMeta, NoteComponentEntry } from "./widgetTypes.ts";

export type NotePluginLayer = 1 | 2 | 3;

export interface NotePluginBlockRef {
  id: string;
  type: string;
  props: Record<string, unknown>;
}

export interface NotePluginEditorBridge {
  readonly document: readonly NoteBlockLike[];
  readonly isEditable: boolean;
  getBlock?: (id: string) => NotePluginBlockRef | undefined;
  updateBlock: (
    block: NotePluginBlockRef | { id: string },
    patch: { type?: string; props?: Record<string, unknown>; content?: unknown },
  ) => void;
  insertBlocks: (
    blocks: readonly Record<string, unknown>[],
    referenceBlock: string | { id: string },
    placement?: "before" | "after",
  ) => void;
  removeBlocks: (blocks: readonly (string | { id: string })[]) => void;
  insertInlineContent?: (content: readonly unknown[]) => void;
  getTextCursorPosition?: () => { block: NotePluginBlockRef } | null;
  tryParseMarkdownToBlocks?: (markdown: string) => unknown[];
}

export interface NoteWidgetPluginRenderProps {
  componentId: string;
  block: {
    id: string;
    props: {
      componentId: string;
      propsJson: string;
      widthPx: number;
      heightPx: number;
      collapsed: boolean;
      caption: string;
    };
  };
  editor: NotePluginEditorBridge;
  editable: boolean;
  parsedProps: Record<string, unknown>;
  patchWidgetProps: (patch: Record<string, unknown>) => void;
  updateBlockProps: (patch: Record<string, unknown>) => void;
  liveHeightPx?: number;
  liveWidthPx?: number;
  dragWidthPx?: number | null;
  dragHeightPx?: number | null;
  onResizeStart?: (axis: "left" | "right" | "height", e: ReactPointerEvent<HTMLDivElement>) => void;
  onResetSize?: () => void;
  onResetHeight?: () => void;
  sizeLabel?: string;
}

export interface NoteBlockPluginRenderProps {
  block: NotePluginBlockRef;
  editor: NotePluginEditorBridge;
  contentRef?: (node: HTMLElement | null) => void;
}

export interface NoteInlinePluginRenderProps {
  inlineContent: {
    type: string;
    props: Record<string, unknown>;
  };
  contentRef?: (node: HTMLElement | null) => void;
}

export interface NoteSlashItemDef {
  title: string;
  subtext?: string;
  aliases?: string[];
  group?: string;
  badge?: string;
  icon?: ReactElement;
  onItemClick: () => void;
}

export interface NoteSlashPluginContext {
  editor: NotePluginEditorBridge;
  insertOrUpdateBlock: (block: Record<string, unknown>) => void;
  components: readonly NoteComponentEntry[];
  openModal?: (modalId: string, payload?: string) => void;
}

export interface NoteMentionPluginContext {
  query: string;
  editor: NotePluginEditorBridge;
  noteId: string;
  signal: AbortSignal;
  insertInlineContent: (content: readonly unknown[]) => void;
}

export interface NotePastePluginContext {
  text: string;
  editor: NotePluginEditorBridge;
  note: KnowledgeNote;
  editable: boolean;
  insertBlocksAtCursor: (blocks: readonly Record<string, unknown>[]) => void;
}

export interface NotePluginSidebarViewContext {
  note: KnowledgeNote;
  allNotes: readonly KnowledgeNote[];
  editable: boolean;
  onUpdateNote: (patch: Partial<KnowledgeNote>) => void;
  onSelectNote: (noteId: string, opts?: { blockId?: string }) => void;
  onSwitchToDocument?: () => void;
}

export interface NotePluginSidebarViewDef {
  id: string;
  label: string;
  matchesNote: (note: KnowledgeNote) => boolean;
  render: (ctx: NotePluginSidebarViewContext) => ReactNode;
}

export interface NotePluginModalContext {
  open: boolean;
  payload: string | null;
  note: KnowledgeNote | null;
  editor: NotePluginEditorBridge | null;
  onClose: () => void;
  onInsertBlock: (block: Record<string, unknown>) => void;
}

export interface NotePluginModalDef {
  id: string;
  label: string;
  topbarActionId?: string;
  render: (ctx: NotePluginModalContext) => ReactNode;
}

export interface NotePluginCanvasOverlayContext {
  note: KnowledgeNote;
  editor: NotePluginEditorBridge;
  editable: boolean;
  onAppendBlocks: (blocks: readonly NoteBlockLike[]) => void;
  children: ReactNode;
}

export interface NotePluginCanvasOverlayDef {
  id: string;
  wrapCanvas: (ctx: NotePluginCanvasOverlayContext) => ReactNode;
}

export type NoteWidgetPluginRenderer = (ctx: NoteWidgetPluginRenderProps) => ReactNode;
export type NoteBlockPluginRenderer = (ctx: NoteBlockPluginRenderProps) => ReactNode;
export type NoteInlinePluginRenderer = (ctx: NoteInlinePluginRenderProps) => ReactNode;

export type NotePluginOrigin = "builtin" | "extension";

export interface NotePlugin {
  readonly id: string;
  readonly name: string;
  readonly layer: NotePluginLayer;
  readonly version?: string;
  readonly icon?: string;
  readonly origin?: NotePluginOrigin;
  readonly description?: string;
  readonly starterComponents?: readonly NoteComponentEntry[];
  readonly nativeComponents?: readonly CoreNativeComponentMeta[];
  readonly widgets?: Readonly<Record<string, NoteWidgetPluginRenderer>>;
  readonly renderWidget?: (ctx: NoteWidgetPluginRenderProps) => ReactNode | null;
  readonly blocks?: Readonly<Record<string, NoteBlockPluginRenderer>>;
  readonly inlineContent?: Readonly<Record<string, NoteInlinePluginRenderer>>;
  readonly slashItems?: (ctx: NoteSlashPluginContext) => readonly NoteSlashItemDef[];
  readonly mentionItems?: (
    ctx: NoteMentionPluginContext,
  ) => Promise<readonly NoteSlashItemDef[]> | readonly NoteSlashItemDef[];
  readonly onPaste?: (ctx: NotePastePluginContext) => boolean;
  readonly sidebarViews?: readonly NotePluginSidebarViewDef[];
  readonly modals?: readonly NotePluginModalDef[];
  readonly canvasOverlays?: readonly NotePluginCanvasOverlayDef[];
  readonly preservePendingBlocks?: (
    baseBlocks: readonly NoteBlockLike[],
    draftBlocks: readonly NoteBlockLike[],
    remoteBlocks: readonly NoteBlockLike[],
  ) => NoteBlockLike[];
  readonly buildCoreBlock?: (
    componentId: string,
    overrideProps?: Record<string, unknown>,
  ) => { type: string; props: Record<string, string | number | boolean> } | null;
}
