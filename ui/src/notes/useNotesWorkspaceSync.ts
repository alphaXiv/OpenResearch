import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { showAlert } from "./host";
import { findBlockInTree, pruneBlockDefaults } from "./blockActionHelpers";
import { installNotesDebugTelemetry } from "./debugTelemetry";
import { notesLabels } from "./labels";
import { buildNotesIndex, type NotesIndex } from "./notesIndex";
import type { WidgetBlockPatch } from "./NotesContext";
import {
  createKnowledgeNote,
  createNoteFolder,
  deleteKnowledgeNote,
  deleteNoteFolder,
  duplicateKnowledgeNote,
  emptyNotesTrash,
  fetchRemoteKnowledgeNotes,
  loadActiveNoteId,
  loadKnowledgeNotes,
  loadNoteFolders,
  fetchSingleRemoteNote,
  flushScheduledNotesSave,
  getActiveNotes,
  getNoteAncestors,
  getTrashedNotes,
  NOTES_EXTERNAL_UPDATE_EVENT,
  rebasePendingNotes,
  renameNoteFolder,
  restoreKnowledgeNote,
  saveActiveNoteId,
  saveKnowledgeNotes,
  saveNoteFolders,
  scheduleSaveKnowledgeNotes,
  softDeleteKnowledgeNote,
  syncRemoteKnowledgeNotes,
  toggleNoteFolderCollapsed,
  toggleNotePinned,
  updateKnowledgeNote,
  type KnowledgeNote,
  type NoteBlockLike,
  type NoteFolder,
  type NotesExternalUpdateDetail,
  type NotesStateRevision,
} from "./notesStore";
import { loadPendingNoteEdits, restorePendingNoteEdits, storePendingNoteEdits } from "./pendingNoteEdits";

export interface NoteCanvasWriter {
  noteId: string;
  takePendingBlocks: () => NoteBlockLike[] | null;
  peekPendingBlocks?: () => NoteBlockLike[] | null;
  transformWidgetProps: (blockId: string, transform: (propsJson: string) => string) => void;
  patchWidget?: (blockId: string, patch: WidgetBlockPatch) => void;
}

function asText(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return Boolean(v && typeof v === "object" && !Array.isArray(v));
}

export function mergeStoredWidgetPropsPatch(
  rawPropsJson: unknown,
  propsPatch: Record<string, unknown>,
): { ok: true; propsJson: string } | { ok: false; error: string } {
  if (rawPropsJson !== undefined && rawPropsJson !== null && typeof rawPropsJson !== "string") {
    return { ok: false, error: "组件存储属性格式异常，已阻止部分覆盖写入" };
  }
  const raw = typeof rawPropsJson === "string" ? rawPropsJson.trim() : "";
  if (!raw) {
    return { ok: true, propsJson: JSON.stringify({ ...propsPatch }) };
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed)) {
      return { ok: false, error: "组件存储属性格式异常，已阻止部分覆盖写入" };
    }
    return { ok: true, propsJson: JSON.stringify({ ...parsed, ...propsPatch }) };
  } catch (err) {
    return {
      ok: false,
      error: `组件存储属性 JSON 解析失败，已阻止覆盖：${err instanceof Error ? err.message : String(err)}`,
    };
  }
}

function isNotesExternalUpdateDetail(v: unknown): v is NotesExternalUpdateDetail {
  return isRecord(v) && Array.isArray(v.notes) && Array.isArray(v.folders);
}

export function useNotesWorkspaceSync({
  initialParsedRef,
  ownerApi,
  notesRootRef,
  scrollPositionsRef,
  onActiveNoteChange,
  onTrashEmptied,
}: {
  initialParsedRef: { noteId: string; blockId?: string | null } | null;
  ownerApi: unknown;
  notesRootRef: React.RefObject<HTMLDivElement | null>;
  scrollPositionsRef: React.RefObject<Map<string, number>>;
  onActiveNoteChange?: (id: string | null) => void;
  onTrashEmptied?: () => void;
}) {
  const onTrashEmptiedRef = useRef(onTrashEmptied);
  onTrashEmptiedRef.current = onTrashEmptied;
  const [notes, setNotes] = useState<KnowledgeNote[]>(() => loadKnowledgeNotes());
  const [folders, setFolders] = useState<NoteFolder[]>(() => loadNoteFolders());
  const [remoteRevision, setRemoteRevision] = useState(0);
  const initialDeepLinkConsumedRef = useRef(false);
  const [activeNoteId, setActiveNoteId] = useState<string | null>(() => {
    if (initialParsedRef?.noteId && notes.some((n) => n.id === initialParsedRef.noteId)) {
      return initialParsedRef.noteId;
    }
    const stored = loadActiveNoteId();
    if (stored && notes.some((n) => n.id === stored && !n.deletedAt)) return stored;
    return getActiveNotes(notes)[0]?.id ?? null;
  });
  const [pendingJump, setPendingJump] = useState<{ noteId: string; blockId?: string; anchor?: string } | null>(() =>
    initialParsedRef?.blockId ? { noteId: initialParsedRef.noteId, blockId: initialParsedRef.blockId } : null,
  );
  const notesRootElRef = useRef(notesRootRef);
  notesRootElRef.current = notesRootRef;
  const scrollPosMapRef = useRef(scrollPositionsRef);
  scrollPosMapRef.current = scrollPositionsRef;
  const notesRef = useRef(notes);
  const foldersRef = useRef(folders);
  const activeNoteIdRef = useRef(activeNoteId);
  useEffect(() => installNotesDebugTelemetry(), []);
  const syncedNotesRef = useRef<readonly KnowledgeNote[]>(notes);
  const syncedFoldersRef = useRef(folders);
  const revisionRef = useRef<NotesStateRevision | undefined>(undefined);
  const lastNotesRequestRef = useRef(0);
  const syncRetryRef = useRef(350);
  const pendingPurgesRef = useRef(new Map<string, string | undefined>());
  const syncInFlightRef = useRef(false);
  const syncGenerationRef = useRef(0);
  const canvasWriterRef = useRef<NoteCanvasWriter | null>(null);
  const syncTimerRef = useRef<number | null>(null);
  const syncDeadlineRef = useRef<number>(0);
  const hydratedRef = useRef(false);
  const [pendingEdits] = useState(loadPendingNoteEdits);

  notesRef.current = notes;
  foldersRef.current = folders;
  activeNoteIdRef.current = activeNoteId;

  const recordPendingNoteChanges = useCallback(
    (current: readonly KnowledgeNote[], next: readonly KnowledgeNote[]) => {
      const previous = new Map(current.map((note) => [note.id, note]));
      for (const draft of next) {
        const before = previous.get(draft.id);
        if (!before) {
          pendingEdits.set(draft.id, { baseline: null, draft });
        } else if (before !== draft) {
          const existing = pendingEdits.get(draft.id);
          const baseline =
            existing !== undefined
              ? existing.baseline
              : syncedNotesRef.current.find((note) => note.id === draft.id) ?? (hydratedRef.current ? null : before);
          pendingEdits.set(draft.id, { baseline, draft });
        }
      }
    },
    [pendingEdits],
  );

  const flushPendingNoteEdits = useCallback(() => {
    if (hydratedRef.current) {
      for (const [id, edit] of pendingEdits) {
        const draft = notesRef.current.find((note) => note.id === id);
        if (draft) pendingEdits.set(id, { ...edit, draft });
        else pendingEdits.delete(id);
      }
    }
    storePendingNoteEdits(pendingEdits);
  }, [pendingEdits]);

  const flushDraftStorage = useCallback(() => {
    flushScheduledNotesSave();
    flushPendingNoteEdits();
  }, [flushPendingNoteEdits]);

  const scheduleServerSync = useCallback(function scheduleServerSync(delay = 350) {
    if (!hydratedRef.current) return;
    const now = Date.now();
    if (delay <= 350) {
      if (syncTimerRef.current === null || syncDeadlineRef.current === 0) {
        syncDeadlineRef.current = now + 2_500;
      }
    } else {
      syncDeadlineRef.current = now + delay;
    }
    if (syncTimerRef.current !== null) {
      window.clearTimeout(syncTimerRef.current);
    }
    const waitMs = delay <= 350 ? Math.max(0, Math.min(delay, syncDeadlineRef.current - now)) : delay;
    syncTimerRef.current = window.setTimeout(() => {
      syncTimerRef.current = null;
      syncDeadlineRef.current = 0;
      if (syncInFlightRef.current) {
        scheduleServerSync();
        return;
      }
      const generation = ++syncGenerationRef.current;
      flushPendingNoteEdits();
      const pending = notesRef.current;
      const sentEdits = new Map(pendingEdits);
      const pendingFolders = foldersRef.current;
      const revision = revisionRef.current;
      const purges = [...pendingPurgesRef.current].filter(([id]) => !pending.some((note) => note.id === id));
      const deletedNoteIds = purges.filter(([id, baseline]) => baseline !== undefined && revision?.notes[id] === baseline)
        .map(([id]) => id);
      syncInFlightRef.current = true;
      void syncRemoteKnowledgeNotes({ folders: pendingFolders, notes: pending }, {
        baselineNotes: syncedNotesRef.current,
        revision,
        deletedNoteIds,
      }).then(async (result) => {
        if (generation !== syncGenerationRef.current) return;
        if (result.status === "saved") {
          syncedNotesRef.current = pending;
          syncedFoldersRef.current = pendingFolders;
          revisionRef.current = result.revision;
          lastNotesRequestRef.current = result.requestOrder;
          syncRetryRef.current = 350;
          for (const [id, sent] of sentEdits) {
            const edit = pendingEdits.get(id);
            if (edit?.draft === sent.draft) pendingEdits.delete(id);
            else if (edit) pendingEdits.set(id, { ...edit, baseline: sent.draft });
          }
          flushPendingNoteEdits();
          for (const [id, baseline] of purges) {
            if (pendingPurgesRef.current.get(id) === baseline) pendingPurgesRef.current.delete(id);
          }
          for (const [id, baseline] of pendingPurgesRef.current) {
            if (baseline === undefined && result.revision?.notes[id] && !revision?.notes[id]) {
              pendingPurgesRef.current.set(id, result.revision.notes[id]);
            }
          }
        } else if (result.status === "conflict") {
          const remote = await fetchRemoteKnowledgeNotes();
          if (generation !== syncGenerationRef.current) return;
          if (remote) {
            window.dispatchEvent(new CustomEvent<NotesExternalUpdateDetail>(NOTES_EXTERNAL_UPDATE_EVENT, {
              detail: { ...remote, targetNoteId: "*" },
            }));
            return;
          }
        }
        if (result.status !== "saved") {
          if ("fatal" in result && result.fatal) {
            const errMsg = "error" in result && typeof result.error === "string" ? result.error : "";
            showAlert(errMsg || "笔记保存失败：内容超出服务端限制或格式无效", "error");
            return;
          }
          syncRetryRef.current = Math.min(syncRetryRef.current * 2, 8_000);
          scheduleServerSync(syncRetryRef.current);
        }
      }).finally(() => { syncInFlightRef.current = false; });
    }, waitMs);
  }, [flushPendingNoteEdits, pendingEdits]);

  const bumpSyncGeneration = useCallback(() => {
    syncGenerationRef.current += 1;
  }, []);

  useEffect(() => {
    const abortController = new AbortController();
    const isAborted = () => abortController.signal.aborted;
    const applyRemote = (snapshot: Omit<NotesExternalUpdateDetail, "targetNoteId">) => {
      if (revisionRef.current && !snapshot.revision) return;
      if (snapshot.requestOrder !== undefined && snapshot.requestOrder <= lastNotesRequestRef.current) return;
      if (snapshot.requestOrder !== undefined) lastNotesRequestRef.current = snapshot.requestOrder;
      bumpSyncGeneration();
      const baseline = syncedNotesRef.current;
      const byId = new Map(baseline.map((note) => [note.id, note]));
      const remote = snapshot.revision ? snapshot.notes : snapshot.notes.map((note) => {
        if (!hydratedRef.current && pendingEdits.has(note.id)) return note;
        const known = byId.get(note.id);
        return known && known.updatedAt > note.updatedAt ? known : note;
      });
      const canvas = canvasWriterRef.current;
      const {current} = notesRef;
      const pendingBlocks = canvas?.takePendingBlocks();
      const local = canvas && pendingBlocks ? current.map((note) => note.id === canvas.noteId
        ? { ...note, blocks: pendingBlocks }
        : note) : current;
      const recovery = hydratedRef.current ? { baseline, local }
        : restorePendingNoteEdits(pendingEdits, baseline, local);
      let incoming = rebasePendingNotes(recovery.baseline, recovery.local, remote);
      const journalIds = new Set(pendingEdits.keys());
      if (pendingBlocks && canvas) journalIds.add(canvas.noteId);
      for (const id of journalIds) {
        const base = remote.find((note) => note.id === id) ?? null;
        const draft = incoming.find((note) => note.id === id);
        if (!draft || draft === base) pendingEdits.delete(id);
        else pendingEdits.set(id, { baseline: base, draft });
      }
      for (const [id, version] of pendingPurgesRef.current) {
        if (remote.some((note) => note.id === id) && snapshot.revision?.notes[id] === version) {
          incoming = incoming.filter((note) => note.id !== id);
        } else {
          pendingPurgesRef.current.delete(id);
        }
      }
      const pendingFolders = JSON.stringify(syncedFoldersRef.current) === JSON.stringify(snapshot.folders) &&
        JSON.stringify(foldersRef.current) !== JSON.stringify(snapshot.folders) ? foldersRef.current : snapshot.folders;
      syncedNotesRef.current = remote;
      syncedFoldersRef.current = snapshot.folders;
      revisionRef.current = snapshot.revision;
      const curId = activeNoteIdRef.current;
      const prevActive = local.find((note) => note.id === curId);
      const nextActive = incoming.find((note) => note.id === curId);
      const activeBlocksChanged = prevActive && nextActive &&
        JSON.stringify(prevActive.blocks.map(pruneBlockDefaults)) !==
          JSON.stringify(nextActive.blocks.map(pruneBlockDefaults));

      hydratedRef.current = true;
      notesRef.current = incoming;
      flushPendingNoteEdits();
      foldersRef.current = pendingFolders;
      if (!incoming.some((n) => n.blocksOmitted)) {
        saveKnowledgeNotes(incoming);
      }
      saveNoteFolders(pendingFolders);
      setNotes(incoming);
      setFolders(pendingFolders);
      if (incoming !== remote || pendingFolders !== snapshot.folders) scheduleServerSync();
      if (activeBlocksChanged) setRemoteRevision((r) => r + 1);
      if (!initialDeepLinkConsumedRef.current && initialParsedRef?.noteId &&
          incoming.some((note) => note.id === initialParsedRef.noteId)) {
        initialDeepLinkConsumedRef.current = true;
        setActiveNoteId(initialParsedRef.noteId);
        saveActiveNoteId(initialParsedRef.noteId);
        if (initialParsedRef.blockId) {
          setPendingJump({ noteId: initialParsedRef.noteId, blockId: initialParsedRef.blockId });
        }
      } else if (!nextActive) {
        const fallbackId = incoming[0]?.id ?? null;
        setActiveNoteId(fallbackId);
        saveActiveNoteId(fallbackId);
      }
    };

    const generation = syncGenerationRef.current;
    let bgHydrateTimer: number | null = null;
    const hydrate = async (retryDelay = 350) => {
      const remote = await fetchRemoteKnowledgeNotes(undefined, {
        indexOnly: pendingEdits.size === 0,
        activeNoteId: activeNoteIdRef.current,
      });
      if (isAborted() || generation !== syncGenerationRef.current) return;
      if (!remote) {
        syncTimerRef.current = window.setTimeout(() => {
          syncTimerRef.current = null;
          if (!isAborted() && generation === syncGenerationRef.current) {
            void hydrate(Math.min(retryDelay * 2, 8_000));
          }
        }, retryDelay);
        return;
      }
      if (remote.exists || remote.notes.length > 0 || remote.folders.length > 0) {
        applyRemote(remote);
        if (remote.notes.some((n) => n.blocksOmitted)) {
          const indexGeneration = syncGenerationRef.current;
          bgHydrateTimer = window.setTimeout(() => {
            void (async () => {
              if (isAborted() || indexGeneration !== syncGenerationRef.current) return;
              const full = await fetchRemoteKnowledgeNotes();
              if (isAborted() || !full || indexGeneration !== syncGenerationRef.current) return;
              applyRemote(full);
            })();
          }, 1800);
        }
      } else {
        revisionRef.current = remote.revision;
        lastNotesRequestRef.current = remote.requestOrder ?? 0;
        syncedNotesRef.current = remote.notes;
        syncedFoldersRef.current = remote.folders;
        hydratedRef.current = true;
        if (notesRef.current.length > 0 || foldersRef.current.length > 0) scheduleServerSync();
      }
    };
    void hydrate();
    const onExternalNotesUpdate = (event: Event) => {
      const detail: unknown = event instanceof CustomEvent ? event.detail : null;
      if (isNotesExternalUpdateDetail(detail)) {
        event.preventDefault();
        applyRemote(detail);
      }
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") flushDraftStorage();
    };
    window.addEventListener("pagehide", flushDraftStorage);
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener(NOTES_EXTERNAL_UPDATE_EVENT, onExternalNotesUpdate);
    return () => {
      abortController.abort();
      bumpSyncGeneration();
      if (bgHydrateTimer !== null) window.clearTimeout(bgHydrateTimer);
      flushDraftStorage();
      window.removeEventListener("pagehide", flushDraftStorage);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener(NOTES_EXTERNAL_UPDATE_EVENT, onExternalNotesUpdate);
      if (syncTimerRef.current !== null) {
        window.clearTimeout(syncTimerRef.current);
        syncTimerRef.current = null;
      }
      syncDeadlineRef.current = 0;
    };
  }, [bumpSyncGeneration, flushDraftStorage, flushPendingNoteEdits, initialParsedRef, ownerApi, pendingEdits, scheduleServerSync]);

  const commitNotes = useCallback(
    (updater: (cur: KnowledgeNote[]) => KnowledgeNote[], debounceLocalSave = false) => {
      const {current} = notesRef;
      const next = updater(current);
      if (next === current) return;
      recordPendingNoteChanges(current, next);
      notesRef.current = next;
      if (debounceLocalSave) {
        scheduleSaveKnowledgeNotes(next, 260);
      } else {
        saveKnowledgeNotes(next);
      }
      scheduleServerSync();
      setNotes(next);
    },
    [recordPendingNoteChanges, scheduleServerSync],
  );

  const transformWidgetProps = useCallback((noteId: string, blockId: string, transform: (propsJson: string) => string) => {
    if (noteId === activeNoteIdRef.current && canvasWriterRef.current?.noteId === noteId) {
      canvasWriterRef.current.transformWidgetProps(blockId, transform);
      return;
    }
    commitNotes((cur) =>
      cur.map((note) => {
        if (note.id !== noteId || note.locked) return note;
        const patchTree = (blocks: readonly NoteBlockLike[]): { next: NoteBlockLike[]; changed: boolean } => {
          let changed = false;
          const next = blocks.map((block) => {
            if (block.id === blockId && block.type === "widget") {
              changed = true;
              return { ...block, props: { ...block.props, propsJson: transform(asText(block.props?.propsJson)) } };
            }
            if (!block.children?.length) return block;
            const sub = patchTree(block.children);
            if (!sub.changed) return block;
            changed = true;
            return { ...block, children: sub.next };
          });
          return { next, changed };
        };
        const res = patchTree(note.blocks);
        return res.changed ? { ...note, blocks: res.next, updatedAt: Date.now() } : note;
      }),
    );
  }, [commitNotes]);

  const updateWidgetBlock = useCallback((noteId: string, blockId: string, patch: WidgetBlockPatch) => {
    if (noteId === activeNoteIdRef.current && canvasWriterRef.current?.noteId === noteId && canvasWriterRef.current.patchWidget) {
      canvasWriterRef.current.patchWidget(blockId, patch);
      return;
    }
    if (patch.propsPatch) {
      const curNote = notesRef.current.find((item) => item.id === noteId && !item.deletedAt && !item.locked);
      const curBlock = curNote && findBlockInTree(curNote.blocks, blockId);
      if (curBlock?.type === "widget") {
        const preflight = mergeStoredWidgetPropsPatch(curBlock.props?.propsJson, patch.propsPatch);
        if (!preflight.ok) {
          showAlert(preflight.error, "error");
          return;
        }
      }
    }
    commitNotes((notes) => {
      const note = notes.find((item) => item.id === noteId && !item.deletedAt && !item.locked);
      const block = note && findBlockInTree(note.blocks, blockId);
      if (!note || block?.type !== "widget") return notes;
      const props: Record<string, unknown> = { ...(block.props ?? {}) };
      if (patch.widthPx !== undefined) props.widthPx = patch.widthPx;
      if (patch.heightPx !== undefined) props.heightPx = patch.heightPx;
      if (patch.collapsed !== undefined) props.collapsed = patch.collapsed;
      if (patch.caption !== undefined) props.caption = patch.caption;
      if (patch.propsPatch) {
        const merged = mergeStoredWidgetPropsPatch(props.propsJson, patch.propsPatch);
        if (!merged.ok) return notes;
        props.propsJson = merged.propsJson;
      }
      const replace = (blocks: NoteBlockLike[]): NoteBlockLike[] => blocks.map((entry) => {
        if (entry.id === blockId) return { ...entry, props };
        return entry.children?.length ? { ...entry, children: replace(entry.children) } : entry;
      });
      return updateKnowledgeNote(notes, noteId, { blocks: replace(note.blocks) });
    });
  }, [commitNotes]);

  const commitFolders = useCallback(
    (updater: (cur: NoteFolder[]) => NoteFolder[]) => {
      setFolders((cur) => {
        const next = updater(cur);
        foldersRef.current = next;
        saveNoteFolders(next);
        scheduleServerSync();
        return next;
      });
    },
    [scheduleServerSync],
  );


  const hydratingNotesRef = useRef<Map<string, Promise<KnowledgeNote>>>(new Map());

  const hydrateSingleNote = useCallback(async (id: string): Promise<KnowledgeNote | null> => {
    const existing = notesRef.current.find((n) => n.id === id);
    if (!existing) return null;
    if (!existing.blocksOmitted) return existing;
    let inFlight = hydratingNotesRef.current.get(id);
    if (!inFlight) {
      inFlight = fetchSingleRemoteNote(id).finally(() => {
        if (hydratingNotesRef.current.get(id) === inFlight) {
          hydratingNotesRef.current.delete(id);
        }
      });
      hydratingNotesRef.current.set(id, inFlight);
    }
    const hydrated = await inFlight;
    const base = syncedNotesRef.current.find((n) => n.id === id);
    const draft = notesRef.current.find((n) => n.id === id);
    if (!draft) return hydrated;
    if (!draft.blocksOmitted) return draft;
    const loaded = base?.blocksOmitted
      ? (rebasePendingNotes([base], [draft], [hydrated])[0] ?? hydrated)
      : hydrated;
    if (base?.blocksOmitted) {
      syncedNotesRef.current = syncedNotesRef.current.map((n) => (n === base ? hydrated : n));
    }
    notesRef.current = notesRef.current.map((n) => (n === draft ? loaded : n));
    setNotes(notesRef.current);
    setRemoteRevision((r) => r + 1);
    return loaded;
  }, []);

  const navHistoryRef = useRef<{ stack: string[]; index: number }>({
    stack: activeNoteId ? [activeNoteId] : [],
    index: activeNoteId ? 0 : -1,
  });
  const [navBounds, setNavBounds] = useState({ canBack: false, canForward: false });

  const syncNavBounds = useCallback(() => {
    const { stack, index } = navHistoryRef.current;
    const validIds = new Set(getActiveNotes(notesRef.current).map((n) => n.id));
    const currentId = activeNoteIdRef.current ?? stack[index];
    let canBack = false;
    for (let i = index - 1; i >= 0; i -= 1) {
      if (validIds.has(stack[i]) && stack[i] !== currentId) {
        canBack = true;
        break;
      }
    }
    let canForward = false;
    for (let i = index + 1; i < stack.length; i += 1) {
      if (validIds.has(stack[i]) && stack[i] !== currentId) {
        canForward = true;
        break;
      }
    }
    setNavBounds((prev) =>
      prev.canBack === canBack && prev.canForward === canForward ? prev : { canBack, canForward },
    );
  }, []);

  const selectNote = useCallback(
    (id: string | null, opts?: { blockId?: string; anchor?: string; fromHistory?: boolean }) => {
      initialDeepLinkConsumedRef.current = true;
      const currentId = activeNoteIdRef.current;
      if (currentId && currentId !== id) {
        const liveVp = notesRootElRef.current.current?.querySelector<HTMLElement>("[data-notes-scroll-viewport]");
        if (liveVp) {
          scrollPosMapRef.current.current.set(currentId, liveVp.scrollTop);
        }
      }
      if (id && !opts?.fromHistory) {
        const cur = navHistoryRef.current;
        const validIds = new Set(getActiveNotes(notesRef.current).map((n) => n.id));
        let prefix = cur.stack.slice(0, cur.index + 1);
        if (currentId && currentId !== id && prefix[prefix.length - 1] !== currentId) {
          prefix = prefix.length === 1 && !validIds.has(prefix[0]) ? [currentId] : [...prefix, currentId];
        }
        if (prefix[prefix.length - 1] !== id) {
          const nextStack = [...prefix, id].slice(-60);
          navHistoryRef.current = { stack: nextStack, index: nextStack.length - 1 };
        }
      }
      activeNoteIdRef.current = id;
      setActiveNoteId(id);
      if (id) {
        const targetNote = notesRef.current.find((n) => n.id === id);
        if (targetNote?.blocksOmitted) {
          void hydrateSingleNote(id).catch((err: unknown) => {
            showAlert(err instanceof Error ? err.message : String(err), "error");
          });
        }
      }
      saveActiveNoteId(id);
      if (id && (opts?.blockId || opts?.anchor)) {
        setPendingJump({ noteId: id, blockId: opts.blockId, anchor: opts.anchor });
      } else {
        setPendingJump(null);
      }
      syncNavBounds();
    },
    [hydrateSingleNote, syncNavBounds],
  );

  const goBackNote = useCallback(() => {
    const { stack, index } = navHistoryRef.current;
    const validIds = new Set(getActiveNotes(notesRef.current).map((n) => n.id));
    const currentId = activeNoteIdRef.current;
    for (let i = index - 1; i >= 0; i -= 1) {
      const targetId = stack[i];
      if (validIds.has(targetId) && targetId !== currentId) {
        navHistoryRef.current = { stack, index: i };
        selectNote(targetId, { fromHistory: true });
        return true;
      }
    }
    return false;
  }, [selectNote]);

  const goForwardNote = useCallback(() => {
    const { stack, index } = navHistoryRef.current;
    const validIds = new Set(getActiveNotes(notesRef.current).map((n) => n.id));
    const currentId = activeNoteIdRef.current;
    for (let i = index + 1; i < stack.length; i += 1) {
      const targetId = stack[i];
      if (validIds.has(targetId) && targetId !== currentId) {
        navHistoryRef.current = { stack, index: i };
        selectNote(targetId, { fromHistory: true });
        return true;
      }
    }
    return false;
  }, [selectNote]);

  useEffect(() => {
    syncNavBounds();
  }, [notes, syncNavBounds]);

  const handleNewNote = useCallback(
    (folderId: string | null = null, parentId: string | null = null, title?: string) => {
      const { notes: next, created } = createKnowledgeNote(notesRef.current, {
        folderId,
        parentId,
        ...(title ? { title } : {}),
      });
      pendingEdits.set(created.id, { baseline: null, draft: created });
      notesRef.current = next;
      saveKnowledgeNotes(next);
      setNotes(next);
      selectNote(created.id);
      if (folderId) {
        const nextFolders = foldersRef.current.map((f) =>
          f.id === folderId ? { ...f, collapsed: false } : f,
        );
        foldersRef.current = nextFolders;
        saveNoteFolders(nextFolders);
        setFolders(nextFolders);
      }
      scheduleServerSync();
      return created.id;
    },
    [pendingEdits, scheduleServerSync, selectNote],
  );

  const handleDuplicateNote = useCallback(
    async (id: string) => {
      const currentSource = notesRef.current.find((n) => n.id === id);
      if (!currentSource) return;
      if (currentSource.blocksOmitted) {
        try {
          await hydrateSingleNote(id);
        } catch (err) {
          showAlert(err instanceof Error ? err.message : String(err), "error");
          return;
        }
      }
      const hydratedSource = notesRef.current.find((n) => n.id === id);
      if (!hydratedSource || hydratedSource.blocksOmitted) {
        showAlert("未能加载笔记完整内容，无法复制副本", "error");
        return;
      }
      const { notes: next, created } = duplicateKnowledgeNote(notesRef.current, id);
      if (!created) return;
      pendingEdits.set(created.id, { baseline: null, draft: created });
      notesRef.current = next;
      if (!next.some((n) => n.blocksOmitted)) saveKnowledgeNotes(next);
      setNotes(next);
      selectNote(created.id);
      scheduleServerSync();
      showAlert("已复制页面副本", "success");
    },
    [hydrateSingleNote, pendingEdits, scheduleServerSync, selectNote],
  );

  const handleImportSharedNote = useCallback(
    (imported: KnowledgeNote) => {
      const {current} = notesRef;
      const next = [imported, ...current.filter((n) => n.id !== imported.id)];
      recordPendingNoteChanges(current, next);
      notesRef.current = next;
      saveKnowledgeNotes(next);
      setNotes(next);
      selectNote(imported.id);
      scheduleServerSync();
    },
    [recordPendingNoteChanges, scheduleServerSync, selectNote],
  );

  const handleMoveBlockToNote = useCallback(
    (clonedBlock: NoteBlockLike, targetNoteId: string) => {
      const targetNote = notesRef.current.find((n) => n.id === targetNoteId);
      if (!targetNote) return;
      const nextBlocks = [...targetNote.blocks, clonedBlock];
      commitNotes((cur) => updateKnowledgeNote(cur, targetNoteId, { blocks: nextBlocks }), false);
      showAlert(`已移动到「${targetNote.title.trim() || "未命名笔记"}」`, "success");
    },
    [commitNotes],
  );

  const handleNewFolder = useCallback(() => {
    const name = `${notesLabels().untitledFolder} ${foldersRef.current.length + 1}`;
    const { folders: next, created } = createNoteFolder(foldersRef.current, name);
    foldersRef.current = next;
    saveNoteFolders(next);
    setFolders(next);
    scheduleServerSync();
    return created.id;
  }, [scheduleServerSync]);

  const handleDeleteNote = useCallback(
    (id: string) => {
      const {current} = notesRef;
      const next = softDeleteKnowledgeNote(current, id);
      recordPendingNoteChanges(current, next);
      notesRef.current = next;
      saveKnowledgeNotes(next);
      setNotes(next);
      scheduleServerSync();
      showAlert("已移入回收站 · 可在左下角随时恢复", "info");
      if (activeNoteIdRef.current === id) {
        const remaining = getActiveNotes(next);
        selectNote(remaining[0]?.id ?? null);
      }
    },
    [recordPendingNoteChanges, scheduleServerSync, selectNote],
  );

  const handleRestoreNote = useCallback(
    (id: string) => {
      const {current} = notesRef;
      const next = restoreKnowledgeNote(current, id);
      recordPendingNoteChanges(current, next);
      notesRef.current = next;
      saveKnowledgeNotes(next);
      setNotes(next);
      scheduleServerSync();
      selectNote(id);
      showAlert("已从回收站恢复笔记", "success");
    },
    [recordPendingNoteChanges, scheduleServerSync, selectNote],
  );

  const handlePurgeNote = useCallback(
    (id: string) => {
      pendingEdits.delete(id);
      scrollPosMapRef.current.current.delete(id);
      pendingPurgesRef.current.set(id, revisionRef.current?.notes[id]);
      const next = deleteKnowledgeNote(notesRef.current, id);
      notesRef.current = next;
      saveKnowledgeNotes(next);
      setNotes(next);
      scheduleServerSync();
      showAlert("已永久删除该笔记", "info");
    },
    [pendingEdits, scheduleServerSync],
  );

  const handleEmptyTrash = useCallback(() => {
    const {current} = notesRef;
    for (const note of getTrashedNotes(current)) {
      pendingEdits.delete(note.id);
      scrollPosMapRef.current.current.delete(note.id);
      pendingPurgesRef.current.set(note.id, revisionRef.current?.notes[note.id]);
    }
    const next = emptyNotesTrash(current);
    notesRef.current = next;
    saveKnowledgeNotes(next);
    setNotes(next);
    scheduleServerSync();
    onTrashEmptiedRef.current?.();
    showAlert("已清空回收站", "info");
  }, [pendingEdits, scheduleServerSync]);

  const handleDeleteFolder = useCallback(
    (folderId: string) => {
      const {current} = notesRef;
      const hadMembers = current.some((n) => n.folderId === folderId);
      const cleaned = deleteNoteFolder(foldersRef.current, current, folderId);
      recordPendingNoteChanges(current, cleaned.notes);
      foldersRef.current = cleaned.folders;
      notesRef.current = cleaned.notes;
      saveNoteFolders(cleaned.folders);
      saveKnowledgeNotes(cleaned.notes);
      setFolders(cleaned.folders);
      setNotes(cleaned.notes);
      scheduleServerSync();
      if (hadMembers) {
        showAlert("已删除文件夹，内部笔记已移至根目录", "info");
      }
    },
    [recordPendingNoteChanges, scheduleServerSync],
  );

  const handleRenameNote = useCallback(
    (noteId: string, trimmed: string) => {
      commitNotes((cur) => updateKnowledgeNote(cur, noteId, { title: trimmed }));
    },
    [commitNotes],
  );

  const handleToggleNotePinned = useCallback(
    (noteId: string) => {
      commitNotes((cur) => toggleNotePinned(cur, noteId));
    },
    [commitNotes],
  );

  const handleMoveNote = useCallback(
    (noteId: string, folderId: string | null, parentId: string | null) => {
      commitNotes((cur) => updateKnowledgeNote(cur, noteId, { folderId, parentId }));
    },
    [commitNotes],
  );

  const handleRenameFolder = useCallback(
    (folderId: string, trimmed: string) => {
      commitFolders((cur) => renameNoteFolder(cur, folderId, trimmed));
    },
    [commitFolders],
  );

  const handleToggleFolderCollapsed = useCallback(
    (folderId: string) => {
      commitFolders((cur) => toggleNoteFolderCollapsed(cur, folderId));
    },
    [commitFolders],
  );

  const activeNotes = useMemo(() => getActiveNotes(notes), [notes]);
  const trashedNotes = useMemo(() => getTrashedNotes(notes), [notes]);

  const activeNote: KnowledgeNote | null = useMemo(
    () =>
      activeNotes.length === 0
        ? null
        : (activeNotes.find((n) => n.id === activeNoteId) ?? activeNotes[0]),
    [activeNotes, activeNoteId],
  );
  const resolvedActiveNoteId = activeNote?.id ?? null;
  activeNoteIdRef.current = resolvedActiveNoteId;
  useEffect(() => {
    onActiveNoteChange?.(resolvedActiveNoteId);
  }, [onActiveNoteChange, resolvedActiveNoteId]);

  const activeFolderName = useMemo(() => {
    if (!activeNote?.folderId) return null;
    return folders.find((f) => f.id === activeNote.folderId)?.name ?? null;
  }, [activeNote, folders]);

  const notesIndexRef = useRef<NotesIndex | null>(null);
  const notesIndex = useMemo(() => {
    const next = buildNotesIndex(activeNotes, notesIndexRef.current);
    notesIndexRef.current = next;
    return next;
  }, [activeNotes]);

  const activeAncestors = useMemo(
    () => (activeNote ? getNoteAncestors(activeNotes, activeNote.id) : []),
    [activeNote, activeNotes],
  );


  const handleCreateNoteFromLink = useCallback(
    (rawTitle: string) => {
      const target = rawTitle.trim();
      if (!target) return;
      const existing = getActiveNotes(notesRef.current).find(
        (n) => n.title.trim().toLowerCase() === target.toLowerCase(),
      );
      if (existing) {
        selectNote(existing.id);
        return;
      }
      const curNote = notesRef.current.find((n) => n.id === activeNoteIdRef.current);
      handleNewNote(curNote?.folderId ?? null, null, target);
      showAlert(`已新建关联笔记「${target}」`, "success");
    },
    [handleNewNote, selectNote],
  );

  const handleNewSubpage = useCallback(
    (parentId: string) => {
      const curNote = notesRef.current.find((n) => n.id === activeNoteIdRef.current);
      handleNewNote(curNote?.folderId ?? null, parentId);
    },
    [handleNewNote],
  );

  const handlePatchNoteById = useCallback(
    (
      targetId: string,
      patch: Partial<
        Pick<
          KnowledgeNote,
          "title" | "icon" | "cover" | "pinned" | "tags" | "fullWidth" | "smallText" | "fontStyle" | "locked" | "comments" | "blocks"
        >
      >,
    ) => {
      if (!targetId) return;
      const isBlocksOnly = patch.blocks !== undefined && Object.keys(patch).length === 1;
      commitNotes((cur) => updateKnowledgeNote(cur, targetId, patch), isBlocksOnly);
    },
    [commitNotes],
  );


  return {
    notes,
    folders,
    activeNoteId,
    remoteRevision,
    pendingJump,
    setPendingJump,
    activeNoteIdRef,
    canvasWriterRef,
    flushDraftStorage,
    transformWidgetProps,
    updateWidgetBlock,
    navBounds,
    selectNote,
    goBackNote,
    goForwardNote,
    handleNewNote,
    handleDuplicateNote,
    handleImportSharedNote,
    handleMoveBlockToNote,
    handleNewFolder,
    handleDeleteNote,
    handleRestoreNote,
    handlePurgeNote,
    handleEmptyTrash,
    handleDeleteFolder,
    handleRenameNote,
    handleToggleNotePinned,
    handleMoveNote,
    handleRenameFolder,
    handleToggleFolderCollapsed,
    activeNotes,
    trashedNotes,
    activeNote,
    resolvedActiveNoteId,
    activeFolderName,
    notesIndex,
    activeAncestors,
    handleCreateNoteFromLink,
    handleNewSubpage,
    handlePatchNoteById,
  };
}
