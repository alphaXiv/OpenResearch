import { useCallback, useEffect, useRef, useState } from "react";
import type { FileScrollPosition } from "@/components/files/FileViewer";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import { FileBufferSession } from "@/utils/files/fileSync";
import type { TaskWorkspace } from "@/utils/workspaceState";
import { fileScrollKey, type FileViewDef } from "@/utils/workspaceTabs";

export function useFileViewState(navigationRef: PaneNavigation["navigationRef"]) {
  const restoredFilesRef = useRef(new Set<string>());
  const intentionalFilesRef = useRef(new Set<string>());
  const sourceModesRef = useRef<Record<string, boolean>>({});
  const [metadataRevision, setMetadataRevision] = useState(0);
  const fileScrollPositionsRef = useRef(new Map<string, FileScrollPosition>());
  const fileBuffersRef = useRef(new Map<string, FileBufferSession>());
  const getFileBufferSession = useCallback((key: string) => {
    let buffer = fileBuffersRef.current.get(key);
    if (!buffer) {
      buffer = new FileBufferSession();
      fileBuffersRef.current.set(key, buffer);
    }
    return buffer;
  }, []);
  const getFileScroll = useCallback(() => Object.fromEntries(fileScrollPositionsRef.current), []);
  const scrollSaveTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const recordScroll = useCallback(() => {
    clearTimeout(scrollSaveTimer.current);
    scrollSaveTimer.current = setTimeout(() => setMetadataRevision((value) => value + 1), 200);
  }, []);
  useEffect(() => () => clearTimeout(scrollSaveTimer.current), []);
  const forgetFile = useCallback((fileKey: string) => {
    fileScrollPositionsRef.current.delete(fileKey);
    fileBuffersRef.current.delete(fileKey);
    intentionalFilesRef.current.delete(fileKey);
    restoredFilesRef.current.delete(fileKey);
  }, []);
  const restoreFiles = useCallback((fileTabs: FileViewDef[], saved: TaskWorkspace | undefined, restored: boolean) => {
    if (restored) {
      for (const [key, position] of Object.entries(saved?.scroll ?? {})) fileScrollPositionsRef.current.set(key, position);
      Object.assign(sourceModesRef.current, saved?.sourceModes);
    }
    const { current } = navigationRef;
    if (current.projectId) for (const tab of fileTabs) {
      const key = fileScrollKey(current.projectId, current.activeSessionId, tab);
      if (!intentionalFilesRef.current.has(key)) restoredFilesRef.current.add(key);
    }
  }, []);
  return {
    restoredFilesRef,
    intentionalFilesRef,
    sourceModesRef,
    fileScrollPositionsRef,
    fileBuffersRef,
    metadataRevision,
    setMetadataRevision,
    getFileBufferSession,
    getFileScroll,
    recordScroll,
    forgetFile,
    restoreFiles,
  };
}

export type FileViewState = ReturnType<typeof useFileViewState>;
