import type { Project } from "@/api/api";
import type { ArtifactsListing } from "@/api/api.gen";
import type { FileViewState } from "@/hooks/useFileViewState";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { fileScrollKey, type FileViewDef } from "@/utils/workspaceTabs";
import { findArtifactEntry } from "./ArtifactsTab";
import { FileViewer } from "./FileViewer";

function fileBranchLabel(tab: FileViewDef, baselineBranch?: string): string | undefined {
  if (tab.source === "artifacts" || tab.source === "abs") return undefined;
  return tab.ref ?? tab.branchLabel ?? baselineBranch;
}

export function FileViewerTab({ project, activeSessionId, fileTab, artifacts, files, remote, onOpenFile, onEdit, onLineScrollRequestHandled }: {
  project: Project;
  activeSessionId: string | null;
  fileTab: FileViewDef;
  artifacts: ArtifactsListing | null;
  files: FileViewState;
  remote: boolean;
  onOpenFile: (path: string, sessionId: string | undefined, ref: string | undefined, intent: TabOpenIntent) => void;
  onEdit: () => void;
  onLineScrollRequestHandled: () => void;
}) {
  const { id: projectId } = project;
  const {
    restoredFilesRef, intentionalFilesRef, sourceModesRef, fileScrollPositionsRef,
    setMetadataRevision, getFileBufferSession, recordScroll,
  } = files;
  const fileArtifactEntry = fileTab.source === "artifacts" && artifacts
    ? findArtifactEntry(artifacts.entries, fileTab.path)
    : null;
  const artifactVersion = fileArtifactEntry
    ? `${fileArtifactEntry.modifiedAt}:${fileArtifactEntry.size}`
    : null;

  return (
    <FileViewer
      remote={remote}
      restored={restoredFilesRef.current.has(fileScrollKey(projectId, activeSessionId, fileTab))}
      onRestoreActivated={() => {
        const key = fileScrollKey(projectId, activeSessionId, fileTab);
        restoredFilesRef.current.delete(key);
        intentionalFilesRef.current.add(key);
      }}
      showSource={sourceModesRef.current[fileScrollKey(projectId, activeSessionId, fileTab)] ?? false}
      onShowSourceChange={(showSource) => {
        sourceModesRef.current[fileScrollKey(projectId, activeSessionId, fileTab)] = showSource;
        setMetadataRevision((value) => value + 1);
      }}
      key={fileScrollKey(projectId, activeSessionId, fileTab)}
      projectId={projectId}
      path={fileTab.path}
      source={fileTab.source}
      sessionId={
        fileTab.source === "artifacts"
          ? (activeSessionId ?? undefined)
          : fileTab.sessionId
      }
      gitRef={fileTab.ref}
      line={fileTab.line}
      branchLabel={fileBranchLabel(fileTab, project.baselineBranch)}
      artifactVersion={artifactVersion}
      artifactEntries={fileTab.source === "artifacts" ? artifacts?.entries : undefined}
      bufferSession={getFileBufferSession(fileScrollKey(projectId, activeSessionId, fileTab))}
      onOpenFile={onOpenFile}
      scrollPosition={fileScrollPositionsRef.current.get(
        fileScrollKey(projectId, activeSessionId, fileTab),
      )}
      onScrollPositionChange={(position) => {
        fileScrollPositionsRef.current.set(
          fileScrollKey(projectId, activeSessionId, fileTab),
          position,
        );
        recordScroll();
      }}
      lineScrollRequest={fileTab.lineScrollRequest}
      onLineScrollRequestHandled={onLineScrollRequestHandled}
      onEdit={onEdit}
    />
  );
}
