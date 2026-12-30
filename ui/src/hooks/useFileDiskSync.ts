import { useCallback, useEffect, useRef, type Dispatch, type SetStateAction } from "react";
import {
  conflictAfterRefresh,
  createFileBuffer,
  isDirtyFileBuffer,
  type FileBufferSession,
} from "@/utils/files/fileSync";
import { useFileVersion } from "./useFileVersion";
import type { FileTarget, LoadedFile } from "./useResolvedFile";

export function useFileDiskSync({
  target: { projectId, path, source, sessionId, gitRef },
  bufferSession, loaded, error, refresh, fileUrl, artifactVersion, nonce, setNonce,
}: {
  target: FileTarget;
  bufferSession: FileBufferSession;
  loaded: LoadedFile | null;
  error: string | null;
  refresh: () => Promise<void>;
  fileUrl: string;
  artifactVersion?: string | null;
  nonce: number;
  setNonce: Dispatch<SetStateAction<number>>;
}) {
  const editState = bufferSession.getSnapshot();
  const updateEditState = bufferSession.set;
  const { saving, saveRevision, setSaveError } = bufferSession;
  const reload = useCallback(() => {
    if (!bufferSession.saving) setNonce((value) => value + 1);
  }, [bufferSession, setNonce]);
  const discardAndReload = () => {
    updateEditState(null);
    setSaveError(null);
    reload();
  };

  const { version: diskVersion, known: diskVersionKnown } = useFileVersion(source === "abs" ? null : projectId, fileUrl, !gitRef && !saving);
  const previewReady = diskVersionKnown || !!gitRef || saving;

  useEffect(() => {
    if (!error || gitRef) return undefined;
    const timer = window.setInterval(() => {
      if (document.visibilityState !== "hidden") reload();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [error, gitRef, reload]);

  const versionQuery = `v=${encodeURIComponent(diskVersion ?? artifactVersion ?? "")}&reload=${nonce}`;

  useEffect(() => {
    if (!loaded || bufferSession.saving) return;
    const { file } = loaded;
    const writableSource = loaded.source === "artifact"
      || (loaded.source === "checkout" && (!sessionId || loaded.file.root === "worktree"));
    const current = bufferSession.getSnapshot();
    if (current && isDirtyFileBuffer(current)) {
      const sameTarget = writableSource && file.path === current.path;
      const conflict = conflictAfterRefresh(
        current,
        sameTarget && typeof file.version === "string" ? file.version : null,
        sameTarget && !file.notFound,
      );
      if (
        conflict &&
        (conflict.currentVersion !== current.conflict?.currentVersion ||
          conflict.exists !== current.conflict.exists)
      ) {
        updateEditState({ ...current, conflict });
      }
      else if (!conflict && current.conflict) updateEditState({ ...current, conflict: null });
    }
    const behind = !current || (!isDirtyFileBuffer(current)
      && (current.version !== file.version || current.path !== file.path));
    if (behind && !gitRef && writableSource &&
      !file.notFound && !file.binary && !file.truncated && typeof file.version === "string") {
      updateEditState(createFileBuffer(file.path, file.content, file.version));
      setSaveError(null);
    }
  }, [loaded, bufferSession, sessionId, gitRef, saving, saveRevision, editState, updateEditState, setSaveError]);
  const sourceKey = JSON.stringify([projectId, path, source, sessionId, gitRef]);
  const previousVersion = useRef({ sourceKey, nonce, artifactVersion, diskVersion });
  useEffect(() => {
    const previous = previousVersion.current;
    previousVersion.current = { sourceKey, nonce, artifactVersion, diskVersion };
    if (previous.sourceKey !== sourceKey) return;
    if (previous.nonce !== nonce || (previous.diskVersion !== null && previous.diskVersion !== diskVersion)
      || (previous.artifactVersion != null && previous.artifactVersion !== artifactVersion)) {
      void refresh();
    }
  }, [sourceKey, nonce, artifactVersion, diskVersion, refresh]);

  return { discardAndReload, previewReady, versionQuery };
}
