import { useCallback, useEffect, useRef, useState } from "react";
import { useBlocker } from "@tanstack/react-router";
import type { FileScrollPosition } from "@/components/files/FileViewer";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { compactionGuards, confirmCompactionDiscard } from "@/utils/compactionSettings";
import { m } from "@/paraglide/messages.js";
import { confirmFileDiscard, FileBufferSession } from "@/utils/files/fileSync";
import { parseDestination, type TaskWorkspace } from "@/utils/workspaceState";
import { fileScrollKey, type FileViewDef } from "@/utils/workspaceTabs";

export function useFileViews({ projectId, currentRef }: TaskRoute) {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const restoredFilesRef = useRef(new Set<string>());
  const intentionalFilesRef = useRef(new Set<string>());
  const sourceModesRef = useRef<Record<string, boolean>>({});
  const scrollPositionsRef = useRef(new Map<string, FileScrollPosition>());
  const buffersRef = useRef(new Map<string, FileBufferSession>());
  const [metadataRevision, setMetadataRevision] = useState(0);
  const saveMetadata = useCallback(() => setMetadataRevision((value) => value + 1), []);
  const scrollSaveTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(scrollSaveTimer.current), []);

  const confirmDiscard = () => confirmFileDiscard(m.file_viewer_discard_unsaved_changes(), showConfirmDialog);
  const hasUnsavedFile = () => [...buffersRef.current.values()].some((buffer) => buffer.needsProtection);
  useBlocker({
    shouldBlockFn: async ({ next }) => {
      const fileDirty = parseDestination(next.pathname)?.projectId !== projectId && hasUnsavedFile();
      return !await confirmCompactionDiscard(
        compactionGuards(workspace),
        showConfirmDialog,
        fileDirty ? confirmDiscard : undefined,
      );
    },
    enableBeforeUnload: () => hasUnsavedFile() || compactionGuards(workspace).some((guard) => guard.dirty || guard.saving),
  });

  const keyOf = (tab: FileViewDef) => fileScrollKey(currentRef.current.projectId, currentRef.current.activeSessionId, tab);
  const bufferOf = (tab: FileViewDef) => {
    const key = keyOf(tab);
    const buffer = buffersRef.current.get(key) ?? new FileBufferSession();
    buffersRef.current.set(key, buffer);
    return buffer;
  };
  const markOpened = (key: string) => {
    restoredFilesRef.current.delete(key);
    intentionalFilesRef.current.add(key);
  };
  const forget = (key: string) => {
    scrollPositionsRef.current.delete(key);
    buffersRef.current.delete(key);
    intentionalFilesRef.current.delete(key);
    restoredFilesRef.current.delete(key);
  };

  return {
    metadataRevision,
    saveMetadata,
    sourceModesRef,
    getScroll: useCallback(() => Object.fromEntries(scrollPositionsRef.current), []),
    bufferOf,
    canRename: (tab: FileViewDef) => !buffersRef.current.get(keyOf(tab))?.needsProtection,
    open: (tab: FileViewDef, alreadyOpen: boolean) => {
      if (alreadyOpen) intentionalFilesRef.current.add(keyOf(tab));
      else markOpened(keyOf(tab));
    },
    replace: (tab: FileViewDef) => forget(keyOf(tab)),
    close: async (tab: FileViewDef) => {
      const key = keyOf(tab);
      if (buffersRef.current.get(key)?.needsProtection && !await confirmDiscard()) return false;
      forget(key);
      delete sourceModesRef.current[key];
      return true;
    },
    restore: (tabs: FileViewDef[], saved: TaskWorkspace | undefined) => {
      for (const [key, position] of Object.entries(saved?.scroll ?? {})) scrollPositionsRef.current.set(key, position);
      Object.assign(sourceModesRef.current, saved?.sourceModes);
      for (const key of tabs.map(keyOf)) if (!intentionalFilesRef.current.has(key)) restoredFilesRef.current.add(key);
    },
    viewerProps: (tab: FileViewDef) => {
      const key = keyOf(tab);
      return {
        bufferSession: bufferOf(tab),
        restored: restoredFilesRef.current.has(key),
        onRestoreActivated: () => markOpened(key),
        showSource: sourceModesRef.current[key] ?? false,
        onShowSourceChange: (showSource: boolean) => {
          sourceModesRef.current[key] = showSource;
          saveMetadata();
        },
        scrollPosition: scrollPositionsRef.current.get(key),
        onScrollPositionChange: (position: FileScrollPosition) => {
          scrollPositionsRef.current.set(key, position);
          clearTimeout(scrollSaveTimer.current);
          scrollSaveTimer.current = setTimeout(saveMetadata, 200);
        },
      };
    },
  };
}
