import { useCallback, useRef } from "react";
import { DEMO_MAIN_SESSION_ID, DEMO_OVERVIEW_ARTIFACT, type Project } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import type { FileViewState } from "@/hooks/useFileViewState";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { confirmFileDiscard } from "@/utils/files/fileSync";
import { parseFilePath } from "@/utils/files/parseFilePath";
import type { TabOpenIntent } from "@/utils/tabPreview";
import {
  type FileViewDef,
  sameFileTab,
  fileScrollKey,
  persistentFileTab,
  type RightTab,
  rightTabKey,
} from "@/utils/workspaceTabs";

export function useFileTabs({ projectId, projects, experiments, activeSessionId, rightTab, setLineJump, setConsumedLine, tabs, files, navigationRef }: {
  projectId: string;
  projects: Project[] | null;
  experiments: LocalExperiment[];
  activeSessionId: string | null;
  rightTab: RightTab;
  setLineJump: (update: (value: number) => number) => void;
  setConsumedLine: (line: number) => void;
  tabs: RightPaneTabs;
  files: FileViewState;
  navigationRef: PaneNavigation["navigationRef"];
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;
  const { currentRightPaneStateRef, openRightTab, forgetRightTab, fileTabs, setFileTabs, setDemoOverviewLeading } = tabs;
  const { restoredFilesRef, intentionalFilesRef, sourceModesRef, fileBuffersRef, getFileBufferSession, forgetFile } = files;
  const experimentsRef = useRef(experiments);
  experimentsRef.current = experiments;

  const openResolvedFileTab = useCallback(
    (tab: FileViewDef, intent: TabOpenIntent = "preview") => {
      if (tab.line != null) setLineJump((value) => value + 1);
      const { projectId: project, activeSessionId } = navigationRef.current;
      if (project) {
        const key = fileScrollKey(project, activeSessionId, tab);
        if (!currentRightPaneStateRef.current.fileTabs.some((item) => sameFileTab(item, tab))) restoredFilesRef.current.delete(key);
        intentionalFilesRef.current.add(key);
      }
      const persistentTab = persistentFileTab(tab);
      setFileTabs((prev) => {
        const idx = prev.findIndex((item) => sameFileTab(item, tab));
        if (idx === -1) return [...prev, persistentTab];
        const next = prev.slice();
        next[idx] = persistentTab;
        return next;
      });
      openRightTab(tab, intent);
    },
    [currentRightPaneStateRef, intentionalFilesRef, navigationRef, openRightTab, restoredFilesRef, setFileTabs, setLineJump],
  );

  const resolveFileTab = useCallback(
    (
      rawPath: string,
      contextSessionId?: string,
      ref?: string,
      line?: number,
      exp?: string,
      displayBranch?: string,
    ) => {
      const project = projects?.find((p) => p.id === projectId);
      const tab = parseFilePath(
        rawPath,
        project?.repoPath,
        contextSessionId,
        project?.artifactsDir ?? project?.filesDir,
        project?.slug,
      );
      if (!tab) return null;
      const experiment = exp
        ? experimentsRef.current.find(
          (e) => e.id === exp || (exp.length >= 6 && e.id.startsWith(exp)),
        )
        : undefined;
      const effectiveRef = ref ?? experiment?.branchName;
      const isRepoFile = tab.source == null || tab.source === "repo";
      if (effectiveRef && isRepoFile) tab.ref = effectiveRef;
      if (displayBranch && !tab.ref && isRepoFile) tab.branchLabel = displayBranch;
      if (line != null) {
        tab.line = line;
      }
      return tab;
    },
    [projects, projectId],
  );

  const openFileTab = useCallback(
    (
      rawPath: string,
      contextSessionId?: string,
      ref?: string,
      line?: number,
      exp?: string,
      displayBranch?: string,
      intent: TabOpenIntent = "preview",
    ) => {
      const tab = resolveFileTab(rawPath, contextSessionId, ref, line, exp, displayBranch);
      if (tab) openResolvedFileTab(tab, intent);
    },
    [openResolvedFileTab, resolveFileTab],
  );

  const openArtifactFileTab = useCallback(
    (path: string, editing = false) => {
      const tab: FileViewDef = { path, source: "artifacts" };
      const { projectId: project, activeSessionId } = navigationRef.current;
      if (editing && project) getFileBufferSession(fileScrollKey(project, activeSessionId, tab)).setEditing(true);
      openResolvedFileTab(tab, "keepOpen");
    },
    [getFileBufferSession, navigationRef, openResolvedFileTab],
  );

  const openChatFile = useCallback(
    (
      path: string,
      sessionId?: string,
      line?: number,
      exp?: string,
      ref?: string,
      intent: TabOpenIntent = "preview",
    ) => {
      const tab = resolveFileTab(path, sessionId, ref, line, exp);
      if (tab) openResolvedFileTab(tab, intent);
    },
    [openResolvedFileTab, resolveFileTab],
  );

  const closeFileTab = useCallback(
    async (tab: FileViewDef) => {
      if (!fileTabs.some((candidate) => sameFileTab(candidate, tab))) return;
      const key = projectId ? fileScrollKey(projectId, activeSessionId, tab) : null;
      if (key && fileBuffersRef.current.get(key)?.needsProtection && !await confirmFileDiscard(m.file_viewer_discard_unsaved_changes(), showConfirmDialog)) return;

      setFileTabs((prev) => prev.filter((candidate) => !sameFileTab(candidate, tab)));
      if (key) {
        forgetFile(key);
        delete sourceModesRef.current[key];
      }
      if (
        activeSessionId === DEMO_MAIN_SESSION_ID &&
        sameFileTab(tab, { path: DEMO_OVERVIEW_ARTIFACT, source: "artifacts" })
      ) {
        setDemoOverviewLeading(false);
      }
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [activeSessionId, fileBuffersRef, fileTabs, forgetFile, forgetRightTab, projectId, rightTab, setDemoOverviewLeading, setFileTabs, showConfirmDialog, sourceModesRef],
  );

  const consumeFileLineScrollRequest = useCallback((tab: FileViewDef) => {
    if (tab.lineScrollRequest === undefined) return;
    setConsumedLine(tab.lineScrollRequest);
  }, [setConsumedLine]);
  return { openFileTab, openArtifactFileTab, openChatFile, closeFileTab, consumeFileLineScrollRequest };
}

export type FileTabs = ReturnType<typeof useFileTabs>;
