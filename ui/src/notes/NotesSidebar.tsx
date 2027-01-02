import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import {
  BookOpen,
  CopyPlus,
  FilePlus2,
  FolderOpen,
  FolderOutput,
  FolderPlus,
  PanelLeftClose,
  PanelLeftOpen,
  Pencil,
  Plus,
  Puzzle,
  RotateCcw,
  Search,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { EscapeScope } from "./host";
import { IconButton, Tooltip } from "./host";
import { openContextMenuFromKeyboard } from "./host";
import { WorkspaceDomContext } from "./host";
import { ToggleTriangle } from "./NoteCardFrame";
import { modShortcut, notesLabels } from "./labels";
import {
  hasNoteBlockContent,
  searchKnowledgeNotes,
  type KnowledgeNote,
  type NoteFolder,
} from "./notesStore";
import {
  ConfirmDeleteButton,
  hasOpenModalLayer,
  InlineRenameInput,
  placePopup,
  pushNoteNavHistory,
  stepNoteNavHistory,
  useModalLayer,
  type NoteNavHistory,
} from "./NotesUiPrimitives";

export const NOTE_DRAG_MIME = "application/x-openresearch-note-id";
const SIDEBAR_WIDTH_KEY = "openresearch-notes-sidebar-width";
const SIDEBAR_MIN_WIDTH = 156;
const SIDEBAR_MAX_WIDTH = 440;
const SIDEBAR_DEFAULT_WIDTH = 232;

/** Dispatch on `window` with `{ detail: { folderId } }` to reveal a folder in the sidebar. */
export const NOTES_REVEAL_FOLDER_EVENT = "orx-notes:reveal-folder";

const NARROW_VIEWPORT_QUERY = "(max-width: 767px)";

export function isNarrowViewport(): boolean {
  try {
    if (typeof window === "undefined") return false;
    return window.matchMedia(NARROW_VIEWPORT_QUERY).matches;
  } catch {
    return false;
  }
}

export function useNarrowViewport(): boolean {
  const [narrow, setNarrow] = useState(isNarrowViewport);
  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
      return undefined;
    }
    const mq = window.matchMedia(NARROW_VIEWPORT_QUERY);
    const sync = () => setNarrow(mq.matches);
    sync();
    mq.addEventListener("change", sync);
    return () => mq.removeEventListener("change", sync);
  }, []);
  return narrow;
}

function loadSidebarWidth(): number {
  try {
    const n = Number(localStorage.getItem(SIDEBAR_WIDTH_KEY));
    if (Number.isFinite(n) && n >= SIDEBAR_MIN_WIDTH && n <= SIDEBAR_MAX_WIDTH) {
      return Math.round(n);
    }
  } catch {
    // ignore
  }
  return SIDEBAR_DEFAULT_WIDTH;
}

function persistSidebarWidth(width: number) {
  try {
    localStorage.setItem(SIDEBAR_WIDTH_KEY, String(width));
  } catch {
    // ignore
  }
}

function isEditableTarget(el: Element | null): boolean {
  if (!el) return false;
  const tag = el.tagName;
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    (el instanceof HTMLElement && el.isContentEditable)
  );
}

function escapeAttrValue(val: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(val);
  }
  return val.replace(/["\\]/g, "\\$&");
}

const IS_APPLE_PLATFORM =
  typeof navigator !== "undefined" &&
  /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || "");

/** Right-click menu portaled to WorkspaceDomContext that measures itself, flips on overflow, and supports arrow keys. */
function SidebarContextMenu({
  x,
  y,
  onClose,
  children,
}: {
  x: number;
  y: number;
  onClose: () => void;
  children: React.ReactNode;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  useModalLayer({ onClose, containerRef: menuRef });

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el || typeof window === "undefined") return;
    const rect = el.getBoundingClientRect();
    setPos(
      placePopup(
        { x, y },
        { width: rect.width || 176, height: rect.height || 180 },
        { width: window.innerWidth, height: window.innerHeight },
      ),
    );
  }, [x, y]);

  useEffect(() => {
    if (!pos) return;
    menuRef.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus({ preventScroll: true });
  }, [pos]);

  const target = portalContainer ?? (typeof document !== "undefined" ? document.body : null);
  if (!target) return null;

  return createPortal(
    <EscapeScope onEscape={onClose} enabled>
      <div
        className="fixed inset-0 z-210"
        onClick={onClose}
        onContextMenu={(event) => {
          event.preventDefault();
          onClose();
        }}
      />
      <div
        ref={menuRef}
        role="menu"
        tabIndex={-1}
        onKeyDown={(event) => {
          const items = Array.from(
            menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [],
          );
          if (items.length === 0) return;
          const idx =
            document.activeElement instanceof HTMLElement
              ? items.indexOf(document.activeElement)
              : -1;
          let next: HTMLElement | undefined;
          if (event.key === "ArrowDown") next = items[(idx + 1) % items.length];
          else if (event.key === "ArrowUp") next = items[(idx - 1 + items.length) % items.length];
          else if (event.key === "Home") next = items[0];
          else if (event.key === "End") next = items[items.length - 1];
          if (next) {
            event.preventDefault();
            next.focus();
          }
        }}
        style={{
          left: `${pos?.left ?? x}px`,
          top: `${pos?.top ?? y}px`,
          visibility: pos ? "visible" : "hidden",
        }}
        className="fixed z-210 w-44 rounded-lg border border-border bg-background p-1 text-xs text-text shadow-dropdown outline-none [&_[role=menuitem]:focus-visible]:bg-surface [&_[role=menuitem]]:outline-none"
      >
        {children}
      </div>
    </EscapeScope>,
    target,
  );
}

export interface NotesSidebarProps {
  notes: readonly KnowledgeNote[];
  trashedNotes?: readonly KnowledgeNote[];
  folders: readonly NoteFolder[];
  activeNoteId: string | null;
  railCollapsed: boolean;
  trashOpen?: boolean;
  onSetTrashOpen?: (open: boolean) => void;
  onSetRailCollapsed: (collapsed: boolean) => void;
  onSelectNote: (id: string, opts?: { blockId?: string }) => void;
  onNewNote: (folderId?: string | null, parentId?: string | null, title?: string) => void;
  onOpenCommandPalette?: () => void;
  onOpenExtensions?: () => void;
  onDuplicateNote: (id: string) => void;
  onDeleteNote: (id: string) => void;
  onRestoreNote?: (id: string) => void;
  onPurgeNote?: (id: string) => void;
  onEmptyTrash?: () => void;
  onRenameNote: (noteId: string, newTitle: string) => void;
  onToggleNotePinned: (noteId: string) => void;
  onMoveNote: (noteId: string, folderId: string | null, parentId: string | null) => void;
  onNewFolder: () => string;
  onRenameFolder: (folderId: string, newName: string) => void;
  onToggleFolderCollapsed: (folderId: string) => void;
  onDeleteFolder: (folderId: string) => void;
}

export const NotesSidebar = memo(({
  notes,
  trashedNotes = [],
  folders,
  activeNoteId,
  railCollapsed,
  trashOpen = false,
  onSetTrashOpen,
  onSetRailCollapsed,
  onSelectNote,
  onNewNote,
  onOpenCommandPalette,
  onOpenExtensions,
  onDuplicateNote,
  onDeleteNote,
  onRestoreNote,
  onPurgeNote,
  onEmptyTrash,
  onRenameNote,
  onToggleNotePinned,
  onMoveNote,
  onNewFolder,
  onRenameFolder,
  onToggleFolderCollapsed,
  onDeleteFolder,
}: NotesSidebarProps) => {
  const L = notesLabels();
  const cmdKLabel = useMemo(() => modShortcut("K"), []);

  const [sidebarWidth, setSidebarWidth] = useState<number>(() => loadSidebarWidth());
  const [query, setQuery] = useState("");
  const [searchFocused, setSearchFocused] = useState(false);
  const [tagFilter, setTagFilter] = useState<string | null>(null);
  const [expandedParents, setExpandedParents] = useState<Set<string>>(() => new Set());
  const [editingFolderId, setEditingFolderId] = useState<string | null>(null);
  const [editingNoteId, setEditingNoteId] = useState<string | null>(null);
  const [draggingNoteId, setDraggingNoteId] = useState<string | null>(null);
  const [dragOverTarget, setDragOverTarget] = useState<string | null>(null);
  const [armedDeleteKey, setArmedDeleteKey] = useState<string | null>(null);
  const [contextMenu, setContextMenu] = useState<{
    kind: "note" | "folder";
    id: string;
    x: number;
    y: number;
  } | null>(null);
  const [focusKey, setFocusKey] = useState<string | null>(null);

  const folderClickTimerRef = useRef<number | null>(null);
  const revealFolderTimerRef = useRef<number | null>(null);
  const searchBlurTimerRef = useRef<number | null>(null);
  const sidebarDragCleanupRef = useRef<(() => void) | null>(null);
  const treeRef = useRef<HTMLDivElement>(null);
  const asideRef = useRef<HTMLElement>(null);
  const notesRef = useRef(notes);
  notesRef.current = notes;
  const foldersRef = useRef(folders);
  foldersRef.current = folders;
  const navHistoryRef = useRef<NoteNavHistory>({ stack: [], index: -1 });
  const navTargetRef = useRef<string | null>(null);

  // Narrow viewport (<768px): the sidebar acts as an overlay drawer, collapsed by default.
  const narrow = useNarrowViewport();
  const drawerOpen = narrow && !railCollapsed;
  const onSetRailCollapsedRef = useRef(onSetRailCollapsed);
  onSetRailCollapsedRef.current = onSetRailCollapsed;
  useEffect(() => {
    if (narrow) onSetRailCollapsedRef.current(true);
  }, [narrow]);
  const closeDrawer = useCallback(() => onSetRailCollapsed(true), [onSetRailCollapsed]);
  useModalLayer({ onClose: closeDrawer, containerRef: asideRef, enabled: drawerOpen });

  const pickNote = useCallback(
    (id: string) => {
      const matchedBlockId = isFilteringRef.current ? matchedBlockByIdRef.current.get(id) : null;
      onSelectNote(id, matchedBlockId ? { blockId: matchedBlockId } : undefined);
      if (narrow) onSetRailCollapsed(true);
    },
    [narrow, onSelectNote, onSetRailCollapsed],
  );

  // Alt+← / Alt+→ note navigation history.
  useEffect(() => {
    if (!activeNoteId) return;
    if (navTargetRef.current === activeNoteId) {
      navTargetRef.current = null;
      return;
    }
    navTargetRef.current = null;
    navHistoryRef.current = pushNoteNavHistory(navHistoryRef.current, activeNoteId);
  }, [activeNoteId]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      if (IS_APPLE_PLATFORM && isEditableTarget(document.activeElement)) return;
      if (hasOpenModalLayer()) return;
      const ids = new Set(notesRef.current.map((n) => n.id));
      const step = stepNoteNavHistory(
        navHistoryRef.current,
        event.key === "ArrowLeft" ? -1 : 1,
        (id) => ids.has(id),
      );
      if (!step) return;
      event.preventDefault();
      navHistoryRef.current = step.history;
      navTargetRef.current = step.noteId;
      onSelectNote(step.noteId);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onSelectNote]);

  // Auto-reveal active note: expand ancestors / folder and scroll into view.
  const onToggleFolderCollapsedRef = useRef(onToggleFolderCollapsed);
  onToggleFolderCollapsedRef.current = onToggleFolderCollapsed;
  useEffect(() => {
    if (!activeNoteId || railCollapsed) return undefined;
    const byId = new Map(notesRef.current.map((n) => [n.id, n]));
    let cur = byId.get(activeNoteId);
    if (!cur) return undefined;
    const ancestors: string[] = [];
    const seen = new Set<string>([cur.id]);
    while (cur.parentId && !seen.has(cur.parentId)) {
      const parent = byId.get(cur.parentId);
      if (!parent) break;
      seen.add(cur.parentId);
      ancestors.push(cur.parentId);
      cur = parent;
    }
    if (ancestors.length > 0) {
      setExpandedParents((prev) => {
        if (ancestors.every((id) => prev.has(id))) return prev;
        const next = new Set(prev);
        for (const id of ancestors) next.add(id);
        return next;
      });
    }
    const rootFolderId = cur.folderId;
    const folder = rootFolderId
      ? foldersRef.current.find((f) => f.id === rootFolderId)
      : undefined;
    if (folder?.collapsed) onToggleFolderCollapsedRef.current(folder.id);
    const key = `note:${activeNoteId}`;
    setFocusKey(key);
    const timer = window.setTimeout(
      () => {
        const row = treeRef.current?.querySelector<HTMLElement>(
          `[data-tree-key="${escapeAttrValue(key)}"]`,
        );
        row?.scrollIntoView({ block: "nearest" });
      },
      ancestors.length > 0 || folder?.collapsed ? 220 : 30,
    );
    return () => window.clearTimeout(timer);
  }, [activeNoteId, railCollapsed]);

  // Breadcrumb folder click -> reveal folder in the sidebar.
  useEffect(() => {
    const onReveal = (event: Event) => {
      const detail: unknown = event instanceof CustomEvent ? event.detail : null;
      const folderId =
        typeof detail === "object" &&
        detail !== null &&
        "folderId" in detail &&
        typeof detail.folderId === "string"
          ? detail.folderId
          : undefined;
      if (!folderId) return;
      onSetRailCollapsed(false);
      const folder = foldersRef.current.find((f) => f.id === folderId);
      if (folder?.collapsed) onToggleFolderCollapsed(folder.id);
      const key = `folder:${folderId}`;
      setFocusKey(key);
      if (revealFolderTimerRef.current !== null) {
        window.clearTimeout(revealFolderTimerRef.current);
      }
      revealFolderTimerRef.current = window.setTimeout(() => {
        revealFolderTimerRef.current = null;
        const row = treeRef.current?.querySelector<HTMLElement>(
          `[data-tree-key="${escapeAttrValue(key)}"]`,
        );
        row?.scrollIntoView({ block: "nearest" });
        row?.focus({ preventScroll: true });
      }, 80);
    };
    window.addEventListener(NOTES_REVEAL_FOLDER_EVENT, onReveal);
    return () => {
      window.removeEventListener(NOTES_REVEAL_FOLDER_EVENT, onReveal);
      if (revealFolderTimerRef.current !== null) {
        window.clearTimeout(revealFolderTimerRef.current);
        revealFolderTimerRef.current = null;
      }
    };
  }, [onSetRailCollapsed, onToggleFolderCollapsed]);

  // Roving tabindex fallback: guarantee at least one treeitem is Tab-reachable.
  useEffect(() => {
    const tree = treeRef.current;
    if (!tree || tree.querySelector('[role="treeitem"][tabindex="0"]')) return;
    const first = tree.querySelector<HTMLElement>('[role="treeitem"]');
    if (first && !first.closest("[inert]")) first.tabIndex = 0;
  });

  useEffect(() => {
    return () => {
      if (folderClickTimerRef.current !== null) {
        window.clearTimeout(folderClickTimerRef.current);
      }
      if (revealFolderTimerRef.current !== null) {
        window.clearTimeout(revealFolderTimerRef.current);
      }
      if (searchBlurTimerRef.current !== null) {
        window.clearTimeout(searchBlurTimerRef.current);
      }
      sidebarDragCleanupRef.current?.();
      sidebarDragCleanupRef.current = null;
    };
  }, []);

  const startRenameNote = useCallback((target: KnowledgeNote) => {
    setContextMenu(null);
    setEditingFolderId(null);
    setEditingNoteId(target.id);
  }, []);

  const startRenameFolder = useCallback((folder: NoteFolder) => {
    setContextMenu(null);
    setEditingNoteId(null);
    setEditingFolderId(folder.id);
  }, []);

  const commitRenameNote = useCallback(
    (noteId: string, draftValue: string) => {
      setEditingNoteId((cur) => (cur === noteId ? null : cur));
      const trimmed = draftValue.trim();
      if (trimmed) onRenameNote(noteId, trimmed);
    },
    [onRenameNote],
  );

  const commitRenameFolder = useCallback(
    (folderId: string, draftValue: string) => {
      setEditingFolderId((cur) => (cur === folderId ? null : cur));
      const trimmed = draftValue.trim();
      if (trimmed) onRenameFolder(folderId, trimmed);
    },
    [onRenameFolder],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (!hasOpenModalLayer()) setArmedDeleteKey(null);
        return;
      }
      if (
        event.key === "F2" &&
        !railCollapsed &&
        activeNoteId &&
        !editingNoteId &&
        !editingFolderId &&
        !hasOpenModalLayer()
      ) {
        if (isEditableTarget(document.activeElement)) return;
        const target = notes.find((n) => n.id === activeNoteId);
        if (target) {
          event.preventDefault();
          startRenameNote(target);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [activeNoteId, editingFolderId, editingNoteId, notes, railCollapsed, startRenameNote]);

  const handleCreateSubpage = useCallback(
    (folderId: string | null, parentId: string | null) => {
      onNewNote(folderId, parentId);
      if (parentId) {
        setExpandedParents((prev) => new Set(prev).add(parentId));
      }
    },
    [onNewNote],
  );

  const handleCreateFolder = useCallback(() => {
    const createdId = onNewFolder();
    if (createdId) {
      setContextMenu(null);
      setEditingNoteId(null);
      setEditingFolderId(createdId);
    }
  }, [onNewFolder]);

  // O(N) pre-indexed lookup maps/sets
  const { notesById, noteIdSet, hasChildrenSet, nonEmptyFolderSet, allTags } = useMemo(() => {
    const byId = new Map<string, KnowledgeNote>();
    const nSet = new Set<string>();
    const pSet = new Set<string>();
    const fSet = new Set<string>();
    const tSet = new Set<string>();
    for (const n of notes) {
      byId.set(n.id, n);
      nSet.add(n.id);
      if (n.parentId) pSet.add(n.parentId);
      if (n.folderId) fSet.add(n.folderId);
      for (const t of n.tags ?? []) tSet.add(t);
    }
    return {
      notesById: byId,
      noteIdSet: nSet,
      hasChildrenSet: pSet,
      nonEmptyFolderSet: fSet,
      allTags: Array.from(tSet).sort(),
    };
  }, [notes]);

  const canDropNoteUnder = useCallback(
    (draggedId: string | null, candidateParentId: string): boolean => {
      if (!draggedId || draggedId === candidateParentId) return false;
      const seen = new Set<string>([draggedId]);
      let cur = notesById.get(candidateParentId);
      while (cur) {
        if (seen.has(cur.id)) return false;
        seen.add(cur.id);
        cur = cur.parentId ? notesById.get(cur.parentId) : undefined;
      }
      return true;
    },
    [notesById],
  );

  const folderIdSet = useMemo(() => new Set(folders.map((f) => f.id)), [folders]);
  const searchResults = useMemo(
    () => searchKnowledgeNotes(notes, query, tagFilter),
    [notes, query, tagFilter],
  );

  const isFiltering = Boolean(query.trim() || tagFilter);
  const filteredNotes = useMemo(() => searchResults.map((r) => r.note), [searchResults]);
  const snippetById = useMemo(
    () => new Map(searchResults.map((r) => [r.note.id, r.snippet])),
    [searchResults],
  );
  const matchedBlockById = useMemo(
    () => new Map(searchResults.map((r) => [r.note.id, r.matchedBlockId ?? null])),
    [searchResults],
  );
  const matchedBlockByIdRef = useRef(matchedBlockById);
  matchedBlockByIdRef.current = matchedBlockById;
  const isFilteringRef = useRef(isFiltering);
  isFilteringRef.current = isFiltering;

  const { pinnedNotes, childrenByParent, membersByFolder, topLevelUngroupedNotes } = useMemo(() => {
    const pinned: KnowledgeNote[] = [];
    const byParent = new Map<string, KnowledgeNote[]>();
    const byFolder = new Map<string, KnowledgeNote[]>();
    const ungrouped: KnowledgeNote[] = [];

    for (const n of filteredNotes) {
      if (n.pinned) pinned.push(n);
      const validParent = Boolean(n.parentId && noteIdSet.has(n.parentId));
      const validFolder = Boolean(n.folderId && folderIdSet.has(n.folderId));
      if (validParent && n.parentId) {
        const list = byParent.get(n.parentId) ?? [];
        list.push(n);
        byParent.set(n.parentId, list);
      } else if (validFolder && n.folderId) {
        const list = byFolder.get(n.folderId) ?? [];
        list.push(n);
        byFolder.set(n.folderId, list);
      } else if (!n.pinned) {
        ungrouped.push(n);
      }
    }

    return {
      pinnedNotes: pinned,
      childrenByParent: byParent,
      membersByFolder: byFolder,
      topLevelUngroupedNotes: ungrouped,
    };
  }, [filteredNotes, folderIdSet, noteIdSet]);

  const draggingCanMoveToRoot = useMemo(() => {
    if (!draggingNoteId) return false;
    const dragged = notesById.get(draggingNoteId);
    return Boolean(dragged && (dragged.folderId || dragged.parentId));
  }, [draggingNoteId, notesById]);

  const toggleNoteExpanded = useCallback((noteId: string) => {
    setExpandedParents((prev) => {
      const next = new Set(prev);
      if (next.has(noteId)) next.delete(noteId);
      else next.add(noteId);
      return next;
    });
  }, []);

  const handleTreeKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const { target } = event;
    if (!(target instanceof HTMLElement)) return;
    if (target.getAttribute("role") !== "treeitem") return;
    if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
      openContextMenuFromKeyboard(event);
      return;
    }
    const tree = treeRef.current;
    if (!tree) return;
    const items = Array.from(tree.querySelectorAll<HTMLElement>('[role="treeitem"]')).filter(
      (el) => !el.closest("[inert]"),
    );
    const idx = items.indexOf(target);
    if (idx === -1) return;
    const { kind, id = "" } = target.dataset;
    const expandedAttr = target.getAttribute("aria-expanded");
    const level = Number(target.getAttribute("aria-level") || 1);
    const focusAt = (el: HTMLElement | undefined) => {
      if (!el) return;
      setFocusKey(el.dataset.treeKey ?? null);
      el.focus();
      el.scrollIntoView({ block: "nearest" });
    };
    const toggle = () => {
      if (kind === "folder") onToggleFolderCollapsed(id);
      else toggleNoteExpanded(id);
    };
    switch (event.key) {
      case "ArrowDown":
        focusAt(items[idx + 1]);
        break;
      case "ArrowUp":
        focusAt(items[idx - 1]);
        break;
      case "Home":
        focusAt(items[0]);
        break;
      case "End":
        focusAt(items[items.length - 1]);
        break;
      case "ArrowRight":
        if (expandedAttr === "false") toggle();
        else if (expandedAttr === "true" && idx + 1 < items.length) {
          const next = items[idx + 1];
          if (Number(next.getAttribute("aria-level") || 1) > level) focusAt(next);
        }
        break;
      case "ArrowLeft":
        if (expandedAttr === "true") toggle();
        else {
          for (let i = idx - 1; i >= 0; i -= 1) {
            if (Number(items[i].getAttribute("aria-level") || 1) < level) {
              focusAt(items[i]);
              break;
            }
          }
        }
        break;
      case "Enter":
      case " ":
        if (kind === "note") pickNote(id);
        else toggle();
        break;
      default:
        return;
    }
    event.preventDefault();
  };

  const renderNoteTree = (
    note: KnowledgeNote,
    depth = 0,
    showChildren = true,
    baseLevel = 1,
    section: "note" | "pin" = "note",
  ) => {
    const isActive = note.id === activeNoteId;
    const isEditing = editingNoteId === note.id;
    const deleteKey = `note:${note.id}`;
    const isConfirmingDelete = armedDeleteKey === deleteKey;
    const kids = showChildren ? (childrenByParent.get(note.id) ?? []) : [];
    const hasKids = kids.length > 0;
    const expanded = expandedParents.has(note.id) || isFiltering;
    const snippet = snippetById.get(note.id);
    const hasContent = Boolean(note.hasContent) || hasNoteBlockContent(note.blocks) || hasChildrenSet.has(note.id);
    const treeKey = `${section}:${note.id}`;
    const rowFocusKey = focusKey ?? (activeNoteId ? `note:${activeNoteId}` : null);
    const level = baseLevel + depth;
    const noteDragTargetKey = `note:${note.id}`;
    const isNoteDropTarget = dragOverTarget === noteDragTargetKey;
    const displayTitle = note.title.trim() || L.untitled;

    return (
      <div key={`${note.id}:${depth}:${showChildren ? "t" : "p"}:${section}`} role="none">
        <div
          role="treeitem"
          aria-level={level}
          aria-selected={isActive}
          aria-expanded={hasKids ? expanded : undefined}
          aria-label={displayTitle}
          tabIndex={treeKey === rowFocusKey ? 0 : -1}
          data-tree-key={treeKey}
          data-kind="note"
          data-id={note.id}
          draggable={!isEditing}
          onDragStart={(event) => {
            if (isEditing) {
              event.preventDefault();
              return;
            }
            event.dataTransfer.setData(NOTE_DRAG_MIME, note.id);
            event.dataTransfer.effectAllowed = "move";
            setDraggingNoteId(note.id);
          }}
          onDragEnd={() => {
            setDraggingNoteId(null);
            setDragOverTarget(null);
          }}
          onDragOver={(event) => {
            if (
              event.dataTransfer.types.includes(NOTE_DRAG_MIME) &&
              canDropNoteUnder(draggingNoteId, note.id)
            ) {
              event.preventDefault();
              event.stopPropagation();
              event.dataTransfer.dropEffect = "move";
              if (dragOverTarget !== noteDragTargetKey) setDragOverTarget(noteDragTargetKey);
            }
          }}
          onDragLeave={(event) => {
            if (
              dragOverTarget === noteDragTargetKey &&
              !(event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget))
            ) {
              setDragOverTarget(null);
            }
          }}
          onDrop={(event) => {
            const droppedId = event.dataTransfer.getData(NOTE_DRAG_MIME);
            if (droppedId && canDropNoteUnder(droppedId, note.id)) {
              event.preventDefault();
              event.stopPropagation();
              setDragOverTarget(null);
              setDraggingNoteId(null);
              onMoveNote(droppedId, note.folderId, note.id);
              setExpandedParents((prev) => new Set(prev).add(note.id));
            }
          }}
          onFocus={(event) => {
            if (event.target === event.currentTarget && focusKey !== treeKey) setFocusKey(treeKey);
          }}
          onClick={() => {
            if (!isEditing) pickNote(note.id);
          }}
          onContextMenu={(event) => {
            event.preventDefault();
            event.stopPropagation();
            setContextMenu({ kind: "note", id: note.id, x: event.clientX, y: event.clientY });
          }}
          style={depth > 0 ? { paddingInlineStart: `${depth * 14 + 8}px` } : undefined}
          className={`group/note-row relative flex min-h-7 cursor-pointer flex-col justify-center rounded-md px-2 py-0.5 text-menu motion-safe:transition-colors motion-safe:duration-120 outline-none select-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:-outline-offset-2 ${
            isNoteDropTarget
              ? "bg-accent-blue-subtle/60 text-text ring-1 ring-accent-blue-border"
              : isActive
                ? "bg-hover-subtle font-medium text-text"
                : "text-subtext hover:bg-hover-muted hover:text-text"
          }`}
        >
          <div className="flex items-center gap-1">
            {hasKids && (
              <button
                type="button"
                tabIndex={-1}
                aria-label={expanded ? L.collapseSubpages : L.expandSubpages}
                aria-expanded={expanded}
                onClick={(e) => {
                  e.stopPropagation();
                  toggleNoteExpanded(note.id);
                }}
                className="flex h-4 w-4 shrink-0 items-center justify-center rounded text-muted hover:text-text"
              >
                <ToggleTriangle expanded={expanded} />
              </button>
            )}
            {isEditing ? (
              <InlineRenameInput
                initialValue={note.title}
                ariaLabel={L.editNoteTitle}
                onCommit={(val) => commitRenameNote(note.id, val)}
                onCancel={() => setEditingNoteId(null)}
              />
            ) : (
              <>
                <span
                  onDoubleClick={(event) => {
                    event.stopPropagation();
                    startRenameNote(note);
                  }}
                  title={displayTitle}
                  className="min-w-0 flex-1 truncate"
                >
                  {displayTitle}
                </span>
                <div
                  className={`orx-sidebar-row-actions absolute end-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5 rounded bg-surface/95 ps-1 motion-safe:transition-opacity motion-safe:duration-120 ${
                    isConfirmingDelete
                      ? "opacity-100"
                      : "pointer-events-none opacity-0 group-hover/note-row:pointer-events-auto group-hover/note-row:opacity-100 group-focus-within/note-row:pointer-events-auto group-focus-within/note-row:opacity-100"
                  }`}
                >
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-label={L.renameNote}
                    title={L.renameNoteHint}
                    onClick={(event) => {
                      event.stopPropagation();
                      startRenameNote(note);
                    }}
                    className="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted hover:bg-hover-strong hover:text-text"
                  >
                    <Pencil size={10} />
                  </button>
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-label={L.newSubpage}
                    title={L.newSubpage}
                    onClick={(event) => {
                      event.stopPropagation();
                      handleCreateSubpage(note.folderId, note.id);
                    }}
                    className="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted hover:bg-hover-strong hover:text-text"
                  >
                    <Plus size={11} />
                  </button>
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-label={note.pinned ? L.unstar : L.starPin}
                    title={note.pinned ? L.unstar : L.starPin}
                    onClick={(event) => {
                      event.stopPropagation();
                      onToggleNotePinned(note.id);
                    }}
                    className="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted hover:bg-hover-strong hover:text-text"
                  >
                    <Star
                      size={10}
                      className={note.pinned ? "fill-accent-amber text-accent-amber" : undefined}
                    />
                  </button>
                  <ConfirmDeleteButton
                    tabIndex={-1}
                    requireConfirm={hasContent}
                    ariaLabel={L.deleteNote}
                    confirmAriaLabel={L.confirmDeleteNote}
                    confirmLabel={L.confirm}
                    title={L.deleteNote}
                    iconSize={11}
                    buttonClassName="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted hover:bg-hover-strong hover:text-text"
                    onArmChange={(armed) =>
                      setArmedDeleteKey((cur) =>
                        armed ? deleteKey : cur === deleteKey ? null : cur,
                      )
                    }
                    onDelete={() => onDeleteNote(note.id)}
                  />
                </div>
              </>
            )}
          </div>
          {isFiltering && snippet && !isEditing && (
            <span className="mt-0.5 truncate text-2xs text-muted">{snippet}</span>
          )}
        </div>
        {hasKids && (
          <div
            className="orx-folio-collapse"
            data-open={expanded ? "true" : "false"}
            inert={!expanded}
          >
            <div className="orx-folio-collapse-inner">
              <div role="group" className="mt-0.5 flex flex-col gap-0.5 ps-3.5">
                {kids.map((child) => renderNoteTree(child, depth + 1, true, baseLevel, section))}
              </div>
            </div>
          </div>
        )}
      </div>
    );
  };

  return (
    <>
      {drawerOpen && (
        <div
          aria-hidden="true"
          onClick={closeDrawer}
          className="fixed inset-0 z-190 bg-modal-backdrop motion-safe:transition-opacity"
        />
      )}

      {railCollapsed ? (
        <div className="flex w-10 shrink-0 flex-col items-center gap-1 border-e border-border-variant/70 bg-surface/30 py-2">
          <Tooltip interactive side="end" content={L.appNotes}>
            <IconButton
              size="small"
              aria-label={L.appNotes}
              onClick={() => onSetRailCollapsed(false)}
            >
              <PanelLeftOpen size={15} />
            </IconButton>
          </Tooltip>
          <Tooltip interactive side="end" content={L.newNote}>
            <IconButton
              size="small"
              aria-label={L.newNote}
              onClick={() => onNewNote(null)}
            >
              <Plus size={15} />
            </IconButton>
          </Tooltip>
        </div>
      ) : (
        <aside
          ref={asideRef}
          aria-label={L.appNotes}
          role={drawerOpen ? "dialog" : undefined}
          aria-modal={drawerOpen ? "true" : undefined}
          style={{ width: `${sidebarWidth}px` }}
          className={
            drawerOpen
              ? "fixed inset-y-0 start-0 z-195 flex max-w-[calc(100vw-3rem)] flex-col border-e border-border bg-background shadow-modal select-none"
              : "relative flex shrink-0 flex-col border-e border-border-variant/70 bg-surface/25 select-none"
          }
        >
          {/* Draggable Sidebar Width Resizer (desktop / wide viewport) */}
          {!narrow && (
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label={L.resizeSidebar}
              tabIndex={0}
              aria-valuemin={SIDEBAR_MIN_WIDTH}
              aria-valuemax={SIDEBAR_MAX_WIDTH}
              aria-valuenow={sidebarWidth}
              onKeyDown={(event) => {
                if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)
                  || event.altKey || event.ctrlKey || event.metaKey) return;
                event.preventDefault();
                event.stopPropagation();
                const rtl = getComputedStyle(event.currentTarget).direction === "rtl";
                const delta = ((event.key === "ArrowRight") !== rtl ? 1 : -1) * 16;
                const next = event.key === "Home" ? SIDEBAR_MIN_WIDTH : event.key === "End"
                  ? SIDEBAR_MAX_WIDTH : Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, sidebarWidth + delta));
                setSidebarWidth(next);
                persistSidebarWidth(next);
              }}
              title={L.resizeSidebarHint}
              onDoubleClick={() => {
                setSidebarWidth(SIDEBAR_DEFAULT_WIDTH);
                persistSidebarWidth(SIDEBAR_DEFAULT_WIDTH);
              }}
              onPointerDown={(event) => {
                event.preventDefault();
                sidebarDragCleanupRef.current?.();
                const startX = event.clientX;
                const startW = sidebarWidth;
                const rtl =
                  typeof window !== "undefined" &&
                  window.getComputedStyle(event.currentTarget).direction === "rtl";
                let latest = startW;
                const onMove = (ev: PointerEvent) => {
                  const delta = rtl ? startX - ev.clientX : ev.clientX - startX;
                  const raw = startW + delta;
                  if (raw < 108) {
                    onSetRailCollapsed(true);
                    return;
                  }
                  latest = Math.round(
                    Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, raw)),
                  );
                  setSidebarWidth(latest);
                };
                const cleanup = () => {
                  window.removeEventListener("pointermove", onMove);
                  window.removeEventListener("pointerup", onUp);
                  window.removeEventListener("pointercancel", onUp);
                  if (sidebarDragCleanupRef.current === cleanup) {
                    sidebarDragCleanupRef.current = null;
                  }
                };
                const onUp = () => {
                  cleanup();
                  persistSidebarWidth(latest);
                };
                sidebarDragCleanupRef.current = cleanup;
                window.addEventListener("pointermove", onMove);
                window.addEventListener("pointerup", onUp);
                window.addEventListener("pointercancel", onUp);
              }}
              className="absolute inset-y-0 -end-1 z-20 w-2 cursor-col-resize focus-visible:outline-2 focus-visible:outline-focus motion-safe:transition-colors hover:bg-resizer-hover active:bg-border-strong"
            />
          )}

          <div className="flex h-9 shrink-0 items-center justify-between gap-1 px-2.5">
            <div className="flex min-w-0 items-center gap-1.5">
              <BookOpen size={13} className="shrink-0 text-subtext" />
              <span className="truncate text-xs font-semibold tracking-tight text-text">
                {L.appNotes}
              </span>
              <span className="font-mono text-2xs text-muted">{notes.length}</span>
            </div>
            <div className="flex items-center gap-0.5 text-subtext">
              <Tooltip interactive content={L.newFolder}>
                <IconButton
                  size="small"
                  aria-label={L.newFolder}
                  onClick={handleCreateFolder}
                >
                  <FolderPlus size={13} />
                </IconButton>
              </Tooltip>
              {onOpenExtensions && (
                <Tooltip interactive content={L.pluginCenter}>
                  <IconButton
                    size="small"
                    aria-label={L.pluginCenter}
                    onClick={onOpenExtensions}
                  >
                    <Puzzle size={13} />
                  </IconButton>
                </Tooltip>
              )}
              <Tooltip interactive content={L.newNote}>
                <IconButton
                  size="small"
                  aria-label={L.newNote}
                  onClick={() => onNewNote(null)}
                >
                  <Plus size={14} />
                </IconButton>
              </Tooltip>
              <Tooltip interactive content={L.collapseSidebar}>
                <IconButton
                  size="small"
                  aria-label={L.collapseSidebar}
                  onClick={() => onSetRailCollapsed(true)}
                >
                  <PanelLeftClose size={13} />
                </IconButton>
              </Tooltip>
            </div>
          </div>

          <div className="border-b border-border-variant/50 px-2.5 pb-2.5">
            <div className="flex h-7.5 items-center gap-1.5 rounded-lg border border-border-variant/80 bg-surface/40 px-2.5 motion-safe:transition-colors focus-within:border-border focus-within:bg-background">
              <Search size={12} className="shrink-0 text-muted/80" />
              <input
                spellCheck={false}
                value={query}
                onFocus={() => {
                  if (searchBlurTimerRef.current !== null) {
                    window.clearTimeout(searchBlurTimerRef.current);
                    searchBlurTimerRef.current = null;
                  }
                  setSearchFocused(true);
                }}
                onBlur={() => {
                  searchBlurTimerRef.current = window.setTimeout(() => {
                    searchBlurTimerRef.current = null;
                    setSearchFocused(false);
                  }, 160);
                }}
                onChange={(event) => setQuery(event.target.value)}
                placeholder={L.searchNotesPlaceholder}
                aria-label={L.searchNotes}
                className="orx-ghost-input min-w-0 flex-1 text-xs text-text placeholder:text-muted/70"
              />
              {query ? (
                <button
                  type="button"
                  onClick={() => setQuery("")}
                  className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  aria-label={L.clearSearch}
                >
                  <X size={11} />
                </button>
              ) : (
                onOpenCommandPalette && (
                  <button
                    type="button"
                    onClick={onOpenCommandPalette}
                    aria-label={`${L.openCommandPaletteHint} (${cmdKLabel})`}
                    title={`${L.openCommandPaletteHint} (${cmdKLabel})`}
                    className="shrink-0 cursor-pointer rounded border border-border-variant/80 px-1 py-0.2 font-mono text-2xs text-muted motion-safe:transition-colors hover:border-border hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  >
                    {cmdKLabel}
                  </button>
                )
              )}
            </div>

            {allTags.length > 0 &&
              (searchFocused || Boolean(query.trim()) || Boolean(tagFilter)) && (
                <div className="mt-2 flex flex-wrap items-center gap-1">
                  {allTags.map((tag) => {
                    const active = tagFilter === tag;
                    return (
                      <button
                        key={tag}
                        type="button"
                        aria-pressed={active}
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={() => setTagFilter(active ? null : tag)}
                        className={`inline-flex h-[19px] cursor-pointer items-center gap-1 rounded-full border px-2 text-2xs motion-safe:transition-colors focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus ${
                          active
                            ? "border-text bg-text font-medium text-background"
                            : "border-border-variant/80 bg-surface/45 text-subtext hover:border-border hover:bg-surface hover:text-text"
                        }`}
                      >
                        <span
                          className={`h-1 w-1 rounded-full ${
                            active ? "bg-background/80" : "bg-subtext/55"
                          }`}
                        />
                        <span>{tag}</span>
                      </button>
                    );
                  })}
                </div>
              )}
          </div>

          <div
            ref={treeRef}
            role="tree"
            aria-label={L.notesTreeAria}
            onKeyDown={handleTreeKeyDown}
            className="flex flex-1 flex-col gap-1 overflow-y-auto px-2 pt-2 pb-3 [scrollbar-width:thin]"
          >
            {/* Pinned / Favorites section */}
            {pinnedNotes.length > 0 && (
              <div role="none" className="mb-1 border-b border-border-variant/50 pb-2">
                <div className="flex items-center gap-1.5 px-2 py-1 text-2xs font-medium tracking-wider text-muted uppercase">
                  <Star size={10} className="shrink-0 text-accent-amber" />
                  <span>{L.pinnedSection}</span>
                </div>
                <div role="group" className="flex flex-col gap-0.5">
                  {pinnedNotes.map((n) => renderNoteTree(n, 0, true, 1, "pin"))}
                </div>
              </div>
            )}

            {/* Folders */}
            {folders.map((folder) => {
              const members = membersByFolder.get(folder.id) ?? [];
              const isEditing = editingFolderId === folder.id;
              const deleteKey = `folder:${folder.id}`;
              const isConfirmingDelete = armedDeleteKey === deleteKey;
              const isDragTarget = dragOverTarget === folder.id;
              const expanded = !folder.collapsed || isFiltering;
              const hasMembers = nonEmptyFolderSet.has(folder.id);
              const folderTreeKey = `folder:${folder.id}`;
              const rowFocusKey = focusKey ?? (activeNoteId ? `note:${activeNoteId}` : null);
              const folderDisplayName = folder.name || L.untitledFolder;

              return (
                <div
                  key={folder.id}
                  role="none"
                  onDragOver={(event) => {
                    if (event.dataTransfer.types.includes(NOTE_DRAG_MIME)) {
                      event.preventDefault();
                      event.dataTransfer.dropEffect = "move";
                      if (dragOverTarget !== folder.id) setDragOverTarget(folder.id);
                    }
                  }}
                  onDragLeave={(event) => {
                    if (
                      dragOverTarget === folder.id &&
                      !(event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget))
                    ) {
                      setDragOverTarget(null);
                    }
                  }}
                  onDrop={(event) => {
                    setDragOverTarget(null);
                    setDraggingNoteId(null);
                    const noteId = event.dataTransfer.getData(NOTE_DRAG_MIME);
                    if (noteId) {
                      event.preventDefault();
                      onMoveNote(noteId, folder.id, null);
                    }
                  }}
                  className={`rounded-md motion-safe:transition-colors ${
                    isDragTarget ? "bg-accent-blue-subtle/50 ring-1 ring-accent-blue-border" : ""
                  }`}
                >
                  <div
                    role="treeitem"
                    aria-level={1}
                    aria-expanded={expanded}
                    aria-label={folderDisplayName}
                    tabIndex={folderTreeKey === rowFocusKey ? 0 : -1}
                    data-tree-key={folderTreeKey}
                    data-kind="folder"
                    data-id={folder.id}
                    onFocus={(event) => {
                      if (event.target === event.currentTarget && focusKey !== folderTreeKey) {
                        setFocusKey(folderTreeKey);
                      }
                    }}
                    onContextMenu={(event) => {
                      event.preventDefault();
                      event.stopPropagation();
                      setContextMenu({
                        kind: "folder",
                        id: folder.id,
                        x: event.clientX,
                        y: event.clientY,
                      });
                    }}
                    className="group/nfolder relative flex h-7 items-center justify-between gap-1 rounded-md px-1.5 outline-none hover:bg-hover-muted focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:-outline-offset-2"
                  >
                    {isEditing ? (
                      <InlineRenameInput
                        initialValue={folder.name}
                        ariaLabel={L.editFolderName}
                        className="h-6 min-w-0 flex-1 rounded border border-border bg-background px-2 text-xs font-medium text-text outline-none select-text"
                        onCommit={(val) => commitRenameFolder(folder.id, val)}
                        onCancel={() => setEditingFolderId(null)}
                      />
                    ) : (
                      <>
                        <div className="flex min-w-0 flex-1 items-center gap-1">
                          <button
                            type="button"
                            tabIndex={-1}
                            aria-label={expanded ? L.collapseFolder : L.expandFolder}
                            onClick={(event) => {
                              event.stopPropagation();
                              onToggleFolderCollapsed(folder.id);
                            }}
                            className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:text-text"
                          >
                            <ToggleTriangle expanded={expanded} />
                          </button>
                          <button
                            type="button"
                            tabIndex={-1}
                            onClick={() => {
                              if (folderClickTimerRef.current !== null) {
                                window.clearTimeout(folderClickTimerRef.current);
                              }
                              folderClickTimerRef.current = window.setTimeout(() => {
                                folderClickTimerRef.current = null;
                                onToggleFolderCollapsed(folder.id);
                              }, 180);
                            }}
                            onDoubleClick={(event) => {
                              event.stopPropagation();
                              if (folderClickTimerRef.current !== null) {
                                window.clearTimeout(folderClickTimerRef.current);
                                folderClickTimerRef.current = null;
                              }
                              startRenameFolder(folder);
                            }}
                            title={`${folderDisplayName} · ${L.folderToggleRenameHint}`}
                            className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-start text-xs font-medium text-text"
                          >
                            <span className="truncate">{folderDisplayName}</span>
                            {members.length > 0 && (
                              <span className="font-mono text-2xs font-normal text-muted/65">
                                {members.length}
                              </span>
                            )}
                          </button>
                        </div>

                        <div
                          className={`orx-sidebar-row-actions absolute end-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5 rounded bg-surface/95 ps-1 motion-safe:transition-opacity motion-safe:duration-120 ${
                            isConfirmingDelete
                              ? "opacity-100"
                              : "pointer-events-none opacity-0 group-hover/nfolder:pointer-events-auto group-hover/nfolder:opacity-100 group-focus-within/nfolder:pointer-events-auto group-focus-within/nfolder:opacity-100"
                          }`}
                        >
                          <button
                            type="button"
                            tabIndex={-1}
                            aria-label={L.renameFolder}
                            title={L.renameFolder}
                            onClick={(event) => {
                              event.stopPropagation();
                              startRenameFolder(folder);
                            }}
                            className="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-subtext hover:bg-hover-strong hover:text-text"
                          >
                            <Pencil size={11} />
                          </button>
                          <button
                            type="button"
                            tabIndex={-1}
                            aria-label={L.newNote}
                            title={L.newNote}
                            onClick={(event) => {
                              event.stopPropagation();
                              onNewNote(folder.id);
                            }}
                            className="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-subtext hover:bg-hover-strong hover:text-text"
                          >
                            <Plus size={12} />
                          </button>
                          <ConfirmDeleteButton
                            tabIndex={-1}
                            requireConfirm={hasMembers}
                            ariaLabel={L.deleteFolder}
                            confirmAriaLabel={L.confirmDeleteFolder}
                            confirmLabel={L.confirm}
                            title={L.deleteFolder}
                            iconSize={11}
                            buttonClassName="flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-subtext hover:bg-hover-strong hover:text-text"
                            onArmChange={(armed) =>
                              setArmedDeleteKey((cur) =>
                                armed ? deleteKey : cur === deleteKey ? null : cur,
                              )
                            }
                            onDelete={() => onDeleteFolder(folder.id)}
                          />
                        </div>
                      </>
                    )}
                  </div>
                  {members.length > 0 && (
                    <div
                      className="orx-folio-collapse"
                      data-open={expanded ? "true" : "false"}
                      inert={!expanded}
                    >
                      <div className="orx-folio-collapse-inner">
                        <div role="group" className="mt-0.5 flex flex-col gap-0.5 ps-3.5">
                          {members.map((n) => renderNoteTree(n, 0, true, 2, "note"))}
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              );
            })}

            {/* Ungrouped & nested pages */}
            <div
              role="none"
              className={`flex flex-1 flex-col gap-0.5 rounded-md pt-0.5 motion-safe:transition-colors ${
                dragOverTarget === "ungrouped"
                  ? "bg-accent-blue-subtle/50 ring-1 ring-accent-blue-border"
                  : ""
              }`}
              onDragOver={(event) => {
                if (event.dataTransfer.types.includes(NOTE_DRAG_MIME)) {
                  event.preventDefault();
                  event.dataTransfer.dropEffect = "move";
                  if (dragOverTarget !== "ungrouped") setDragOverTarget("ungrouped");
                }
              }}
              onDragLeave={(event) => {
                if (
                  dragOverTarget === "ungrouped" &&
                  !(event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget))
                ) {
                  setDragOverTarget(null);
                }
              }}
              onDrop={(event) => {
                setDragOverTarget(null);
                setDraggingNoteId(null);
                const noteId = event.dataTransfer.getData(NOTE_DRAG_MIME);
                if (noteId) {
                  event.preventDefault();
                  onMoveNote(noteId, null, null);
                }
              }}
            >
              {draggingCanMoveToRoot && (
                <div
                  className={`mx-1 mb-1 flex items-center justify-center gap-1.5 rounded-md border border-dashed px-2 py-2 text-xs motion-safe:transition-colors ${
                    dragOverTarget === "ungrouped"
                      ? "border-accent-blue bg-accent-blue-subtle/70 text-text"
                      : "border-border text-subtext"
                  }`}
                >
                  <FolderOutput size={12} />
                  <span>{L.moveToRootDrop}</span>
                </div>
              )}
              {folders.length > 0 && topLevelUngroupedNotes.length > 0 && (
                <div className="mt-1.5 px-2 pb-1 text-2xs font-medium tracking-widest text-muted/80 uppercase">
                  {L.documentsSection}
                </div>
              )}
              {topLevelUngroupedNotes.map((n) => renderNoteTree(n, 0, true, 1, "note"))}
              {isFiltering && filteredNotes.length === 0 && (
                <div role="status" className="px-2 py-6 text-center text-xs text-muted">
                  {L.noMatchingNotes}
                </div>
              )}
              {!isFiltering && notes.length === 0 && folders.length === 0 && (
                <div className="flex flex-col items-center gap-2 px-3 py-8 text-center">
                  <p className="text-xs leading-relaxed text-muted">{L.emptyNotesHint}</p>
                  <button
                    type="button"
                    onClick={() => onNewNote(null)}
                    className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-border-variant bg-background px-2.5 text-xs font-medium text-text motion-safe:transition-colors hover:border-border hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  >
                    <Plus size={12} />
                    <span>{L.newNote}</span>
                  </button>
                </div>
              )}
            </div>
          </div>

          {/* Soft-Delete Trash Footer Drawer */}
          {onSetTrashOpen && (
            <div className="shrink-0 border-t border-border-variant/60 bg-background/80 px-2 py-1.5">
              <div className="flex items-center justify-between gap-1">
                <button
                  type="button"
                  aria-expanded={trashOpen}
                  onClick={() => onSetTrashOpen(!trashOpen)}
                  className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-1 text-xs text-subtext motion-safe:transition-colors hover:bg-surface hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                >
                  <Trash2 size={12} className="shrink-0 text-muted" />
                  <span className="truncate">{L.trash}</span>
                  {trashedNotes.length > 0 && (
                    <span className="rounded-full bg-surface px-1.5 py-0.2 font-mono text-2xs text-muted">
                      {trashedNotes.length}
                    </span>
                  )}
                </button>
                {trashOpen && trashedNotes.length > 0 && onEmptyTrash && (
                  <ConfirmDeleteButton
                    requireConfirm
                    label={L.emptyTrash}
                    confirmLabel={L.confirm}
                    ariaLabel={L.emptyTrash}
                    confirmAriaLabel={L.confirmEmptyTrash}
                    title={L.emptyTrash}
                    onDelete={onEmptyTrash}
                    buttonClassName="shrink-0 cursor-pointer rounded px-1.5 py-0.5 text-2xs text-ink-red motion-safe:transition-colors hover:bg-accent-red-subtle focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  />
                )}
              </div>

              {trashOpen && (
                <div className="mt-1.5 flex max-h-44 flex-col gap-1 overflow-y-auto [scrollbar-width:thin]">
                  {trashedNotes.length === 0 ? (
                    <div className="px-2 py-2.5 text-center text-2xs text-muted">
                      {L.trashEmpty}
                    </div>
                  ) : (
                    trashedNotes.map((tn) => {
                      const trashTitle = tn.title || L.untitled;
                      return (
                        <div
                          key={tn.id}
                          className="flex items-center gap-1 rounded-md border border-border-variant/60 bg-surface/35 px-2 py-1 text-xs"
                        >
                          <span className="min-w-0 flex-1 truncate text-subtext" title={trashTitle}>
                            {trashTitle}
                          </span>
                          {onRestoreNote && (
                            <button
                              type="button"
                              onClick={() => onRestoreNote(tn.id)}
                              title={L.restoreNote}
                              aria-label={L.restoreNote}
                              className="flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded text-subtext motion-safe:transition-colors hover:bg-background hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                            >
                              <RotateCcw size={11} />
                            </button>
                          )}
                          {onPurgeNote && (
                            <ConfirmDeleteButton
                              requireConfirm
                              icon={<X size={11} />}
                              confirmLabel={L.confirm}
                              ariaLabel={L.purgeNote}
                              confirmAriaLabel={`${L.purgeNote}：${trashTitle}`}
                              title={L.purgeNote}
                              onDelete={() => onPurgeNote(tn.id)}
                              buttonClassName="flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded text-muted motion-safe:transition-colors hover:bg-accent-red-subtle hover:text-ink-red focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                            />
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              )}
            </div>
          )}
        </aside>
      )}

      {/* Compact Sidebar Right-Click Context Menu */}
      {contextMenu &&
        (() => {
          const targetNote =
            contextMenu.kind === "note"
              ? (notes.find((n) => n.id === contextMenu.id) ?? null)
              : null;
          const targetFolder =
            contextMenu.kind === "folder"
              ? (folders.find((f) => f.id === contextMenu.id) ?? null)
              : null;
          if (!targetNote && !targetFolder) return null;
          return (
            <SidebarContextMenu
              x={contextMenu.x}
              y={contextMenu.y}
              onClose={() => setContextMenu(null)}
            >
              {targetNote && (
                <>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => startRenameNote(targetNote)}
                    className="flex h-7 w-full cursor-pointer items-center justify-between rounded-md px-2 hover:bg-surface"
                  >
                    <span className="flex items-center gap-2">
                      <Pencil size={12} className="text-subtext" />
                      {L.renameNote}
                    </span>
                    <span className="font-mono text-2xs text-muted">F2</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      handleCreateSubpage(targetNote.folderId, targetNote.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                  >
                    <FilePlus2 size={12} className="text-subtext" />
                    {L.newSubpage}
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      onDuplicateNote(targetNote.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                  >
                    <CopyPlus size={12} className="text-subtext" />
                    {L.duplicateNote}
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      onToggleNotePinned(targetNote.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                  >
                    <Star
                      size={12}
                      className={
                        targetNote.pinned
                          ? "fill-accent-amber text-accent-amber"
                          : "text-subtext"
                      }
                    />
                    {targetNote.pinned ? L.unstar : L.starPin}
                  </button>
                  {(targetNote.folderId || targetNote.parentId) && (
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setContextMenu(null);
                        onMoveNote(targetNote.id, null, null);
                      }}
                      className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                    >
                      <FolderOutput size={12} className="text-subtext" />
                      {L.moveToRoot}
                    </button>
                  )}
                  <div className="my-1 border-t border-border-variant/70" />
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      onDeleteNote(targetNote.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-ink-red hover:bg-danger-hover"
                  >
                    <Trash2 size={12} />
                    {L.deleteNote}
                  </button>
                </>
              )}
              {targetFolder && (
                <>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => startRenameFolder(targetFolder)}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                  >
                    <Pencil size={12} className="text-subtext" />
                    {L.renameFolder}
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      onNewNote(targetFolder.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                  >
                    <Plus size={12} className="text-subtext" />
                    {L.newNoteHere}
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      onToggleFolderCollapsed(targetFolder.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-surface"
                  >
                    <FolderOpen size={12} className="text-subtext" />
                    {targetFolder.collapsed ? L.expandFolder : L.collapseFolder}
                  </button>
                  <div className="my-1 border-t border-border-variant/70" />
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setContextMenu(null);
                      onDeleteFolder(targetFolder.id);
                    }}
                    className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-ink-red hover:bg-danger-hover"
                  >
                    <Trash2 size={12} />
                    {L.deleteFolder}
                  </button>
                </>
              )}
            </SidebarContextMenu>
          );
        })()}
    </>
  );
});
