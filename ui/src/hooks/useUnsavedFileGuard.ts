import { useBlocker } from "@tanstack/react-router";
import type { FileViewState } from "@/hooks/useFileViewState";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { confirmFileDiscard } from "@/utils/files/fileSync";
import { parseDestination } from "@/utils/workspaceState";

export function useUnsavedFileGuard(projectId: string, fileBuffersRef: FileViewState["fileBuffersRef"]) {
  const { showConfirmDialog } = useWorkspace().dialogs;
  useBlocker({
    shouldBlockFn: async ({ next }) => parseDestination(next.pathname)?.projectId !== projectId
      && [...fileBuffersRef.current.values()].some((buffer) => buffer.needsProtection) && !await confirmFileDiscard(m.file_viewer_discard_unsaved_changes(), showConfirmDialog),
    enableBeforeUnload: () => [...fileBuffersRef.current.values()].some((buffer) => buffer.needsProtection),
  });
}
