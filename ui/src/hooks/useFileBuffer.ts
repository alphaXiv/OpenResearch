import { useSyncExternalStore } from "react";
import { FileChangedError } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { mutSaveProjectFile, mutSaveArtifactFile } from "@/mutations/files";
import {
  createFileBuffer,
  fileBufferContent,
  isDirtyFileBuffer,
  normalizedFileContent,
  updateFileDraft,
  type FileBufferSession,
} from "@/utils/files/fileSync";
import type { FileTarget, LoadedFile } from "./useResolvedFile";
import { useWorkspace } from "./useWorkspace";

export function useFileBuffer({
  target: { projectId, path, sessionId },
  bufferSession,
  loaded,
  editableText,
  cancelRereads,
  onEdit,
}: {
  target: FileTarget;
  bufferSession: FileBufferSession;
  loaded: LoadedFile | null;
  editableText: boolean;
  cancelRereads: () => Promise<unknown>;
  onEdit?: () => void;
}) {
  const workspace = useWorkspace();
  useSyncExternalStore(bufferSession.subscribe, bufferSession.getRevision);
  const editState = bufferSession.getSnapshot();
  const updateEditState = bufferSession.set;
  const { setSaving } = bufferSession;
  const { saveError } = bufferSession;
  const { setSaveError } = bufferSession;
  const data = loaded?.file ?? null;
  const filePath = editState && isDirtyFileBuffer(editState)
    ? editState.path
    : loaded?.source === "checkout" || loaded?.source === "artifact" ? loaded.file.path : path;
  const artifactsMode = loaded?.source === "artifact";
  const unsafeRemoteEdit = editableText && data?.version === undefined;
  const hasDraft = editState !== null && isDirtyFileBuffer(editState);
  const editable = !unsafeRemoteEdit && (
    (editableText && typeof data?.version === "string") || hasDraft
  );
  // A <textarea> normalizes line endings to LF, so track the buffer in LF and
  // re-apply the file's original EOL on write (else a CRLF file's every line flips).
  const draft = editState?.draft ?? normalizedFileContent(data?.content ?? "");
  const baseline = editState?.baseline ?? normalizedFileContent(data?.content ?? "");
  const dirty = editable && editState !== null && isDirtyFileBuffer(editState);

  const save = async (expectedVersion?: string): Promise<boolean> => {
    const savingState = bufferSession.getSnapshot();
    if (!editable || !savingState || !isDirtyFileBuffer(savingState)) return true;
    if (bufferSession.saving) return false;
    if (savingState.conflict && expectedVersion === undefined) {
      setSaveError(savingState.conflict.exists
        ? m.file_viewer_changed_on_disk()
        : m.file_viewer_deleted_on_disk());
      return false;
    }
    const savedDraft = savingState.draft;
    const content = fileBufferContent(savingState);
    setSaving(true);
    setSaveError(null);
    try {
      await cancelRereads();
      const result = artifactsMode
        ? await mutSaveArtifactFile.runAsHeadlessPromise(
          workspace, projectId, filePath, content, expectedVersion ?? savingState.version, {},
        )
        : await mutSaveProjectFile.runAsHeadlessPromise(
          workspace, projectId, sessionId, filePath, content, expectedVersion ?? savingState.version, {},
        );
      if (!bufferSession.getSnapshot()) return false;
      bufferSession.saved(savedDraft, result.version);
      return true;
    } catch (e) {
      if (e instanceof FileChangedError) {
        const current = bufferSession.getSnapshot();
        if (!current) return false;
        if (!isDirtyFileBuffer(current)) return false;
        updateEditState({
          ...current,
          conflict: { currentVersion: e.currentVersion, exists: e.exists },
        });
        return false;
      }
      setSaveError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setSaving(false);
    }
  };

  const onDraftChange = (next: string) => {
    const current = bufferSession.getSnapshot() ?? (
      data && typeof data.version === "string"
        ? createFileBuffer(filePath, data.content, data.version)
        : null
    );
    if (current) updateEditState(updateFileDraft(current, next));
    onEdit?.();
    if (saveError) setSaveError(null);
  };

  return { editState, filePath, draft, baseline, dirty, hasDraft, editable, unsafeRemoteEdit, save, onDraftChange };
}
