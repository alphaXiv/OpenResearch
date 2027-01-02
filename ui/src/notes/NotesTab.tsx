import { lazy, memo, Suspense, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { filterSuggestionItems } from "@blocknote/core";
import { SuggestionMenu } from "@blocknote/core/extensions";
import { zh as blockNoteZh } from "@blocknote/core/locales";
import {
  FormattingToolbarController, SideMenuController, SuggestionMenuController, useCreateBlockNote,
  type DefaultReactSuggestionItem,
} from "@blocknote/react";
import { BlockNoteView } from "@blocknote/shadcn";
import "@blocknote/shadcn/style.css";
import "./notes.css";
import {
  ArrowLeft, ArrowRight, Blocks, Check, ChevronRight, ChevronsDownUp, Copy, CopyPlus, Download, FilePlus2,
  FileText, Folder, History, Image, Link2, ListTree, Lock, MoreHorizontal, Moon, MoveHorizontal, Plus,
  Puzzle, Smile, Star, Sun, Trash2, Unlock, Upload, X,
} from "lucide-react";
import {
  Button, IconButton, showAlert, Tooltip, useMachines, WorkspaceDomContext, type HarnessId,
} from "./host";
import { copyToClipboard } from "./notesClipboard";
import { capTelemetryPayload, formatDebugProvenance, measureElementSize } from "./debugTelemetry";
import { appendCopyAiPrompt } from "./copyAiPrompt";
import { notesLabels } from "./labels";
import {
  buildBlockCopy2AiText, buildBlockDeepLink, cloneBlockForDuplicate, COMPONENT_LINK_PREFIX,
  extractBlockShortPreview, findBlockInTree, parseComponentLink, parseInternalNoteLink, prepareEditorTables, pruneBlockDefaults,
  releaseNoteCardSelection,
} from "./blockActionHelpers";
import { NoteBlockPane, type OpenNoteBlockTab } from "./NoteBlockPane";
import {
  asText, cloneBlocks, closestAnchor, fontClassFor, formatSavedTime, INLINE_LEAF_SENTINEL,
  insertEditorBlocks, insertEditorInlineContent, INTERNAL_NOTE_URL_PREFIX, isCardIslandEventTarget,
  isNoteCoverTheme, isNotesActiveInDom, isRecord, isValidNotesLink, loadInitialNotesSurfaceTheme,
  makeEditorBridge, NOTES_CARD_ISLAND_SELECTOR, removeEditorBlocks, replaceEditorBlocks,
  TIPTAP_EDITOR_KEY, titleMatchScore, toInitialContent, toNoteBlock, toNoteBlocks,
  updateEditorBlock, useDocumentDarkMode,
} from "./noteEditorHelpers";
import { useNotesWorkspaceSync, type NoteCanvasWriter } from "./useNotesWorkspaceSync";
export type { OpenNoteBlockTab };
import { NoteEditorBoundary, useEditorTables } from "./NoteEditorBoundary";
import { NotesLinkToolbar } from "./NotesLinkToolbar";
import { applyBlockHierarchyAction } from "./blockHierarchyHelpers";
import {
  BlockMenuActionsContext, NotesBlockFormattingToolbar, NotionSideMenu, type BlockMenuActionsContextValue,
} from "./NotionDragHandleMenu";
import type { NoteVersionSnapshot } from "./noteHistoryStore";
import {
  NotesHostContext, type NotesEmbeddedBranch, type NotesHostContextValue, type NotesOpenFileHandler,
  type SidebarFileTarget,
} from "./NotesContext";
import { NotesBacklinksPanel } from "./NotesBacklinksPanel";
import { NotesSidebar } from "./NotesSidebar";
import {
  parseWikiLinkSpec, resolveNoteLink, type NotesIndex,
} from "./notesIndex";
import { NotesModal } from "./NotesUiPrimitives";
import { buildCompactCopy2AiText } from "./topbarConfig";
import { useNoteComponents } from "./widgetStore";
import { NATIVE_COMPONENT_TITLES } from "./widgetTypes";
import { ensureExtensionHostStarted } from "./extensionHost";
import { ensureBuiltinNotePluginsRegistered } from "./plugins/index";
import {
  dispatchPluginPaste, findPluginSidebarView, getPluginMentionItems, getPluginModals,
  useNotePlugins, wrapCanvasWithPluginOverlays,
} from "./pluginRegistry";
import {
  CompactMentionMenu, CompactSlashMenu, getNotesSlashMenuItems, NoteLinkContext, notesSchema,
} from "./notesBlocks";
import {
  countNoteStats,
  extractNoteOutline,
  NOTE_COVER_THEMES, NOTE_ICON_PRESETS,
  saveNotesSurfaceTheme,
  uploadNoteMediaFile, type KnowledgeNote, type NoteBlockLike,
  type NotesSurfaceTheme,
  MEDIA_ASSET_NOTE_ID,
} from "./notesStore";

ensureBuiltinNotePluginsRegistered();

const LazyNoteHistoryModal = lazy(() =>
  import("./NoteHistoryModal").then((mod) => ({ default: mod.NoteHistoryModal })),
);
const LazyNotesFileSidebar = lazy(() =>
  import("./NotesFileSidebar").then((mod) => ({ default: mod.NotesFileSidebar })),
);
const LazyNotesCommandPalette = lazy(() =>
  import("./NotesCommandPalette").then((mod) => ({ default: mod.NotesCommandPalette })),
);
const LazyExtensionManagerModal = lazy(() =>
  import("./ExtensionManagerModal").then((mod) => ({ default: mod.ExtensionManagerModal })),
);

const NoteEditorCanvas = memo(({
  externalRevision, note, allNotes, notesIndex, folderName, ancestors, dark, surfaceTheme,
  onCycleSurfaceTheme, onSelectNote, canGoBack, canGoForward, onGoBack, onGoForward, scrollPositionsRef,
  commandPaletteOpen, commandPaletteClosingRef, onOpenBlockTab, pendingJump, onClearPendingJump,
  onCreateNoteFromLink, onNewSubpage, onDuplicateNote, onDeleteNote, onImportNote, onMoveBlockToNote,
  canvasWriterRef, tocOpen, onSetTocOpen, rightPanelTab, onSetRightPanelTab, historyModalOpen,
  onSetHistoryModalOpen, activePluginModal, onOpenPluginModal, onClosePluginModal, onOpenExtensions, onFlushDraft,
  onPatchNote: onPatchNoteById,
}: {
  externalRevision: number;
  note: KnowledgeNote;
  allNotes: readonly KnowledgeNote[];
  notesIndex: NotesIndex;
  folderName: string | null;
  ancestors: readonly KnowledgeNote[];
  dark: boolean;
  surfaceTheme: NotesSurfaceTheme;
  onCycleSurfaceTheme: () => void;
  onSelectNote: (noteId: string, opts?: { blockId?: string; anchor?: string }) => void;
  canGoBack: boolean;
  canGoForward: boolean;
  onGoBack: () => void;
  onGoForward: () => void;
  scrollPositionsRef?: React.RefObject<Map<string, number>>;
  commandPaletteOpen: boolean;
  commandPaletteClosingRef?: React.RefObject<boolean>;
  onOpenBlockTab?: (target: OpenNoteBlockTab) => void;
  pendingJump: { noteId: string; blockId?: string; anchor?: string } | null;
  onClearPendingJump: () => void;
  onCreateNoteFromLink: (title: string) => void;
  onNewSubpage: (parentNoteId: string) => void;
  onDuplicateNote: (noteId: string) => void;
  onDeleteNote: (noteId: string) => void;
  onImportNote: (imported: KnowledgeNote) => void;
  onMoveBlockToNote: (clonedBlock: NoteBlockLike, targetNoteId: string) => void;
  canvasWriterRef: React.RefObject<NoteCanvasWriter | null>;
  tocOpen: boolean;
  onSetTocOpen: React.Dispatch<React.SetStateAction<boolean>>;
  rightPanelTab: "toc" | "backlinks";
  onSetRightPanelTab: React.Dispatch<React.SetStateAction<"toc" | "backlinks">>;
  historyModalOpen: boolean;
  onSetHistoryModalOpen: React.Dispatch<React.SetStateAction<boolean>>;
  activePluginModal: { id: string; payload: string | null } | null;
  onOpenPluginModal: (modalId: string, payload?: string) => void;
  onClosePluginModal: () => void;
  onOpenExtensions: () => void;
  onFlushDraft: () => void;
  onPatchNote: (
    noteId: string,
    patch: Partial<
      Pick<
        KnowledgeNote,
        "title" | "icon" | "cover" | "pinned" | "tags" | "fullWidth" | "smallText" | "fontStyle" | "locked" | "comments" | "blocks"
      >
    >,
  ) => void;
}) => {
  const setTocOpen = onSetTocOpen;
  const setRightPanelTab = onSetRightPanelTab;
  const setHistoryModalOpen = onSetHistoryModalOpen;
  const [copied, setCopied] = useState(false);
  const [copiedAi, setCopiedAi] = useState(false);
  const [pageMenuOpen, setPageMenuOpen] = useState(false);
  const [iconPickerOpen, setIconPickerOpen] = useState(false);
  const [coverPickerOpen, setCoverPickerOpen] = useState(false);
  const [addingTag, setAddingTag] = useState(false);
  const [tagDraft, setTagDraft] = useState("");
  const [importModalOpen, setImportModalOpen] = useState(false);
  const [importMdDraft, setImportMdDraft] = useState("");
  const [pluginViewActive, setPluginViewActive] = useState(true);
  const host = useContext(NotesHostContext);
  const copiedTimerRef = useRef<number | null>(null);
  const copiedAiTimerRef = useRef<number | null>(null);
  const jumpFlashTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const { components: customComponents, stateFile: notesStateFile, mcpServerPath } = useNoteComponents();
  const editorContainerRef = useRef<HTMLDivElement>(null);
  const scrollViewportRef = useRef<HTMLDivElement>(null);
  const titleRef = useRef<HTMLTextAreaElement>(null);
  const mentionAbortRef = useRef<AbortController | null>(null);
  const activePlugins = useNotePlugins();
  const pluginSidebarView = useMemo(() => {
    void activePlugins;
    return findPluginSidebarView(note);
  }, [activePlugins, note]);
  const showingPluginView = Boolean(pluginSidebarView && pluginViewActive);

  useEffect(() => {
    const el = titleRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [note.title, note.fullWidth, note.smallText, note.fontStyle]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      mentionAbortRef.current?.abort();
      if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
      if (copiedAiTimerRef.current !== null) window.clearTimeout(copiedAiTimerRef.current);
      if (jumpFlashTimerRef.current !== null) window.clearTimeout(jumpFlashTimerRef.current);
    };
  }, []);

  const editorHydratedRef = useRef(!showingPluginView);
  const { blocks: editorBlocks, notice: tableNotice } = useEditorTables(note.blocks);

  const editor = useCreateBlockNote(
    {
      schema: notesSchema,
      dictionary: blockNoteZh,
      links: { isValidLink: isValidNotesLink },
      initialContent: toInitialContent(editorBlocks),
      uploadFile: async (file: File) => (await uploadNoteMediaFile(file)).url,
      _tiptapOptions: {
        editorProps: {
          attributes: {
            spellcheck: "false",
          },
          handleDOMEvents: {
            mousedown: (_v, e) => isCardIslandEventTarget(e.target),
            mouseup: (_v, e) => isCardIslandEventTarget(e.target),
            click: (_v, e) => isCardIslandEventTarget(e.target),
            dblclick: (_v, e) => isCardIslandEventTarget(e.target),
            keydown: (_v, e) => isCardIslandEventTarget(e.target),
            keyup: (_v, e) => isCardIslandEventTarget(e.target),
            copy: (_v, e) => isCardIslandEventTarget(e.target),
            cut: (_v, e) => isCardIslandEventTarget(e.target),
            paste: (_v, e) => isCardIslandEventTarget(e.target),
            dragstart: (_v, e) => {
              if (isCardIslandEventTarget(e.target)) {
                e.preventDefault();
                return true;
              }
              return false;
            },
            drop: (_v, e) => {
              if (isCardIslandEventTarget(e.target)) {
                e.preventDefault();
                return true;
              }
              return false;
            },
          },
        },
      },
    },
    [note.id],
  );

  const stats = useMemo(() => countNoteStats(note.blocks), [note.blocks]);
  const outline = useMemo(() => extractNoteOutline(note.blocks), [note.blocks]);

  const blockSyncTimerRef = useRef<number | null>(null);
  const blockSyncDeadlineRef = useRef<number>(0);
  const onPatchNote = useCallback(
    (
      patch: Partial<
        Pick<
          KnowledgeNote,
          "title" | "icon" | "cover" | "pinned" | "tags" | "fullWidth" | "smallText" | "fontStyle" | "locked" | "comments" | "blocks"
        >
      >,
    ) => onPatchNoteById(note.id, patch),
    [note.id, onPatchNoteById],
  );
  const onPatchNoteRef = useRef(onPatchNote);
  onPatchNoteRef.current = onPatchNote;
  const lastAppliedExternalRevRef = useRef(externalRevision);
  const applyingExternalRef = useRef(false);

  // If a gallery-mode note exits gallery view (e.g. title renamed away from "收藏" or switched to document view),
  // hydrate ProseMirror from `note.blocks` before any user edit can overwrite blocks with an empty document.
  useLayoutEffect(() => {
    if (showingPluginView || editorHydratedRef.current) return;
    editorHydratedRef.current = true;
    const safeBlocks = editorBlocks.length ? editorBlocks : [{ type: "paragraph" }];
    applyingExternalRef.current = true;
    try {
      replaceEditorBlocks(editor, safeBlocks);
    } finally {
      window.queueMicrotask(() => {
        applyingExternalRef.current = false;
      });
    }
  }, [editor, editorBlocks, showingPluginView]);

  const syncBlocks = useCallback(() => {
    if (blockSyncTimerRef.current !== null) {
      window.clearTimeout(blockSyncTimerRef.current);
      blockSyncTimerRef.current = null;
    }
    blockSyncDeadlineRef.current = 0;
    onPatchNoteRef.current({ blocks: toNoteBlocks(editor.document) });
  }, [editor]);

  useEffect(() => {
    canvasWriterRef.current = {
      noteId: note.id,
      takePendingBlocks: () => {
        if (blockSyncTimerRef.current === null) return null;
        window.clearTimeout(blockSyncTimerRef.current);
        blockSyncTimerRef.current = null;
        blockSyncDeadlineRef.current = 0;
        return toNoteBlocks(editor.document);
      },
      peekPendingBlocks: () =>
        blockSyncTimerRef.current === null ? null : toNoteBlocks(editor.document),
      transformWidgetProps: (blockId, transform) => {
        if (note.locked) return;
        const current = editor.getBlock(blockId);
        if (current?.type !== "widget") return;
        editor.updateBlock(current, {
          props: { propsJson: transform(current.props.propsJson) },
        });
        syncBlocks();
      },
      patchWidget: (blockId, patch) => {
        if (note.locked) return;
        const current = editor.getBlock(blockId);
        if (current?.type !== "widget") return;
        const nextProps: {
          widthPx?: number;
          heightPx?: number;
          collapsed?: boolean;
          caption?: string;
          propsJson?: string;
        } = {};
        if (patch.widthPx !== undefined) nextProps.widthPx = patch.widthPx;
        if (patch.heightPx !== undefined) nextProps.heightPx = patch.heightPx;
        if (patch.collapsed !== undefined) nextProps.collapsed = patch.collapsed;
        if (patch.caption !== undefined) nextProps.caption = patch.caption;
        if (patch.propsPatch) {
          let base: Record<string, unknown> = {};
          try {
            const parsed: unknown = JSON.parse(current.props.propsJson || "{}");
            if (isRecord(parsed)) base = parsed;
          } catch {
            // Fall back to empty base when stored JSON is malformed.
          }
          nextProps.propsJson = JSON.stringify({ ...base, ...patch.propsPatch });
        }
        editor.updateBlock(current, { props: nextProps });
        syncBlocks();
      },
    };
    return () => { canvasWriterRef.current = null; };
  }, [editor, note.id, note.locked, syncBlocks, canvasWriterRef]);

  const flushPendingBlockSync = useCallback(() => {
    if (blockSyncTimerRef.current !== null) {
      window.clearTimeout(blockSyncTimerRef.current);
      blockSyncTimerRef.current = null;
      blockSyncDeadlineRef.current = 0;
      onPatchNoteRef.current({ blocks: toNoteBlocks(editor.document) });
    }
  }, [editor]);

  const scheduleSyncBlocks = useCallback(() => {
    const now = Date.now();
    if (blockSyncTimerRef.current === null || blockSyncDeadlineRef.current === 0) {
      blockSyncDeadlineRef.current = now + 1_500;
    } else {
      window.clearTimeout(blockSyncTimerRef.current);
    }
    const waitMs = Math.max(0, Math.min(200, blockSyncDeadlineRef.current - now));
    if (waitMs === 0) {
      blockSyncTimerRef.current = null;
      blockSyncDeadlineRef.current = 0;
      onPatchNoteRef.current({ blocks: toNoteBlocks(editor.document) });
      return;
    }
    blockSyncTimerRef.current = window.setTimeout(() => {
      blockSyncTimerRef.current = null;
      blockSyncDeadlineRef.current = 0;
      onPatchNoteRef.current({ blocks: toNoteBlocks(editor.document) });
    }, waitMs);
  }, [editor]);

  const lastKnownScrollTopRef = useRef<number>(scrollPositionsRef?.current.get(note.id) ?? 0);
  const restoringScrollRef = useRef<boolean>(false);

  useLayoutEffect(() => {
    const flushDraft = () => {
      flushPendingBlockSync();
      onFlushDraft();
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") flushDraft();
    };
    window.addEventListener("pagehide", flushDraft);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      window.removeEventListener("pagehide", flushDraft);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      flushDraft();
    };
  }, [flushPendingBlockSync, onFlushDraft]);

  // Zero-remount hot sync when external MCP/SSE updates the active note's blocks
  useEffect(() => {
    if (showingPluginView) {
      lastAppliedExternalRevRef.current = externalRevision;
      return;
    }
    if (externalRevision === lastAppliedExternalRevRef.current) return;
    lastAppliedExternalRevRef.current = externalRevision;
    if (blockSyncTimerRef.current !== null) {
      window.clearTimeout(blockSyncTimerRef.current);
      blockSyncTimerRef.current = null;
    }
    blockSyncDeadlineRef.current = 0;
    applyingExternalRef.current = true;
    try {
      const nextBlocks = editorBlocks.length ? editorBlocks : [{ type: "paragraph" }];
      const taskPropsUpdates: Array<{ id: string; propsJson: string }> = [];
      const withoutTaskProps = (block: NoteBlockLike, incoming: boolean): NoteBlockLike => {
        let { props } = block;
        if (block.id && block.type === "widget" && props) {
          const { propsJson, ...rest } = props;
          if (incoming && typeof propsJson === "string") taskPropsUpdates.push({ id: block.id, propsJson });
          props = rest;
        }
        return { ...block, props, children: block.children?.map((child) => withoutTaskProps(child, incoming)) };
      };
      const current = toNoteBlocks(editor.document);
      const shape = (blocks: readonly NoteBlockLike[], incoming: boolean) =>
        JSON.stringify(blocks.map((block) => pruneBlockDefaults(withoutTaskProps(block, incoming))));
      if (shape(current, false) === shape(nextBlocks, true)) {
        for (const update of taskPropsUpdates) {
          const block = editor.getBlock(update.id);
          if (block?.type === "widget" && block.props.propsJson !== update.propsJson) {
            editor.updateBlock(block, { props: { propsJson: update.propsJson } });
          }
        }
      } else {
        replaceEditorBlocks(editor, nextBlocks);
      }
    } finally {
      window.queueMicrotask(() => {
        applyingExternalRef.current = false;
      });
    }
  }, [editor, externalRevision, editorBlocks, showingPluginView]);

  const convertTrailingWikiLinkAtCursor = useCallback(
    (appendTrailingSpace = false): boolean => {
      if (note.locked) return false;
      const pos = editor.getTextCursorPosition();
      if (pos.block.type === "codeBlock") return false;
      const tt = editor[TIPTAP_EDITOR_KEY];
      const { selection } = tt.state;
      if (!selection.empty) return false;
      const { $from, from } = selection;
      const before = $from.parent.textBetween(0, $from.parentOffset, INLINE_LEAF_SENTINEL, INLINE_LEAF_SENTINEL);
      const wikiMatch = /(?:\[\[([^[\]\n\uE000]+)\]\]|【【([^【】\n\uE000]+)】】)$/.exec(before);
      if (!wikiMatch) return false;
      const rawSpec = wikiMatch[1] || wikiMatch[2] || "";
      const parsedWiki = parseWikiLinkSpec(rawSpec);
      if (!parsedWiki.target) return false;

      const spanLen = wikiMatch[0].length;
      const dest = resolveNoteLink(parsedWiki.target, allNotes, note.folderId ?? null);
      editor.getExtension(SuggestionMenu)?.closeMenu();
      const nodes: Array<Record<string, unknown>> = [
        {
          type: "noteLink",
          attrs: {
            noteId: dest?.id ?? "",
            raw: parsedWiki.target,
            anchor: parsedWiki.anchor,
            display: parsedWiki.display,
          },
        },
      ];
      if (appendTrailingSpace) {
        nodes.push({ type: "text", text: " " });
      }
      tt.chain()
        .focus()
        .insertContentAt({ from: from - spanLen, to: from }, nodes)
        .run();
      syncBlocks();
      return true;
    },
    [allNotes, editor, note.folderId, note.locked, syncBlocks],
  );

  const handleEditorChange = useCallback(() => {
    if (applyingExternalRef.current) return;
    if (!note.locked) {
      if (convertTrailingWikiLinkAtCursor(false)) {
        return;
      }
      const pos = editor.getTextCursorPosition();
      if (pos.block.type !== "codeBlock") {
        const tt = editor[TIPTAP_EDITOR_KEY];
        const { selection } = tt.state;
        if (selection.empty) {
          const { $from, from } = selection;
          const before = $from.parent.textBetween(0, $from.parentOffset, INLINE_LEAF_SENTINEL, INLINE_LEAF_SENTINEL);
          // Obsidian Live Preview: auto-convert completed `$expr$` immediately after closing `$` is typed
          const inlineMatch = /(?:^|[^\\$])\$([^\s$\uE000](?:[^$\n\uE000]*?[^\s$\uE000])?)\$$/.exec(before);
          if (inlineMatch) {
            const latex = inlineMatch[1];
            const spanLen = latex.length + 2; // opening `$` + latex + closing `$`
            tt.chain()
              .focus()
              .insertContentAt(
                { from: from - spanLen, to: from },
                { type: "inlineMath", attrs: { latex } },
              )
              .run();
            syncBlocks();
            return;
          }
        }
      }
    }
    scheduleSyncBlocks();
  }, [convertTrailingWikiLinkAtCursor, editor, note.locked, scheduleSyncBlocks, syncBlocks]);
  const insertBlockAfterCursor = useCallback(
    (block: Record<string, unknown>) => {
      const anchor = editor.getTextCursorPosition().block;
      const inserted = insertEditorBlocks(editor, [block], anchor, "after");
      if (inserted.length > 0) {
        try {
          editor.setTextCursorPosition(inserted[0].id, "end");
          editor.focus();
        } catch {
          // Non-text blocks (e.g. math) focus their own input
        }
      }
      syncBlocks();
    },
    [editor, syncBlocks],
  );

  const handleToggleAllToggles = useCallback(
    (forceCollapse?: boolean) => {
      const root = editorContainerRef.current;
      if (!root) return;
      const buttons = Array.from(
        root.querySelectorAll<HTMLButtonElement>(".bn-toggle-button"),
      );
      if (buttons.length === 0) return;
      const isButtonOpen = (btn: HTMLButtonElement) => {
        const wrapper = btn.closest("[data-show-children]");
        return wrapper
          ? wrapper.getAttribute("data-show-children") === "true"
          : btn.getAttribute("aria-expanded") !== "false";
      };
      const anyClosed = buttons.some((btn) => !isButtonOpen(btn));
      const nextCollapse = forceCollapse ?? !anyClosed;
      for (const btn of buttons) {
        const open = isButtonOpen(btn);
        if (nextCollapse && open) btn.click();
        else if (!nextCollapse && !open) btn.click();
      }
    },
    [],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isNotesActiveInDom(editorContainerRef.current)) return;
      if (event.key === "Escape") {
        if (pageMenuOpen) { setPageMenuOpen(false); return; }
        if (iconPickerOpen) { setIconPickerOpen(false); return; }
        if (coverPickerOpen) { setCoverPickerOpen(false); return; }
        if (addingTag) { setAddingTag(false); return; }
        if (importModalOpen) { setImportModalOpen(false); return; }
        if (historyModalOpen) { setHistoryModalOpen(false); return; }
        if (activePluginModal) { onClosePluginModal(); return; }
      }
      if (commandPaletteOpen || commandPaletteClosingRef?.current) return;
      if ((event.metaKey || event.ctrlKey) && event.altKey && event.key.toLowerCase() === "h") {
        event.preventDefault();
        setHistoryModalOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    activePluginModal,
    addingTag,
    commandPaletteClosingRef,
    commandPaletteOpen,
    coverPickerOpen,
    historyModalOpen,
    iconPickerOpen,
    importModalOpen,
    onClosePluginModal,
    pageMenuOpen,
    setHistoryModalOpen,
  ]);

  const editorBridge = useMemo(() => makeEditorBridge(editor), [editor]);

  const getMentionItems = useCallback(
    async (query: string): Promise<DefaultReactSuggestionItem[]> => {
      mentionAbortRef.current?.abort();
      const controller = new AbortController();
      mentionAbortRef.current = controller;
      const { signal } = controller;
      const qLower = query.trim().toLowerCase();
      const items: DefaultReactSuggestionItem[] = allNotes
        .filter((n) => n.id !== note.id)
        .map((n) => ({ n, score: titleMatchScore(n.title || "未命名笔记", qLower) }))
        .filter((entry) => entry.score > 0)
        .sort((a, b) => b.score - a.score || b.n.updatedAt - a.n.updatedAt)
        .slice(0, 6)
        .map(({ n }) => ({
          title: n.title || "未命名笔记",
          subtext: "站内笔记链接",
          group: "关联笔记",
          icon: <FileText size={13} />,
          onItemClick: () => {
            insertEditorInlineContent(editor, [
              { type: "noteLink", props: { targetNoteId: n.id, targetTitle: n.title || "未命名笔记", targetAnchor: "" } },
              " ",
            ]);
            syncBlocks();
          },
        }));
      const pluginItems = await getPluginMentionItems({
        query,
        editor: editorBridge,
        noteId: note.id,
        signal,
        insertInlineContent: (content) => {
          insertEditorInlineContent(editor, content);
          syncBlocks();
        },
      });
      if (signal.aborted) return items;
      return [...items, ...pluginItems];
    },
    [allNotes, editor, editorBridge, note.id, syncBlocks],
  );

  const getWikiLinkItems = useCallback(
    (query: string): Promise<DefaultReactSuggestionItem[]> => {
      const cleanQuery = query.replace(/^\[\[|^【【/, "").trim();
      const parsed = parseWikiLinkSpec(cleanQuery);
      const qTarget = parsed.target.toLowerCase();
      const qAnchor = parsed.anchor.toLowerCase();
      const insertChip = (spec: { noteId: string; raw: string; anchor?: string; display?: string }) => {
        insertEditorInlineContent(editor, [
          { type: "noteLink", props: { targetNoteId: spec.noteId, targetTitle: spec.display || spec.raw, targetAnchor: spec.anchor ?? "" } },
          " ",
        ]);
        syncBlocks();
      };
      const items: DefaultReactSuggestionItem[] = [];
      if (cleanQuery.includes("#")) {
        const targetNote = parsed.target ? resolveNoteLink(parsed.target, allNotes, note.folderId ?? null) : note;
        if (targetNote) {
          const headings = targetNote.id in notesIndex.entries ? notesIndex.entries[targetNote.id].headings : [];
          const title = targetNote.title.trim() || notesLabels().untitled;
          for (const h of headings) {
            if (qAnchor && !h.text.toLowerCase().includes(qAnchor)) continue;
            items.push({
              title: `${title}#${h.text}`, subtext: `跳转到 H${h.level} 标题锚点`, group: "标题锚点",
              icon: <Link2 size={13} className="text-subtext" />,
              onItemClick: () => insertChip({ noteId: targetNote.id, raw: title, anchor: h.text, display: parsed.display }),
            });
          }
        }
      }
      for (const target of allNotes.filter((n) => (n.id !== note.id || cleanQuery.includes("#")) && (!qTarget || (n.title || notesLabels().untitled).toLowerCase().includes(qTarget))).slice(0, 8)) {
        const title = target.title.trim() || notesLabels().untitled;
        items.push({
          title, subtext: "建立双向链接 · 点击跳转", group: "已有笔记",
          icon: target.icon ? <span className="text-sm">{target.icon}</span> : <FileText size={13} className="text-subtext" />,
          onItemClick: () => insertChip({ noteId: target.id, raw: title, anchor: parsed.anchor, display: parsed.display }),
        });
      }
      if (parsed.target && !resolveNoteLink(parsed.target, allNotes, note.folderId ?? null)) {
        items.push({
          title: `链接「${parsed.target}${parsed.anchor ? `#${parsed.anchor}` : ""}」`, subtext: "插入待建断链芯片 · 点击即可新建同名笔记", group: "新建双链",
          icon: <FilePlus2 size={13} className="text-ink-amber" />,
          onItemClick: () => insertChip({ noteId: "", raw: parsed.target, anchor: parsed.anchor, display: parsed.display }),
        });
      }
      if (items.length === 0) {
        items.push({ title: "输入笔记标题建立双链（支持 #标题 |别名）", subtext: "输入 ]] 自动转为双链芯片", group: "双链提示", icon: <Link2 size={13} className="text-muted" />, onItemClick: () => {} });
      }
      return Promise.resolve(items);
    },
    [allNotes, editor, note, notesIndex.entries, syncBlocks],
  );

  const exportMarkdownText = useCallback((): Promise<string> => {
    flushPendingBlockSync();
    const md = editor.blocksToMarkdownLossy(editor.document);
    return Promise.resolve(note.title.trim() ? `# ${note.title.trim()}\n\n${md}` : md);
  }, [editor, flushPendingBlockSync, note.title]);

  const handleCopyMarkdown = async () => {
    try {
      const full = await exportMarkdownText();
      if (!(await copyToClipboard(full)) || !mountedRef.current) return;
      setCopied(true);
      if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = window.setTimeout(() => {
        copiedTimerRef.current = null;
        if (mountedRef.current) setCopied(false);
      }, 1500);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };

  const handleCopy2Ai = async () => {
    try {
      flushPendingBlockSync();
      const noteTitle = note.title.trim() || notesLabels().untitled;
      const mountedRefs: string[] = [];
      const walkMounted = (blocks: readonly NoteBlockLike[]) => {
        for (const b of blocks) {
          if (b.type === "widget") {
            mountedRefs.push(`widget:${b.id}(${asText(b.props?.componentId)})`);
          } else if (b.type === "paperCard") {
            mountedRefs.push(`paper:${b.id}(${asText(b.props?.paperId)})`);
          } else if (b.type === "chatEmbed") {
            mountedRefs.push(`chat:${b.id}(${asText(b.props?.sessionId)})`);
          }
          if (b.children?.length) walkMounted(b.children);
        }
      };
      walkMounted(toNoteBlocks(editor.document));

      const provenance = formatDebugProvenance({
        noteId: note.id,
        componentId: "notes-tab",
        container: measureElementSize(null),
      });
      const basePayload = buildCompactCopy2AiText({
        title: noteTitle,
        noteId: note.id,
        notesStateFile,
        mcpServerPath,
        mountedRefs,
      });
      const payload = capTelemetryPayload([basePayload, provenance].filter(Boolean).join("\n"));

      if (!(await copyToClipboard(capTelemetryPayload(appendCopyAiPrompt(payload)), "已复制链接")) || !mountedRef.current) return;
      setCopiedAi(true);
      if (copiedAiTimerRef.current !== null) window.clearTimeout(copiedAiTimerRef.current);
      copiedAiTimerRef.current = window.setTimeout(() => {
        copiedAiTimerRef.current = null;
        if (mountedRef.current) setCopiedAi(false);
      }, 1600);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };

  const handleDownloadMarkdown = async () => {
    try {
      const full = await exportMarkdownText();
      const blob = new Blob([full], { type: "text/markdown;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      const safeName = (note.title.trim() || "note").replace(/[\\/:*?"<>|]/g, "_");
      a.download = `${safeName}.md`;
      a.click();
      URL.revokeObjectURL(url);
      showAlert(`已导出 ${safeName}.md`, "success");
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };

  const handleImportMarkdown = () => {
    const raw = importMdDraft.trim();
    if (!raw) return;
    try {
      const parsed = editor.tryParseMarkdownToBlocks(raw);
      if (parsed.length > 0) {
        if (editor.document.length > 0) {
          const anchor = editor.document[editor.document.length - 1];
          insertEditorBlocks(editor, parsed, anchor, "after");
        }
        syncBlocks();
        showAlert(`已导入 ${parsed.length} 个块到当前笔记`, "success");
      }
      setImportMdDraft("");
      setImportModalOpen(false);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };

  const handleAddTag = () => {
    const cleaned = tagDraft.trim().replace(/^#/, "");
    if (cleaned) {
      const nextTags = Array.from(new Set([...(note.tags ?? []), cleaned]));
      onPatchNote({ tags: nextTags });
    }
    setTagDraft("");
    setAddingTag(false);
  };

  const jumpToBlock = useCallback((blockId: string, instant = false): boolean => {
    const root = editorContainerRef.current;
    if (!root) return false;

    const findAncestorIds = (blocks: readonly NoteBlockLike[], target: string, trail: string[] = []): string[] | null => {
      for (const blk of blocks) {
        if (blk.id === target) return trail;
        if (blk.children?.length) {
          const nextTrail = blk.id ? [...trail, blk.id] : trail;
          const found = findAncestorIds(blk.children, target, nextTrail);
          if (found) return found;
        }
      }
      return null;
    };

    const expandToggleHost = (hostEl: HTMLElement): boolean => {
      const toggleWrapper = hostEl.querySelector<HTMLElement>(":scope > .bn-block > .bn-block-content .bn-toggle-wrapper[data-show-children=\"false\"], :scope > .bn-block-content .bn-toggle-wrapper[data-show-children=\"false\"]");
      const btn =
        toggleWrapper?.querySelector<HTMLButtonElement>(".bn-toggle-button") ??
        hostEl.querySelector<HTMLButtonElement>(":scope > .bn-block > .bn-block-content .bn-toggle-button[aria-expanded=\"false\"], :scope > .bn-block > .bn-block-content .orx-folio-toggle-btn[aria-expanded=\"false\"]");
      if (btn) {
        btn.click();
        return true;
      }
      return false;
    };

    let expandedAny = false;
    const ancestorIds = findAncestorIds(toNoteBlocks(editor.document), blockId) ?? [];
    for (const ancId of ancestorIds) {
      const ancEl = root.querySelector<HTMLElement>(`[data-id="${CSS.escape(ancId)}"]`);
      if (ancEl && expandToggleHost(ancEl)) {
        expandedAny = true;
      }
    }

    const locateTarget = () => root.querySelector<HTMLElement>(`[data-id="${CSS.escape(blockId)}"]`);
    const initialEl = locateTarget();
    if (initialEl) {
      let cur = initialEl.parentElement;
      while (cur && cur !== root) {
        if (cur.getAttribute("data-show-children") === "false") {
          const btn = cur.querySelector<HTMLButtonElement>(".bn-toggle-button");
          if (btn) {
            btn.click();
            expandedAny = true;
          }
        }
        cur = cur.parentElement;
      }
    } else if (!expandedAny) {
      return false;
    }

    const revealAndPulse = () => {
      const target = locateTarget();
      if (!target) return;
      target.scrollIntoView({ behavior: instant ? "instant" : "smooth", block: "center" });
      target.classList.remove("orx-note-jump-flash");
      void target.offsetWidth;
      target.classList.add("orx-note-jump-flash");
      if (jumpFlashTimerRef.current !== null) window.clearTimeout(jumpFlashTimerRef.current);
      jumpFlashTimerRef.current = window.setTimeout(() => {
        jumpFlashTimerRef.current = null;
        target.classList.remove("orx-note-jump-flash");
      }, 1400);
    };

    if (expandedAny) {
      window.requestAnimationFrame(() => window.requestAnimationFrame(revealAndPulse));
    } else {
      revealAndPulse();
    }
    return true;
  }, [editor]);

  const handleCopyBlockLink = useCallback(
    (block: NoteBlockLike) => {
      if (!block.id) return;
      const selection = editor.getSelection()?.blocks;
      const ids = selection?.some((selected) => selected.id === block.id)
        ? [...new Set(selection.map((selected) => selected.id))]
        : [block.id];
      const links = ids.map((id) => buildBlockDeepLink(note.id, id));
      void copyToClipboard(links.join("\n"));
    },
    [editor, note.id],
  );

  const handleDuplicateBlock = useCallback(
    (block: NoteBlockLike) => {
      if (note.locked || !block.id) return;
      const selectedBlocks = editor.getSelection()?.blocks;
      const targets =
        selectedBlocks?.some((b) => b.id === block.id)
          ? toNoteBlocks(selectedBlocks)
          : [block];
      const anchor = targets[targets.length - 1];
      const clones = targets.map(cloneBlockForDuplicate);
      insertEditorBlocks(editor, clones, anchor, "after");
      syncBlocks();
    },
    [editor, note.locked, syncBlocks],
  );

  const handleDeleteBlock = useCallback(
    (block: NoteBlockLike) => {
      if (note.locked || !block.id) return;
      const selectedBlocks = editor.getSelection()?.blocks;
      const targets: readonly unknown[] =
        selectedBlocks?.some((b) => b.id === block.id)
          ? selectedBlocks
          : [block];
      removeEditorBlocks(editor, targets);
      syncBlocks();
    },
    [editor, note.locked, syncBlocks],
  );

  const handleCopyBlockToAi = useCallback(
    (block: NoteBlockLike) => {
      const selection = editor.getSelection()?.blocks;
      const blocks = selection?.some((selected) => selected.id === block.id)
        ? [...new Map(selection.map((selected) => [selected.id, selected])).values()]
        : [block];
      const firstBlock = blocks[0] as NoteBlockLike | undefined;
      const firstComponentId = firstBlock?.type === "widget" && typeof firstBlock.props?.componentId === "string"
        ? firstBlock.props.componentId
        : firstBlock?.type;
      const provenance = formatDebugProvenance({
        noteId: note.id,
        componentId: firstComponentId,
        blockId: firstBlock?.id,
        container: measureElementSize(null),
      });
      const payload = capTelemetryPayload(
        [
          ...blocks.map((selected) => buildBlockCopy2AiText({
            noteTitle: note.title,
            noteId: note.id,
            block: selected as NoteBlockLike,
            notesStateFile,
            mcpServerPath,
          })),
          provenance,
        ].filter(Boolean).join("\n\n"),
      );
      void copyToClipboard(capTelemetryPayload(appendCopyAiPrompt(payload)), blocks.length > 1
        ? `已复制 ${blocks.length} 个区块链接`
        : "已复制区块链接");
    },
    [editor, mcpServerPath, note.id, note.title, notesStateFile],
  );

  const handleMoveBlockHierarchy = useCallback(
    (blockId: string, action: "up" | "down" | "indent" | "outdent") => {
      if (note.locked) return;
      if (applyBlockHierarchyAction(editor, blockId, action)) {
        syncBlocks();
      }
    },
    [editor, note.locked, syncBlocks],
  );

  const handleMoveBlockToAnotherNote = useCallback(
    (block: NoteBlockLike, targetNoteId: string) => {
      if (note.locked || !block.id || targetNoteId === note.id) return;
      const clone = cloneBlockForDuplicate(block);
      onMoveBlockToNote(clone, targetNoteId);
      removeEditorBlocks(editor, [block]);
      syncBlocks();
    },
    [editor, note.id, note.locked, onMoveBlockToNote, syncBlocks],
  );

  const prevOtherNotesRef = useRef<Array<{ id: string; title: string; icon?: string | null }>>([]);
  const otherNoteTargets = useMemo(() => {
    const next = allNotes
      .filter((n) => n.id !== note.id)
      .map((n) => ({ id: n.id, title: n.title, icon: n.icon }));
    const prev = prevOtherNotesRef.current;
    if (
      prev.length === next.length &&
      prev.every((p, idx) => p.id === next[idx].id && p.title === next[idx].title && p.icon === next[idx].icon)
    ) {
      return prev;
    }
    prevOtherNotesRef.current = next;
    return next;
  }, [allNotes, note.id]);

  const noteUpdatedMinute = Math.floor(note.updatedAt / 60_000) * 60_000;

  const blockMenuCtxValue = useMemo<BlockMenuActionsContextValue>(
    () => ({
      noteId: note.id,
      noteTitle: note.title,
      noteUpdatedAt: noteUpdatedMinute,
      locked: Boolean(note.locked),
      otherNotes: otherNoteTargets,
      blockCommentCounts: new Map<string, number>(),
      onCopyBlockLink: handleCopyBlockLink,
      onOpenBlockTab: onOpenBlockTab ? (blockId) => {
        const block = blockId ? editor.getBlock(blockId) : undefined;
        if (!block) return;
        flushPendingBlockSync();
        onOpenBlockTab({ noteId: note.id, blockId: block.id, label: extractBlockShortPreview(block, 42) });
      } : undefined,
      onDuplicateBlock: handleDuplicateBlock,
      onDeleteBlock: handleDeleteBlock,
      onCopyBlockToAi: handleCopyBlockToAi,
      onMoveBlockHierarchy: handleMoveBlockHierarchy,
      onMoveBlockToNote: handleMoveBlockToAnotherNote,
      onAfterMutate: syncBlocks,
    }),
    [editor, flushPendingBlockSync, onOpenBlockTab, handleCopyBlockLink, handleCopyBlockToAi, handleDeleteBlock, handleDuplicateBlock,
     handleMoveBlockHierarchy, handleMoveBlockToAnotherNote, note.id, note.locked, note.title, noteUpdatedMinute, otherNoteTargets, syncBlocks],
  );

  const latestNotesIndexRef = useRef(notesIndex);
  latestNotesIndexRef.current = notesIndex;
  const latestOutlineRef = useRef(outline);
  latestOutlineRef.current = outline;

  const resolveAnchorBlockId = useCallback((anchor: string): string | undefined => {
    const needle = anchor.trim().toLowerCase();
    if (!needle) return undefined;
    const entry =
      note.id in latestNotesIndexRef.current.entries
        ? latestNotesIndexRef.current.entries[note.id]
        : undefined;
    const fromIndex =
      entry?.headings.find((h) => h.text.trim().toLowerCase() === needle)?.blockId ??
      entry?.headings.find((h) => h.text.trim().toLowerCase().includes(needle))?.blockId;
    if (fromIndex) return fromIndex;
    return (
      latestOutlineRef.current.find((h) => h.title.trim().toLowerCase() === needle)?.id ??
      latestOutlineRef.current.find((h) => h.title.trim().toLowerCase().includes(needle))?.id
    );
  }, [note.id]);

  const initialHasPendingJumpRef = useRef(Boolean(pendingJump));
  useLayoutEffect(() => {
    if (initialHasPendingJumpRef.current) return undefined;
    const savedTop = scrollPositionsRef?.current.get(note.id) ?? 0;
    lastKnownScrollTopRef.current = savedTop;
    if (savedTop <= 0) return undefined;
    restoringScrollRef.current = true;
    const tryRestore = (): boolean => {
      const el = scrollViewportRef.current;
      if (!el) return false;
      if (el.scrollHeight - el.clientHeight < savedTop - 4) return false;
      el.scrollTop = savedTop;
      lastKnownScrollTopRef.current = el.scrollTop;
      if (Math.abs(el.scrollTop - savedTop) <= 4) {
        restoringScrollRef.current = false;
        return true;
      }
      return false;
    };
    if (tryRestore()) return undefined;
    const ro =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver((_, obs) => {
            if (tryRestore()) obs.disconnect();
          })
        : null;
    if (ro && editorContainerRef.current) ro.observe(editorContainerRef.current);
    const stopTimer = window.setTimeout(() => {
      const el = scrollViewportRef.current;
      if (el && el.scrollHeight > el.clientHeight) {
        el.scrollTop = savedTop;
        lastKnownScrollTopRef.current = el.scrollTop;
      }
      restoringScrollRef.current = false;
      ro?.disconnect();
    }, 450);
    return () => {
      restoringScrollRef.current = false;
      window.clearTimeout(stopTimer);
      ro?.disconnect();
    };
  }, [note.id, scrollPositionsRef]);

  useLayoutEffect(() => {
    if (!pendingJump) return undefined;
    const targetBlockId = pendingJump.blockId || (pendingJump.anchor ? resolveAnchorBlockId(pendingJump.anchor) : undefined);
    if (!targetBlockId) {
      onClearPendingJump();
      return undefined;
    }
    if (jumpToBlock(targetBlockId, true)) {
      onClearPendingJump();
      return undefined;
    }
    const raf = window.requestAnimationFrame(() => {
      jumpToBlock(targetBlockId, true);
      onClearPendingJump();
    });
    return () => window.cancelAnimationFrame(raf);
  }, [jumpToBlock, onClearPendingJump, pendingJump, resolveAnchorBlockId]);

  const prevLinkableNotesRef = useRef<Array<Pick<KnowledgeNote, "id" | "title" | "folderId">>>([]);
  const linkableNotes = useMemo(() => {
    const next = allNotes.map((n) => ({ id: n.id, title: n.title, folderId: n.folderId }));
    const prev = prevLinkableNotesRef.current;
    if (
      prev.length === next.length &&
      prev.every((p, idx) => p.id === next[idx].id && p.title === next[idx].title && p.folderId === next[idx].folderId)
    ) {
      return prev;
    }
    prevLinkableNotesRef.current = next;
    return next;
  }, [allNotes]);

  const noteLinkCtxValue = useMemo(
    () => ({
      notes: linkableNotes,
      currentFolderId: note.folderId ?? null,
      onOpenNote: (targetId: string, opts?: { blockId?: string; anchor?: string }) => {
        if (targetId === note.id && (opts?.blockId || opts?.anchor)) {
          const blkId = opts.blockId || (opts.anchor ? resolveAnchorBlockId(opts.anchor) : undefined);
          if (blkId) jumpToBlock(blkId);
          return;
        }
        onSelectNote(targetId, opts);
      },
      onCreateNoteFromLink,
    }),
    [jumpToBlock, linkableNotes, note.folderId, note.id, onCreateNoteFromLink, onSelectNote, resolveAnchorBlockId],
  );

  const getSlashMenuItems = useCallback(
    (query: string) => {
      void activePlugins;
      return Promise.resolve(filterSuggestionItems(getNotesSlashMenuItems(editor, customComponents, onOpenPluginModal), query));
    },
    [activePlugins, customComponents, editor, onOpenPluginModal],
  );

  const handleRestoreVersionSnapshot = useCallback(
    (snap: NoteVersionSnapshot): Promise<void> => {
      if (blockSyncTimerRef.current !== null) {
        window.clearTimeout(blockSyncTimerRef.current);
        blockSyncTimerRef.current = null;
      }
      const nextBlocks: NoteBlockLike[] =
        snap.blocks.length > 0 ? cloneBlocks(snap.blocks) : [{ type: "paragraph" }];
      applyingExternalRef.current = true;
      try {
        replaceEditorBlocks(editor, prepareEditorTables(nextBlocks));
      } finally {
        window.queueMicrotask(() => {
          applyingExternalRef.current = false;
        });
      }
      onPatchNote({ title: snap.title, blocks: nextBlocks });
      return Promise.resolve();
    },
    [editor, onPatchNote],
  );

  const handleForkVersionAsNewNote = useCallback(
    (snap: NoteVersionSnapshot) => {
      const d = new Date(snap.ts);
      const tag = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
      const forked: KnowledgeNote = {
        ...note,
        id: `note_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
        title: `${(snap.title || note.title || "未命名笔记").trim()}（${tag} 历史副本）`,
        pinned: false,
        locked: false,
        blocks: cloneBlocks(snap.blocks),
        updatedAt: Date.now(),
      };
      onImportNote(forked);
      showAlert("已从历史快照创建新笔记副本", "success");
    },
    [note, onImportNote],
  );

  const coverDef = note.cover ? NOTE_COVER_THEMES[note.cover] : null;
  const effectiveFont: "latex" | "sans" | "serif" =
    note.fontStyle === "sans" || note.fontStyle === "serif" ? note.fontStyle : "latex";
  const pluginModals = useMemo(() => {
    void activePlugins;
    return getPluginModals();
  }, [activePlugins]);

  const uploadAndInsertMedia = useCallback(
    (files: readonly File[], sourceLabel: string) => {
      void (async () => {
        for (const f of files) {
          try {
            const uploaded = await uploadNoteMediaFile(f);
            if (!mountedRef.current) return;
            insertBlockAfterCursor({
              type: "mediaAsset",
              props: { kind: uploaded.kind, src: uploaded.url, name: uploaded.name, caption: "", sourceLabel, widthPx: 0 },
            });
          } catch (err) {
            if (mountedRef.current) showAlert(err instanceof Error ? err.message : "上传素材失败", "error");
          }
        }
      })();
    },
    [insertBlockAfterCursor],
  );

  const appendPluginBlocks = useCallback(
    (blocks: readonly NoteBlockLike[]) => {
      if (blocks.length === 0) return;
      if (editor.document.length > 0) insertEditorBlocks(editor, blocks, editor.document[editor.document.length - 1], "after");
      else replaceEditorBlocks(editor, blocks);
      syncBlocks();
    },
    [editor, syncBlocks],
  );

  const editorBody = (
    <div
      ref={editorContainerRef}
      spellCheck={false}
      className={`orx-notes-editor relative ${showingPluginView ? "hidden" : ""}`}
      onFocusCapture={(event) => releaseNoteCardSelection(editor, event.target)}
                    onPasteCapture={(event) => {
                if (note.locked) return;
                if (isCardIslandEventTarget(event.target)) {
                  return;
                }
                const dt = event.clipboardData;
                const files: File[] = [];
                for (const item of Array.from(dt.items)) {
                  if (item.kind === "file" && (item.type.startsWith("image/") || item.type.startsWith("video/"))) {
                    const f = item.getAsFile();
                    if (f) files.push(f);
                  }
                }
                if (files.length === 0) {
                  for (const f of Array.from(dt.files)) {
                    if (f.type.startsWith("image/") || f.type.startsWith("video/")) {
                      files.push(f);
                    }
                  }
                }
                if (files.length === 0) {
                  const pastedText = dt.getData("text/plain");
                  const pastedLinks = pastedText.trim().split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
                  const internalLinks = pastedLinks.flatMap((href) => {
                    if (/\s/.test(href)) return [];
                    const parsed = parseInternalNoteLink(href);
                    const targetNote = parsed && allNotes.find((n) => n.id === parsed.noteId);
                    if (parsed && targetNote) {
                      const block = parsed.blockId ? findBlockInTree(targetNote.blocks, parsed.blockId) : null;
                      const title = targetNote.title.trim() || "未命名笔记";
                      const snippet = block ? extractBlockShortPreview(block, 36) : "";
                      const text = snippet ? `↗ ${title} › ${snippet}` : `↗ ${title}`;
                      return [{ type: "link", href, content: [{ type: "text", text, styles: {} }] }];
                    }
                    const component = parseComponentLink(href);
                    if (component) {
                      const name = component.kind === "native"
                        ? NATIVE_COMPONENT_TITLES[component.id] ?? component.id
                        : customComponents.find((c) => c.manifest.id === component.id)?.manifest.name
                          ?? component.id;
                      return [{
                        type: "link",
                        href,
                        content: [{ type: "text", text: `↗ 组件：${name}`, styles: {} }],
                      }];
                    }
                    return [];
                  });
                  if (internalLinks.length > 0 && internalLinks.length === pastedLinks.length) {
                    event.preventDefault();
                    event.stopPropagation();
                    insertEditorInlineContent(
                      editor,
                      internalLinks.flatMap((link, index) => (index ? ["\n", link] : [link])),
                    );
                    syncBlocks();
                    return;
                  }
                  if (dispatchPluginPaste({
                    text: pastedText,
                    editor: editorBridge,
                    note,
                    editable: !note.locked,
                    insertBlocksAtCursor: (blocks) => {
                      const anchor = editor.getTextCursorPosition().block;
                      insertEditorBlocks(editor, blocks, anchor, "after");
                      syncBlocks();
                    },
                  })) {
                    event.preventDefault();
                    event.stopPropagation();
                  }
                  return;
                }
                event.preventDefault();
                event.stopPropagation();
                uploadAndInsertMedia(files, "粘贴");
              }}
              onDropCapture={(event) => {
                if (note.locked) return;
                if (isCardIslandEventTarget(event.target)) {
                  return;
                }
                const rawFiles = Array.from(event.dataTransfer.files).filter(
                  (f) => f.type.startsWith("image/") || f.type.startsWith("video/"),
                );
                if (rawFiles.length === 0) return;
                event.preventDefault();
                event.stopPropagation();
                uploadAndInsertMedia(rawFiles, "拖入");
              }}
                    onClickCapture={(event) => {
                const anchor = closestAnchor(event.target, "a[href]");
                if (!anchor) return;
                if (anchor.closest(".orx-chat-embed, .orx-paper-card, .orx-web-clip")) return;
                const href = anchor.getAttribute("href") ?? "";
                if (href.startsWith("file://")) {
                  event.preventDefault();
                  event.stopPropagation();
                  const stripped = href.slice("file://".length);
                  const [rawPathPart, hashPart = ""] = stripped.split("#");
                  const decodedPath = decodeURIComponent(rawPathPart);
                  const lineMatch = /^L(\d+)/i.exec(hashPart);
                  const line = lineMatch ? Number(lineMatch[1]) : undefined;
                  host.onOpenFile?.(
                    decodedPath,
                    host.currentSessionId ?? undefined,
                    line,
                    undefined,
                    undefined,
                    "preview",
                  );
                  return;
                }
                if (href.startsWith(INTERNAL_NOTE_URL_PREFIX)) {
                  event.preventDefault();
                  event.stopPropagation();
                  const parsedLink = parseInternalNoteLink(href);
                  if (!parsedLink) {
                    showAlert("无效的笔记链接", "info");
                    return;
                  }
                  if (parsedLink.noteId === note.id) {
                    if (parsedLink.blockId) {
                      jumpToBlock(parsedLink.blockId);
                    }
                  } else if (allNotes.some((n) => n.id === parsedLink.noteId)) {
                    onSelectNote(
                      parsedLink.noteId,
                      parsedLink.blockId ? { blockId: parsedLink.blockId } : undefined,
                    );
                  } else {
                    showAlert("被引用的笔记已不存在", "info");
                  }
                  return;
                }
                if (href.startsWith(COMPONENT_LINK_PREFIX)) {
                  event.preventDefault();
                  event.stopPropagation();
                  if (!parseComponentLink(href)) {
                    showAlert("无效的组件链接", "info");
                    return;
                  }
                  onOpenPluginModal("component-library", href);
                  return;
                }
                if (/^https?:\/\//i.test(href)) {
                  event.preventDefault();
                  event.stopPropagation();
                  window.open(href, "_blank", "noopener,noreferrer");
                }
              }}
              onKeyDownCapture={(event) => {
                const target = event.target instanceof Element ? event.target : null;
                if (target && (target.closest(NOTES_CARD_ISLAND_SELECTOR) || target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;
                const mod = event.metaKey || event.ctrlKey;
                const keyLow = event.key.toLowerCase();
                const { code } = event;
                if (!mod && event.altKey && event.shiftKey && (code === "KeyL" || keyLow === "l")) {
                  event.preventDefault(); event.stopPropagation();
                  handleCopyBlockLink(toNoteBlock(editor.getTextCursorPosition().block));
                  return;
                }
                if (note.locked) return;
                if (mod && !event.altKey && !event.shiftKey) {
                  if (keyLow === "d" || code === "KeyD") {
                    event.preventDefault(); event.stopPropagation();
                    handleDuplicateBlock(toNoteBlock(editor.getTextCursorPosition().block));
                    return;
                  }
                  const styleMap: Partial<Record<string, "bold" | "italic" | "underline" | "code">> = { b: "bold", i: "italic", u: "underline", e: "code" };
                  const styleKey = styleMap[keyLow];
                  if (styleKey) {
                    event.preventDefault(); event.stopPropagation();
                    editor.toggleStyles({ [styleKey]: true });
                    return;
                  }
                }
                if (mod && event.shiftKey && !event.altKey && (keyLow === "s" || keyLow === "x" || code === "KeyS" || code === "KeyX")) {
                  event.preventDefault(); event.stopPropagation();
                  editor.toggleStyles({ strike: true });
                  return;
                }
                if (mod && event.altKey && !event.shiftKey) {
                  const pos = editor.getTextCursorPosition();
                  if (keyLow === "0" || code === "Digit0") { event.preventDefault(); editor.updateBlock(pos.block, { type: "paragraph" }); syncBlocks(); return; }
                  if (keyLow === "1" || keyLow === "2" || keyLow === "3") {
                    const level: 1 | 2 | 3 = keyLow === "1" ? 1 : keyLow === "2" ? 2 : 3;
                    event.preventDefault(); editor.updateBlock(pos.block, { type: "heading", props: { level } }); syncBlocks(); return;
                  }
                  if (keyLow === "4" || code === "Digit4") { event.preventDefault(); editor.updateBlock(pos.block, { type: "checkListItem" }); syncBlocks(); return; }
                  if (keyLow === "5" || code === "Digit5") { event.preventDefault(); editor.updateBlock(pos.block, { type: "bulletListItem" }); syncBlocks(); return; }
                  if (keyLow === "6" || code === "Digit6") { event.preventDefault(); editor.updateBlock(pos.block, { type: "numberedListItem" }); syncBlocks(); return; }
                  if (keyLow === "7" || code === "Digit7") { event.preventDefault(); editor.updateBlock(pos.block, { type: "toggleListItem" }); syncBlocks(); return; }
                  if (keyLow === "8" || code === "Digit8") { event.preventDefault(); editor.updateBlock(pos.block, { type: "codeBlock" }); syncBlocks(); return; }
                }
                if (event.key !== " " || event.nativeEvent.isComposing) return;
                const pos = editor.getTextCursorPosition();
                if (pos.block.type !== "paragraph" || !Array.isArray(pos.block.content)) return;
                const blockText = pos.block.content.map((item) => (item.type === "text" ? item.text : "")).join("").trim();
                if (blockText === ">" || blockText === "》") {
                  event.preventDefault(); event.stopPropagation();
                  editor.updateBlock(pos.block, { type: "toggleListItem", content: [] });
                  editor.setTextCursorPosition(pos.block.id, "start");
                  syncBlocks();
                  return;
                }
                const thMatch = /^[>》](#{1,3})$/.exec(blockText);
                if (thMatch) {
                  const len = thMatch[1].length;
                  const level: 1 | 2 | 3 = len === 1 ? 1 : len === 2 ? 2 : 3;
                  event.preventDefault(); event.stopPropagation();
                  editor.updateBlock(pos.block, { type: "heading", props: { level, isToggleable: true }, content: [] });
                  editor.setTextCursorPosition(pos.block.id, "start");
                  syncBlocks();
                  return;
                }
                if (blockText === "!>" || blockText === "！>" || blockText === "!》") {
                  event.preventDefault(); event.stopPropagation();
                  editor.updateBlock(pos.block, { type: "callout", props: { tone: "note", icon: "💡" }, content: [] });
                  editor.setTextCursorPosition(pos.block.id, "start");
                  syncBlocks();
                  return;
                }
                const mathMatch = /^\$\$([\s\S]*?)\$\$$/.exec(blockText);
                if (blockText === "$$" || mathMatch) {
                  event.preventDefault(); event.stopPropagation();
                  updateEditorBlock(editor, pos.block, { type: "math", props: { latex: mathMatch ? mathMatch[1].trim() : "" } });
                  syncBlocks();
                }              }}
    >
      <NoteLinkContext.Provider value={noteLinkCtxValue}>
        <BlockMenuActionsContext.Provider value={blockMenuCtxValue}>
          {tableNotice}
          {!showingPluginView && (
            <BlockNoteView
              editor={editor}
              editable={!note.locked}
              theme={dark ? "dark" : "light"}
              sideMenu={false}
              formattingToolbar={false}
              slashMenu={false}
              linkToolbar={false}
              onChange={handleEditorChange}
            >
              <SideMenuController sideMenu={NotionSideMenu} />
              <NotesLinkToolbar webOnly />
              <FormattingToolbarController formattingToolbar={NotesBlockFormattingToolbar} />
              <SuggestionMenuController triggerCharacter="/" suggestionMenuComponent={CompactSlashMenu} getItems={getSlashMenuItems} />
              <SuggestionMenuController triggerCharacter="／" suggestionMenuComponent={CompactSlashMenu} getItems={getSlashMenuItems} />
              <SuggestionMenuController triggerCharacter="@" suggestionMenuComponent={CompactMentionMenu} getItems={getMentionItems} />
              <SuggestionMenuController triggerCharacter="＠" suggestionMenuComponent={CompactMentionMenu} getItems={getMentionItems} />
              <SuggestionMenuController triggerCharacter="[[" suggestionMenuComponent={CompactMentionMenu} getItems={getWikiLinkItems} />
              <SuggestionMenuController triggerCharacter="【【" suggestionMenuComponent={CompactMentionMenu} getItems={getWikiLinkItems} />
            </BlockNoteView>
          )}
        </BlockMenuActionsContext.Provider>
      </NoteLinkContext.Provider>
    </div>
  );

  return (
    <div className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background text-text">
      <header className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-border-variant/70 px-3 text-xs">
        <div className="flex min-w-0 items-center gap-1 text-subtext">
          <IconButton size="small" disabled={!canGoBack} aria-label="后退" onClick={onGoBack}><ArrowLeft size={13} /></IconButton>
          <IconButton size="small" disabled={!canGoForward} aria-label="前进" onClick={onGoForward}><ArrowRight size={13} /></IconButton>
          {folderName && (
            <>
              <Folder size={12} className="ms-1 shrink-0 text-muted" />
              <span className="max-w-28 truncate">{folderName}</span>
              <ChevronRight size={11} className="shrink-0 text-muted" />
            </>
          )}
          {ancestors.map((anc) => (
            <button key={anc.id} type="button" onClick={() => onSelectNote(anc.id)} className="flex max-w-28 cursor-pointer items-center gap-1 truncate hover:text-text">
              <span className="truncate">{anc.title || "无标题"}</span>
              <ChevronRight size={11} className="shrink-0 text-muted" />
            </button>
          ))}
          <span className="truncate font-medium text-text">{note.icon ? `${note.icon} ` : ""}{note.title || "未命名笔记"}</span>
        </div>

        <div className="relative flex shrink-0 items-center gap-0.5">
          {pluginSidebarView ? (
            <button
              type="button"
              onClick={() => setPluginViewActive((v) => !v)}
              className="me-1 cursor-pointer rounded border border-border px-2 py-0.5 text-2xs text-subtext hover:bg-surface hover:text-text"
            >
              {showingPluginView ? "文档视图" : pluginSidebarView.label}
            </button>
          ) : (note.id === MEDIA_ASSET_NOTE_ID || note.title.includes("素材库")) && (
            <button
              type="button"
              onClick={onOpenExtensions}
              className="me-1 cursor-pointer rounded border border-dashed border-border px-2 py-0.5 text-2xs text-muted hover:bg-surface hover:text-text"
            >
              安装画廊插件
            </button>
          )}
          <Tooltip interactive content="复制链接">
            <IconButton size="small" aria-label="复制链接" onClick={() => void handleCopy2Ai()}>
              {copiedAi ? <Check size={13} className="text-accent-teal" /> : <Link2 size={13} />}
            </IconButton>
          </Tooltip>
          <Tooltip interactive content="插件中心">
            <IconButton size="small" aria-label="插件中心" onClick={onOpenExtensions}>
              <Puzzle size={13} />
            </IconButton>
          </Tooltip>
          {pluginModals.map((modal) => (
            <Tooltip key={modal.id} interactive content={modal.label}>
              <IconButton size="small" aria-label={modal.label} onClick={() => onOpenPluginModal(modal.id)}>
                <Blocks size={13} />
              </IconButton>
            </Tooltip>
          ))}
          <Tooltip interactive content="大纲与双向链接">
            <IconButton size="small" aria-label="大纲与双向链接" aria-pressed={tocOpen} onClick={() => setTocOpen((v) => !v)}>
              <ListTree size={13} />
            </IconButton>
          </Tooltip>
          <Tooltip interactive content={note.fullWidth ? "标准宽" : "全宽页面"}>
            <IconButton size="small" aria-label="页面宽度" aria-pressed={Boolean(note.fullWidth)} onClick={() => onPatchNote({ fullWidth: !note.fullWidth })}>
              <MoveHorizontal size={13} />
            </IconButton>
          </Tooltip>
          <Tooltip interactive content={`纸面主题：${surfaceTheme}`}>
            <IconButton size="small" aria-label="切换纸面主题" onClick={onCycleSurfaceTheme}>
              {dark ? <Moon size={13} /> : <Sun size={13} />}
            </IconButton>
          </Tooltip>
          <Tooltip interactive content="版本历史">
            <IconButton size="small" aria-label="版本历史" onClick={() => setHistoryModalOpen(true)}>
              <History size={13} />
            </IconButton>
          </Tooltip>
          <IconButton size="small" aria-label="页面菜单" aria-expanded={pageMenuOpen} onClick={() => setPageMenuOpen((v) => !v)}>
            <MoreHorizontal size={14} />
          </IconButton>
          {pageMenuOpen && (
            <div className="absolute end-0 top-9 z-40 w-60 rounded-xl border border-border bg-background p-2 text-xs shadow-dropdown">
              <div className="mb-1.5 border-b border-border-variant/70 px-0.5 pb-2">
                <div className="mb-1.5 px-1 text-xs font-medium text-muted">字体样式</div>
                <div className="grid grid-cols-3 gap-1">
                  {(
                    [
                      { id: "latex", label: "LaTeX", sample: "∑" },
                      { id: "sans", label: "默认", sample: "Ag" },
                      { id: "serif", label: "衬线体", sample: "Ag" },
                    ] as const
                  ).map((f) => {
                    const active = effectiveFont === f.id;
                    return (
                      <button
                        key={f.id}
                        type="button"
                        onClick={() => onPatchNote({ fontStyle: f.id })}
                        className={`flex cursor-pointer flex-col items-center rounded-lg border py-1.5 transition-colors ${
                          active
                            ? "border-accent-blue bg-surface text-accent-blue"
                            : "border-transparent text-subtext hover:bg-surface/70 hover:text-text"
                        }`}
                      >
                        <span
                          className={`text-sm font-semibold leading-tight ${
                            f.id === "latex" || f.id === "serif" ? "font-serif" : ""
                          }`}
                        >
                          {f.sample}
                        </span>
                        <span className="mt-0.5 text-2xs">{f.label}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
              <button
                type="button"
                onClick={() => {
                  setCoverPickerOpen((v) => !v);
                  setPageMenuOpen(false);
                }}
                className="flex w-full cursor-pointer items-center justify-between rounded px-2 py-1.5 hover:bg-surface"
              >
                <span className="flex items-center gap-1.5">
                  <Image size={12} />
                  <span>{note.cover ? "更换横幅" : "添加横幅"}</span>
                </span>
                <span className="text-muted">{note.cover ? NOTE_COVER_THEMES[note.cover].label : ""}</span>
              </button>
              <button type="button" onClick={() => { onPatchNote({ smallText: !note.smallText }); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center justify-between rounded px-2 py-1.5 hover:bg-surface">
                <span>小字号</span><span className="text-muted">{note.smallText ? "开" : "关"}</span>
              </button>
              <button type="button" onClick={() => { onPatchNote({ locked: !note.locked }); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center justify-between rounded px-2 py-1.5 hover:bg-surface">
                <span className="flex items-center gap-1.5">{note.locked ? <Lock size={12} /> : <Unlock size={12} />}锁定编辑</span>
                <span className="text-muted">{note.locked ? "已锁" : "可编"}</span>
              </button>
              <button type="button" onClick={() => { onPatchNote({ pinned: !note.pinned }); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center justify-between rounded px-2 py-1.5 hover:bg-surface">
                <span className="flex items-center gap-1.5"><Star size={12} />置顶笔记</span>
                <span className="text-muted">{note.pinned ? "已置顶" : ""}</span>
              </button>
              <button type="button" onClick={() => { handleToggleAllToggles(); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 hover:bg-surface">
                <ChevronsDownUp size={12} /><span>展开/折叠全部折叠块</span>
              </button>
              <button type="button" onClick={() => { onNewSubpage(note.id); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 hover:bg-surface">
                <FilePlus2 size={12} /><span>新建子页面</span>
              </button>
              <button type="button" onClick={() => { void handleCopyMarkdown(); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 hover:bg-surface">
                {copied ? <Check size={12} /> : <Copy size={12} />}<span>复制 Markdown</span>
              </button>
              <button type="button" onClick={() => { setImportModalOpen(true); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 hover:bg-surface">
                <Upload size={12} /><span>导入 Markdown</span>
              </button>
              <button type="button" onClick={() => { void handleDownloadMarkdown(); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 hover:bg-surface">
                <Download size={12} /><span>导出 .md 文件</span>
              </button>
              <button type="button" onClick={() => { onDuplicateNote(note.id); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 hover:bg-surface">
                <CopyPlus size={12} /><span>复制副本</span>
              </button>
              <button type="button" onClick={() => { onDeleteNote(note.id); setPageMenuOpen(false); }} className="flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1.5 text-accent-red hover:bg-surface">
                <Trash2 size={12} /><span>移入回收站</span>
              </button>
              <div className="mt-1 border-t border-border-variant px-2 pt-1 text-2xs text-muted">
                {stats.chars} 字 · {formatSavedTime(note.updatedAt)}
              </div>
            </div>
          )}
        </div>
      </header>

      <div className="relative flex min-h-0 flex-1 overflow-hidden">
        <div
          ref={scrollViewportRef}
          data-notes-scroll-viewport=""
          onScroll={(e) => {
            if (restoringScrollRef.current) return;
            const top = e.currentTarget.scrollTop;
            lastKnownScrollTopRef.current = top;
            scrollPositionsRef?.current.set(note.id, top);
          }}
          className={`orx-notes-scroll min-h-0 flex-1 overflow-y-auto [scrollbar-width:thin] ${fontClassFor(note.fontStyle)} ${note.smallText ? "orx-notes-small-text" : ""}`}
        >
          {coverDef && (
            <div className="h-28 w-full" style={{ background: dark ? coverDef.dark : coverDef.light }} />
          )}
          <div className={`mx-auto w-full px-6 pt-6 pb-28 sm:px-12 ${note.fullWidth ? "max-w-none" : "max-w-3xl"}`}>
            {coverPickerOpen && !note.locked && (
              <div className="mb-4 flex flex-wrap items-center gap-1.5 rounded-lg border border-border bg-surface/60 p-2 text-2xs">
                <span className="me-1 text-muted">页面横幅：</span>
                {Object.entries(NOTE_COVER_THEMES).map(([k, def]) => (
                  <button
                    key={k}
                    type="button"
                    onClick={() => {
                      if (isNoteCoverTheme(k)) onPatchNote({ cover: k });
                      setCoverPickerOpen(false);
                    }}
                    className={`cursor-pointer rounded border px-2 py-0.5 transition-colors hover:bg-background ${
                      note.cover === k ? "border-accent-blue bg-background text-accent-blue" : "border-border text-subtext"
                    }`}
                  >
                    {def.label}
                  </button>
                ))}
                {note.cover && (
                  <button
                    type="button"
                    onClick={() => {
                      onPatchNote({ cover: null });
                      setCoverPickerOpen(false);
                    }}
                    className="cursor-pointer px-1.5 text-muted hover:text-text"
                  >
                    移除横幅
                  </button>
                )}
              </div>
            )}

            {/* Restrained LaTeX Academic Paper Header (Centered by default in LaTeX mode, Zero Clutter!) */}
            <header
              className={`group/header relative mb-6 border-b border-border-variant/80 pb-4 ${
                effectiveFont === "latex" ? "text-center" : ""
              }`}
            >
              <div
                className={`relative flex items-start gap-2 ${
                  effectiveFont === "latex" ? "justify-center" : ""
                }`}
              >
                {note.icon ? (
                  <button
                    type="button"
                    disabled={note.locked}
                    onClick={() => setIconPickerOpen((v) => !v)}
                    className="mt-1 flex h-8 w-8 shrink-0 cursor-pointer items-center justify-center rounded-lg text-2xl leading-none transition-colors hover:bg-surface disabled:cursor-default"
                  >
                    {note.icon}
                  </button>
                ) : (
                  !note.locked && (
                    <button
                      type="button"
                      title="设置图标"
                      aria-label="添加图标"
                      onClick={() => setIconPickerOpen((v) => !v)}
                      className="absolute -start-7 top-1.5 flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted opacity-0 transition-opacity group-hover/header:opacity-65 hover:bg-surface hover:text-text hover:opacity-100 focus-visible:opacity-100"
                    >
                      <Smile size={13} />
                    </button>
                  )
                )}

                <textarea
                  ref={titleRef}
                  rows={1}
                  spellCheck={false}
                  value={note.title}
                  readOnly={Boolean(note.locked)}
                  placeholder={notesLabels().untitled}
                  onChange={(event) => onPatchNote({ title: event.target.value.replace(/\n/g, " ") })}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      if (editor.document.length > 0) {
                        const first = editor.document[0];
                        try {
                          editor.setTextCursorPosition(first, "start");
                        } catch {
                          // Ignore non-text block
                        }
                      }
                      editor.focus();
                    }
                  }}
                  className={`orx-ghost-input m-0 w-full resize-none overflow-hidden font-bold leading-snug tracking-tight text-text placeholder:text-muted/65 ${
                    note.smallText ? "text-xl sm:text-2xl" : "text-2xl sm:text-3xl"
                  } ${effectiveFont === "latex" ? "text-center" : ""}`}
                />

                {iconPickerOpen && !note.locked && (
                  <>
                    <div className="fixed inset-0 z-20" onClick={() => setIconPickerOpen(false)} />
                    <div className="absolute start-0 top-10 z-30 w-60 rounded-xl border border-border bg-background p-2.5 text-start shadow-dropdown">
                      <div className="mb-1.5 flex items-center justify-between text-xs text-muted">
                        <span>图标</span>
                        {note.icon && (
                          <button
                            type="button"
                            onClick={() => {
                              onPatchNote({ icon: null });
                              setIconPickerOpen(false);
                            }}
                            className="cursor-pointer text-subtext hover:text-text"
                          >
                            移除
                          </button>
                        )}
                      </div>
                      <div className="grid grid-cols-8 gap-1">
                        {NOTE_ICON_PRESETS.map((emoji) => (
                          <button
                            key={emoji}
                            type="button"
                            onClick={() => {
                              onPatchNote({ icon: emoji });
                              setIconPickerOpen(false);
                            }}
                            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-md text-base hover:bg-surface"
                          >
                            {emoji}
                          </button>
                        ))}
                      </div>
                    </div>
                  </>
                )}
              </div>

              {/* Subtle Single-Line Academic Metadata & Icon-Only Tag Trigger */}
              <div
                className={`mt-2.5 flex flex-wrap items-center gap-1.5 text-xs text-muted ${
                  effectiveFont === "latex" ? "justify-center" : ""
                }`}
              >
                <span>{new Date(note.updatedAt).toISOString().slice(0, 10)}</span>
                <span>·</span>
                <span>{stats.chars} 字</span>
                {folderName && (
                  <>
                    <span>·</span>
                    <span className="inline-flex items-center gap-1 text-subtext">
                      <Folder size={10.5} />
                      <span>{folderName}</span>
                    </span>
                  </>
                )}
                {(note.tags ?? []).length > 0 && <span>·</span>}
                {(note.tags ?? []).map((tag) => (
                  <span
                    key={tag}
                    className="group/tag relative inline-flex h-[19px] items-center gap-1 rounded-full border border-border-variant/85 bg-surface/50 px-2 text-2xs font-medium tracking-wide text-subtext transition-colors hover:border-border hover:bg-surface hover:text-text"
                  >
                    <span className="h-1 w-1 shrink-0 rounded-full bg-subtext/55" />
                    <span>{tag}</span>
                    {!note.locked && (
                      <button
                        type="button"
                        aria-label={`移除标签 ${tag}`}
                        onClick={() =>
                          onPatchNote({ tags: (note.tags ?? []).filter((t) => t !== tag) })
                        }
                        className="ms-0.5 inline-flex h-3 w-3 cursor-pointer items-center justify-center rounded-full text-muted opacity-45 transition-opacity group-hover/tag:opacity-100 hover:bg-panel hover:text-text"
                      >
                        <X size={8.5} />
                      </button>
                    )}
                  </span>
                ))}
                {!note.locked &&
                  (addingTag ? (
                    <input
                      autoFocus
                      value={tagDraft}
                      onChange={(e) => setTagDraft(e.target.value)}
                      onBlur={handleAddTag}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          handleAddTag();
                        } else if (e.key === "Escape") {
                          setAddingTag(false);
                          setTagDraft("");
                        }
                      }}
                      placeholder="输入标签回车…"
                      className="orx-ghost-input w-20 border-b border-border text-xs text-text placeholder:text-muted/60"
                    />
                  ) : (
                    <button
                      type="button"
                      title="添加标签"
                      aria-label="添加标签"
                      onClick={() => setAddingTag(true)}
                      className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded-full text-muted/75 transition-colors hover:bg-surface hover:text-text"
                    >
                      <Plus size={11} />
                    </button>
                  ))}
              </div>
            </header>

            {showingPluginView && pluginSidebarView && pluginSidebarView.render({
              note,
              allNotes,
              editable: !note.locked,
              onUpdateNote: (patch) => onPatchNote(patch),
              onSelectNote,
              onSwitchToDocument: () => setPluginViewActive(false),
            })}

            {wrapCanvasWithPluginOverlays({
              note,
              editor: editorBridge,
              editable: !note.locked,
              onAppendBlocks: appendPluginBlocks,
              children: editorBody,
            })}
          </div>
        </div>

                {tocOpen && (
          <aside className="absolute end-0 top-0 bottom-0 z-30 flex w-64 shrink-0 flex-col border-s border-border bg-background p-3 shadow-dropdown lg:static lg:z-auto lg:w-60 lg:border-border-variant/70 lg:bg-surface/20 lg:shadow-none">
            <div className="mb-2 flex items-center justify-between gap-1 text-xs font-semibold text-subtext">
              <div className="inline-flex items-center gap-0.5 rounded-md border border-border-variant bg-background/70 p-0.5">
                <button
                  type="button"
                  onClick={() => setRightPanelTab("toc")}
                  className={`inline-flex cursor-pointer items-center gap-1 rounded px-2 py-0.5 text-2xs transition-colors ${
                    rightPanelTab === "toc" ? "bg-surface font-medium text-text" : "text-muted hover:text-text"
                  }`}
                >
                  <ListTree size={11} />
                  <span>大纲</span>
                </button>
                <button
                  type="button"
                  onClick={() => setRightPanelTab("backlinks")}
                  className={`inline-flex cursor-pointer items-center gap-1 rounded px-2 py-0.5 text-2xs transition-colors ${
                    rightPanelTab === "backlinks" ? "bg-surface font-medium text-text" : "text-muted hover:text-text"
                  }`}
                >
                  <Link2 size={11} />
                  <span>反链 {(notesIndex.backlinks[note.id] ?? []).length}</span>
                </button>
              </div>
              <button
                type="button"
                aria-label="关闭目录与反链面板"
                onClick={() => setTocOpen(false)}
                className="cursor-pointer text-muted hover:text-text"
              >
                <X size={12} />
              </button>
            </div>
            {rightPanelTab === "backlinks" ? (
              <NotesBacklinksPanel
                note={note}
                index={notesIndex}
                onSelectNote={onSelectNote}
                onCreateNoteFromLink={onCreateNoteFromLink}
                              />
            ) : outline.length === 0 ? (
              <div className="py-4 text-xs text-muted">
                添加标题或顶层折叠块后，将自动在此生成跳转目录。
              </div>
            ) : (
              <div className="flex flex-1 flex-col gap-0.5 overflow-y-auto [scrollbar-width:thin]">
                {outline.map((item, idx) => (
                  <button
                    key={item.id || `${idx}`}
                    type="button"
                    onClick={() => item.id && jumpToBlock(item.id)}
                    style={{ paddingInlineStart: `${(item.level - 1) * 10 + 6}px` }}
                    className="flex items-center gap-1.5 rounded-md py-1 pe-2 text-start text-xs text-subtext transition-colors hover:bg-surface hover:text-text"
                  >
                    {item.kind === "toggle" && (
                      <ChevronRight size={10} className="shrink-0 text-muted" />
                    )}
                    <span className="truncate">{item.title}</span>
                  </button>
                ))}
              </div>
            )}
          </aside>
        )}
      </div>

      {historyModalOpen && (
        <Suspense fallback={null}>
          <LazyNoteHistoryModal
            note={note}
            liveBlocks={toNoteBlocks(editor.document)}
            onClose={() => setHistoryModalOpen(false)}
            onRestoreVersion={handleRestoreVersionSnapshot}
            onForkVersionAsNewNote={handleForkVersionAsNewNote}
          />
        </Suspense>
      )}

            {importModalOpen && (
        <NotesModal
          ariaLabel="导入 Markdown 到当前笔记"
          icon={<Download size={15} />}
          title="导入 Markdown 到当前笔记"
          maxWidthClass="max-w-lg"
          onClose={() => {
            if (!commandPaletteOpen && !commandPaletteClosingRef?.current) setImportModalOpen(false);
          }}
          footer={
            <>
              <Button size="small" variant="ghost" onClick={() => setImportModalOpen(false)}>
                取消
              </Button>
              <Button size="small" variant="primary" onClick={handleImportMarkdown}>
                解析并插入块
              </Button>
            </>
          }
        >
          <textarea
            autoFocus
            rows={8}
            value={importMdDraft}
            onChange={(e) => setImportMdDraft(e.target.value)}
            placeholder="粘贴任意 Markdown 内容（标题、列表、代码块、表格等），将自动转为结构化块追加到当前笔记末尾..."
            className="w-full resize-y rounded-lg border border-border bg-surface/50 p-3 font-mono text-xs text-text outline-none focus:border-focus"
          />
        </NotesModal>
      )}

      {pluginModals.map((modal) =>
        activePluginModal?.id === modal.id ? (
          <Suspense key={modal.id} fallback={null}>
            {modal.render({
              open: true,
              payload: activePluginModal.payload,
              note,
              editor: editorBridge,
              onClose: onClosePluginModal,
              onInsertBlock: (block) => {
                insertBlockAfterCursor(block);
                onClosePluginModal();
              },
            })}
          </Suspense>
        ) : null,
      )}
    </div>
  );
});

export interface NotesTabProps {
  onActiveNoteChange?: (id: string | null) => void;
  currentProjectId?: string | null;
  currentSessionId?: string | null;
  initialNoteRef?: string | null;
  activeBlockTab?: OpenNoteBlockTab | null;
  splitBlockTab?: OpenNoteBlockTab | null;
  onOpenBlockTab?: (target: OpenNoteBlockTab) => void;
  onShowSourceNote?: () => void;
  preferredHarness?: HarnessId | null;
  preferredModel?: string | null;
  onOpenSession?: (sessionId: string, projectId?: string) => void;
  onOpenFile?: NotesOpenFileHandler;
}

export function NotesTab({
  onActiveNoteChange,
  currentProjectId = null,
  currentSessionId = null,
  initialNoteRef = null,
  activeBlockTab = null,
  splitBlockTab = null,
  onOpenBlockTab,
  onShowSourceNote,
  preferredHarness = null,
  preferredModel = null,
  onOpenSession,
  onOpenFile,
}: NotesTabProps = {}) {
  const dark = useDocumentDarkMode();
  const parentWorkspaceDom = useContext(WorkspaceDomContext);
  const [notesPortalEl, setNotesPortalEl] = useState<HTMLDivElement | null>(null);
  const notesRootRef = useRef<HTMLDivElement>(null);
  const scrollPositionsRef = useRef<Map<string, number>>(new Map());
  const notesWorkspaceDom = useMemo(
    () => ({
      ...parentWorkspaceDom,
      portalContainer: notesPortalEl ?? parentWorkspaceDom.portalContainer,
    }),
    [notesPortalEl, parentWorkspaceDom],
  );
  const [surfaceTheme, setSurfaceTheme] = useState<NotesSurfaceTheme>(() =>
    loadInitialNotesSurfaceTheme(),
  );
  const resolvedSurface: "paper" | "warm" | "dark" =
    surfaceTheme === "paper" ? "paper" : surfaceTheme === "warm" ? "warm" : dark ? "dark" : "paper";
  const notesEffectiveDark = resolvedSurface === "dark";

  // Sync portal variables from computed CSS tokens on `.orx-notes-root` (zero raw hex values in TS)
  useLayoutEffect(() => {
    if (typeof document === "undefined") return;
    const root = document.documentElement;
    const sourceEl = notesRootRef.current ?? notesPortalEl?.parentElement ?? root;
    const cs = getComputedStyle(sourceEl);
    const readVar = (name: string) => cs.getPropertyValue(name).trim();
    const bg = readVar("--base");
    const surface = readVar("--surface");
    const text = readVar("--text");
    const muted = readVar("--muted");
    const border = readVar("--border");
    if (bg) root.style.setProperty("--notes-portal-bg", bg);
    if (surface) root.style.setProperty("--notes-portal-surface", surface);
    if (text) root.style.setProperty("--notes-portal-text", text);
    if (muted) root.style.setProperty("--notes-portal-muted", muted);
    if (border) root.style.setProperty("--notes-portal-border", border);
  }, [dark, notesPortalEl, resolvedSurface]);

  const handleCycleSurfaceTheme = useCallback(() => {
    setSurfaceTheme((cur) => {
      const next: NotesSurfaceTheme =
        cur === "paper" ? "warm" : cur === "warm" ? "auto" : "paper";
      saveNotesSurfaceTheme(next);
      return next;
    });
  }, []);
  const {owner} = useMachines();
  const initialParsedRef = useMemo(() => {
    const raw = (initialNoteRef ?? "").trim();
    if (!raw) return null;
    const parsed = parseInternalNoteLink(raw);
    if (parsed) return parsed;
    const hashIdx = raw.indexOf("#");
    if (hashIdx === -1) return { noteId: raw, blockId: null };
    return { noteId: raw.slice(0, hashIdx).trim(), blockId: raw.slice(hashIdx + 1).trim() || null };
  }, [initialNoteRef]);
  const [railCollapsed, setRailCollapsed] = useState(
    () => typeof window !== "undefined" && window.innerWidth < 680,
  );
  const wasNarrowContainerRef = useRef(typeof window !== "undefined" && window.innerWidth < 640);
  useEffect(() => {
    const el = notesRootRef.current;
    if (!el || typeof ResizeObserver === "undefined") return undefined;
    const ro = new ResizeObserver((entries) => {
      const width = entries[entries.length - 1]?.contentRect.width ?? el.clientWidth;
      if (width <= 0) return;
      const isNarrow = width < 640;
      if (isNarrow && !wasNarrowContainerRef.current) {
        setRailCollapsed(true);
      }
      wasNarrowContainerRef.current = isNarrow;
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const [tocOpen, setTocOpen] = useState(false);
  const [rightPanelTab, setRightPanelTab] = useState<"toc" | "backlinks">("toc");
  const [activePluginModal, setActivePluginModal] = useState<{ id: string; payload: string | null } | null>(null);
  const openPluginModal = useCallback((modalId: string, payload?: string) => {
    setActivePluginModal({ id: modalId, payload: payload ?? null });
  }, []);
  const closePluginModal = useCallback(() => setActivePluginModal(null), []);
  const [historyModalOpen, setHistoryModalOpen] = useState(false);
  const [extensionsModalOpen, setExtensionsModalOpen] = useState(false);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const registeredPlugins = useNotePlugins();
  useEffect(() => {
    ensureExtensionHostStarted();
  }, []);
  const commandPaletteClosingRef = useRef(false);
  const [trashOpen, setTrashOpen] = useState(false);
  const {
    folders, activeNoteId, remoteRevision, pendingJump, setPendingJump,
    activeNoteIdRef, canvasWriterRef, flushDraftStorage, transformWidgetProps, updateWidgetBlock,
    navBounds, selectNote, goBackNote, goForwardNote, handleNewNote, handleDuplicateNote,
    handleImportSharedNote, handleMoveBlockToNote, handleNewFolder, handleDeleteNote,
    handleRestoreNote, handlePurgeNote, handleEmptyTrash, handleDeleteFolder, handleRenameNote,
    handleToggleNotePinned, handleMoveNote, handleRenameFolder, handleToggleFolderCollapsed,
    activeNotes, trashedNotes, activeNote, resolvedActiveNoteId, activeFolderName, notesIndex, activeAncestors,
    handleCreateNoteFromLink, handleNewSubpage, handlePatchNoteById,
  } = useNotesWorkspaceSync({
    initialParsedRef, ownerApi: owner.api, notesRootRef, scrollPositionsRef, onActiveNoteChange, onTrashEmptied: () => setTrashOpen(false),
  });

  const handleOpenCommandPalette = useCallback(() => setCommandPaletteOpen(true), []);
  const handleCloseCommandPalette = useCallback(() => {
    commandPaletteClosingRef.current = true;
    window.setTimeout(() => {
      commandPaletteClosingRef.current = false;
    }, 0);
    setCommandPaletteOpen(false);
  }, []);
  const handleClearPendingJump = useCallback(() => setPendingJump(null), [setPendingJump]);

  const embeddedBranch = useRef<{ noteId: string; branch: NotesEmbeddedBranch } | null>(null);
  const publishEmbeddedBranch = useCallback((noteId: string, branch: NotesEmbeddedBranch) => {
    const entry = { noteId, branch };
    embeddedBranch.current = entry;
    return () => {
      if (embeddedBranch.current === entry) embeddedBranch.current = null;
    };
  }, []);
  const getEmbeddedBranch = useCallback((noteId: string) =>
    embeddedBranch.current?.noteId === noteId ? embeddedBranch.current.branch : undefined, []);

  const [sidebarFile, setSidebarFile] = useState<SidebarFileTarget | null>(null);
  const openFileInSidebar = useCallback<NotesOpenFileHandler>((path, sessionId, line, exp, ref) => {
    setSidebarFile({ path, sessionId, line, exp, ref });
  }, []);
  const hostContextValue = useMemo<NotesHostContextValue>(
    () => ({
      currentProjectId,
      currentSessionId,
      currentNoteId: activeNoteId,
      preferredHarness,
      preferredModel,
      onOpenSession,
      onOpenFile: openFileInSidebar,
      onOpenPluginModal: openPluginModal,
      onTransformWidgetProps: (blockId, transform) => {
        const nid = activeNoteIdRef.current;
        if (nid) transformWidgetProps(nid, blockId, transform);
      },
      onPatchWidgetBlock: (blockId, patch, targetNoteId) => {
        const nid = targetNoteId || activeNoteIdRef.current;
        if (nid) updateWidgetBlock(nid, blockId, patch);
      },
      publishEmbeddedBranch,
      getEmbeddedBranch,
    }),
    [activeNoteId, activeNoteIdRef, currentProjectId, currentSessionId, publishEmbeddedBranch,
     getEmbeddedBranch, openFileInSidebar, onOpenSession, openPluginModal, preferredHarness, preferredModel, transformWidgetProps, updateWidgetBlock],
  );

  const showSourceNote = useCallback((noteId: string, opts?: { blockId?: string; anchor?: string }) => {
    selectNote(noteId, opts);
    onShowSourceNote?.();
  }, [onShowSourceNote, selectNote]);

  const renderBlockTab = (tab: OpenNoteBlockTab) => {
    const source = activeNotes.find((entry) => entry.id === tab.noteId);
    const block = source && findBlockInTree(source.blocks, tab.blockId);
    const sourceTitle = source?.title || "未命名笔记";
    return (
      <section aria-label={tab.label} className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {source && (
          <div className="flex shrink-0 items-center border-b border-border-variant px-2.5 py-1.5">
            <button
              type="button"
              aria-label={`回到原笔记 · ${sourceTitle}`}
              title={`回到原笔记 · ${sourceTitle}`}
              className="inline-flex min-h-7 min-w-0 items-center gap-1.5 rounded-md px-2 text-xs text-subtext hover:bg-surface hover:text-text focus-visible:outline-focus"
              onClick={() => showSourceNote(source.id, { blockId: tab.blockId })}
            >
              <ArrowLeft size={14} className="shrink-0" aria-hidden="true" />
              <span className="truncate">{sourceTitle}</span>
            </button>
          </div>
        )}
        <div className="min-h-0 flex-1 overflow-auto">
          <div className="mx-auto w-full max-w-5xl px-3 py-3 sm:px-6">
            {source && block ? (
              <NotesHostContext.Provider value={{
                ...hostContextValue,
                currentNoteId: source.id,
                onOpenFile,
                onTransformWidgetProps: !source.locked && block.type === "widget"
                  ? (blockId, transform) => transformWidgetProps(source.id, blockId, transform)
                  : undefined,
                onPatchWidgetBlock: !source.locked && block.type === "widget"
                  ? (blockId, patch, targetNoteId) => updateWidgetBlock(targetNoteId || source.id, blockId, patch)
                  : undefined,
              }}>
                <NoteEditorBoundary key={`${source.id}#${tab.blockId}`} id={`${source.id}#${tab.blockId}`}>
                  <NoteBlockPane
                    block={block}
                    note={source}
                    activeNotes={activeNotes}
                    dark={notesEffectiveDark}
                    onOpenNote={showSourceNote}
                  />
                </NoteEditorBoundary>
              </NotesHostContext.Provider>
            ) : (
              <p role="status" className="px-2 py-8 text-sm text-subtext">这个区块已移走或删除。</p>
            )}
          </div>
        </div>
      </section>
    );
  };

  return (
    <NotesHostContext.Provider value={hostContextValue}>
      <div
        ref={notesRootRef}
        data-notes-surface={resolvedSurface}
        data-link-arrows={""}
        className="orx-notes-root flex min-h-0 min-w-0 flex-1 overflow-hidden bg-background text-text"
      >
        <WorkspaceDomContext.Provider value={notesWorkspaceDom}>
          <div className={splitBlockTab ? "orx-notes-split" : "contents"}>
          {activeBlockTab && renderBlockTab(activeBlockTab)}
          <div className={activeBlockTab ? "hidden" : splitBlockTab ? "flex min-h-0 min-w-0 flex-1 overflow-hidden" : "contents"}>
          <NotesSidebar
            notes={activeNotes} trashedNotes={trashedNotes} folders={folders} activeNoteId={resolvedActiveNoteId}
            railCollapsed={railCollapsed} trashOpen={trashOpen} onSetTrashOpen={setTrashOpen}
            onSetRailCollapsed={setRailCollapsed} onSelectNote={selectNote} onNewNote={handleNewNote}
            onOpenCommandPalette={handleOpenCommandPalette} onOpenExtensions={() => setExtensionsModalOpen(true)} onDuplicateNote={handleDuplicateNote}
            onDeleteNote={handleDeleteNote} onRestoreNote={handleRestoreNote} onPurgeNote={handlePurgeNote}
            onEmptyTrash={handleEmptyTrash} onRenameNote={handleRenameNote}
            onToggleNotePinned={handleToggleNotePinned} onMoveNote={handleMoveNote} onNewFolder={handleNewFolder}
            onRenameFolder={handleRenameFolder} onToggleFolderCollapsed={handleToggleFolderCollapsed}
            onDeleteFolder={handleDeleteFolder}
          />

          {activeNote ? (
            <NoteEditorBoundary key={activeNote.id} id={activeNote.id}>
              <NoteEditorCanvas
            externalRevision={remoteRevision} note={activeNote} allNotes={activeNotes} notesIndex={notesIndex}
            folderName={activeFolderName} ancestors={activeAncestors} dark={notesEffectiveDark}
            surfaceTheme={surfaceTheme} onCycleSurfaceTheme={handleCycleSurfaceTheme} onSelectNote={selectNote}
            canGoBack={navBounds.canBack} canGoForward={navBounds.canForward} onGoBack={goBackNote}
            onGoForward={goForwardNote} scrollPositionsRef={scrollPositionsRef}
            commandPaletteOpen={commandPaletteOpen} commandPaletteClosingRef={commandPaletteClosingRef}
            onOpenBlockTab={onOpenBlockTab}
            pendingJump={!activeBlockTab && pendingJump?.noteId === activeNote.id ? pendingJump : null}
            onClearPendingJump={handleClearPendingJump} onCreateNoteFromLink={handleCreateNoteFromLink}
            onNewSubpage={handleNewSubpage} onDuplicateNote={handleDuplicateNote} onDeleteNote={handleDeleteNote}
            onImportNote={handleImportSharedNote} onMoveBlockToNote={handleMoveBlockToNote}
            canvasWriterRef={canvasWriterRef} tocOpen={tocOpen} onSetTocOpen={setTocOpen}
            rightPanelTab={rightPanelTab} onSetRightPanelTab={setRightPanelTab} activePluginModal={activePluginModal}
            onOpenPluginModal={openPluginModal} onClosePluginModal={closePluginModal} onOpenExtensions={() => setExtensionsModalOpen(true)}
            historyModalOpen={historyModalOpen} onSetHistoryModalOpen={setHistoryModalOpen}
            onFlushDraft={flushDraftStorage} onPatchNote={handlePatchNoteById}
              />
            </NoteEditorBoundary>
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center text-sm text-subtext">
              <FileText size={24} className="text-muted" />
              <p className="max-w-xs">{notesLabels().emptyHint}</p>
              <Button size="small" onClick={() => handleNewNote(null)}>
                <Plus size={14} />
                <span>{notesLabels().newNote}</span>
              </Button>
            </div>
          )}

          {sidebarFile && (
            <Suspense fallback={null}>
              <LazyNotesFileSidebar
                file={sidebarFile}
                projectId={currentProjectId}
                onClose={() => setSidebarFile(null)}
                onOpenNestedFile={(next) => setSidebarFile(next)}
                onOpenInMainPane={onOpenFile}
              />
            </Suspense>
          )}

          {/* Global Ctrl/Cmd+K Command Palette & CJK Search (Lazy-loaded) */}
          {commandPaletteOpen && (
            <Suspense fallback={null}>
              <LazyNotesCommandPalette
            notes={activeNotes} trashedCount={trashedNotes.length} onSelectNote={selectNote}
            onNewNote={() => handleNewNote(null)}
            onToggleBacklinks={() => {
            setRightPanelTab("backlinks");
            setTocOpen(true);
            }}
            onOpenComponents={registeredPlugins.some((plugin) => plugin.modals?.some((modal) => modal.id === "component-library")) ? () => openPluginModal("component-library") : undefined}
            onOpenExtensions={() => setExtensionsModalOpen(true)}
            onOpenHistory={() => setHistoryModalOpen(true)}
            onCycleSurface={handleCycleSurfaceTheme}
            onOpenTrash={() => {
            setRailCollapsed(false);
            setTrashOpen(true);
            }}
            onClose={handleCloseCommandPalette}
              />
            </Suspense>
          )}

          {extensionsModalOpen && (
            <Suspense fallback={null}>
              <LazyExtensionManagerModal onClose={() => setExtensionsModalOpen(false)} />
            </Suspense>
          )}
          </div>
          {splitBlockTab && (
            <div className="orx-notes-split-secondary">
              {renderBlockTab(splitBlockTab)}
            </div>
          )}
          </div>
        </WorkspaceDomContext.Provider>
        {/* Portal host scoped INSIDE `.orx-notes-root[data-notes-surface]` so every popover/menu inherits Notes light/warm/dark surface colors */}
        <div ref={setNotesPortalEl} className="orx-notes-portal" />
      </div>
    </NotesHostContext.Provider>
  );
}