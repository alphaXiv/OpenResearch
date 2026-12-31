import type { ReactNode } from "react";
import type { Project } from "@/api/api";
import type { ArtifactsListing } from "@/api/api.gen";
import { FileViewer } from "@/components/files/FileViewer";
import type { OpenViewerFile } from "@/components/files/useFileLinks";
import { findArtifactEntry } from "@/utils/files/findArtifactEntry";
import { fileScrollKey, type FileViewDef } from "@/utils/workspaceTabs";
import type { useFileViews } from "./useFileViews";

export function FileTab({ file, project, sessionId, views, artifacts, remote, onOpenFile, onLineScrollRequestHandled, onEdit, actions }: {
  file: FileViewDef;
  project: Project;
  sessionId: string | null;
  views: ReturnType<typeof useFileViews>;
  artifacts: ArtifactsListing | null;
  remote: boolean;
  onOpenFile: OpenViewerFile;
  onLineScrollRequestHandled?: (request: number) => void;
  onEdit?: () => void;
  actions?: ReactNode;
}) {
  const inArtifacts = file.source === "artifacts";
  const entry = inArtifacts && artifacts ? findArtifactEntry(artifacts.entries, file.path) : null;
  return (
    <FileViewer
      {...views.viewerProps(file)}
      key={fileScrollKey(project.id, sessionId, file)}
      remote={remote}
      projectId={project.id}
      path={file.path}
      source={file.source ?? undefined}
      sessionId={inArtifacts ? sessionId ?? undefined : file.sessionId ?? undefined}
      gitRef={file.ref ?? undefined}
      line={file.line ?? undefined}
      branchLabel={inArtifacts || file.source === "abs" ? undefined : file.ref ?? file.branchLabel ?? project.baselineBranch}
      artifactVersion={entry ? `${entry.modifiedAt}:${entry.size}` : null}
      artifactEntries={inArtifacts ? artifacts?.entries : undefined}
      onOpenFile={onOpenFile}
      lineScrollRequest={file.lineScrollRequest}
      onLineScrollRequestHandled={() => {
        if (file.lineScrollRequest !== undefined) onLineScrollRequestHandled?.(file.lineScrollRequest);
      }}
      onEdit={onEdit}
      actions={actions}
    />
  );
}
