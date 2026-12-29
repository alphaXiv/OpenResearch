import type { Project, Run } from "@/api/api";
import type { ArtifactsListing, LocalExperiment } from "@/api/api.gen";
import { ArtifactsTab } from "@/components/files/ArtifactsTab";
import { CodeTab } from "@/components/files/CodeTab";
import { FileViewerTab } from "@/components/files/FileViewerTab";
import { WorktreeTab } from "@/components/files/WorktreeTab";
import { DetailDrawer } from "@/components/runs/DetailDrawer";
import type { ContentTabs } from "@/hooks/useContentTabs";
import type { FileTabs } from "@/hooks/useFileTabs";
import type { FileViewState } from "@/hooks/useFileViewState";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import { fileScrollKey, type CodeTabDef, type RightTab } from "@/utils/workspaceTabs";
import { TabBody } from "./TabBody";

export function ProjectTabContent({ project: activeProject, activeSessionId, remote, rightTab, tabs, contentTabs, fileTabs, files, artifacts, experiments, runs, tabExperiment, selectedRunId, setSelectedRunId, codeTab, codeExperiment }: {
  project: Project;
  activeSessionId: string | null;
  remote: boolean;
  rightTab: RightTab;
  tabs: RightPaneTabs;
  contentTabs: ContentTabs;
  fileTabs: FileTabs;
  files: FileViewState;
  artifacts: ArtifactsListing | null;
  experiments: LocalExperiment[];
  runs: Run[];
  tabExperiment: LocalExperiment | null;
  selectedRunId: string | null;
  setSelectedRunId: (runId: string | null) => void;
  codeTab: CodeTabDef | null;
  codeExperiment: LocalExperiment | null;
}) {
  const { id: projectId } = activeProject;
  const { filesView, setFilesView, filesToggled, setFilesToggled, openFromRightTab, promoteRightTab, openLogSeek, takeLogSeek } = tabs;
  const { openExperimentTab, openCodeTabForExperiment, updateCodeTab } = contentTabs;
  const { openFileTab, openArtifactFileTab, openChatFile, consumeFileLineScrollRequest } = fileTabs;
  const { fileBuffersRef } = files;
  const expTab =
    typeof rightTab === "object" && "id" in rightTab ? rightTab : null;
  const fileTab = typeof rightTab === "object" && "path" in rightTab ? rightTab : null;

  return rightTab === "artifacts" ? (
    <TabBody>
      <ArtifactsTab
        key={activeProject.id}
        project={activeProject}
        artifacts={artifacts}
        onOpenFile={openArtifactFileTab}
        remote={remote}
        canRenameFile={(path) => !fileBuffersRef.current.get(
          fileScrollKey(activeProject.id, activeSessionId, { path, source: "artifacts" }),
        )?.needsProtection}
      />
    </TabBody>
  ) : rightTab === "files" ? (
    <TabBody>
      <WorktreeTab
        key={`files:${activeSessionId ?? `project:${activeProject.id}`}`}
        sessionId={activeSessionId ?? undefined}
        project={activeProject}
        view={filesView}
        toggled={filesToggled}
        onViewChange={setFilesView}
        onToggledChange={setFilesToggled}
        remote={remote}
        canRenameFile={(path) => !fileBuffersRef.current.get(
          fileScrollKey(activeProject.id, activeSessionId, {
            path,
            source: "repo",
            sessionId: activeSessionId ?? undefined,
          }),
        )?.needsProtection}
        onOpenFile={(path, sessionId, ref, intent) =>
          openFileTab(
            path,
            sessionId,
            ref,
            undefined,
            undefined,
            undefined,
            intent,
          )
        }
      />
    </TabBody>
  ) : fileTab ? (
    <TabBody>
      <FileViewerTab
        project={activeProject}
        activeSessionId={activeSessionId}
        fileTab={fileTab}
        artifacts={artifacts}
        files={files}
        remote={remote}
        onOpenFile={(path, sessionId, ref, intent) =>
          openFromRightTab(fileTab, () =>
            openFileTab(
              path,
              sessionId,
              ref,
              undefined,
              undefined,
              undefined,
              intent,
            ),
          )
        }
        onLineScrollRequestHandled={() => consumeFileLineScrollRequest(fileTab)}
        onEdit={() => promoteRightTab(fileTab)}
      />
    </TabBody>
  ) : codeTab ? (
    <TabBody>
      {codeExperiment && (
        <CodeTab
          key={`code:${codeTab.branch}`}
          projectId={projectId}
          project={activeProject}
          experiment={codeExperiment}
          view={codeTab.view}
          toggled={codeTab.toggled}
          onViewChange={(view) => updateCodeTab(codeTab, { view })}
          onToggledChange={(toggled) => updateCodeTab(codeTab, { toggled })}
          onOpenFile={(path, sessionId, ref, intent) =>
            openFromRightTab(codeTab, () =>
              openFileTab(
                path,
                sessionId,
                ref,
                undefined,
                undefined,
                codeExperiment.branchName,
                intent,
              ),
            )
          }
        />
      )}
    </TabBody>
  ) : (
    <TabBody>
      {expTab && tabExperiment && (
        <DetailDrawer
          key={`${expTab.id}:${expTab.view}`}
          experiment={tabExperiment}
          experiments={experiments}
          onOpenExperiment={(id, intent) =>
            openFromRightTab(expTab, () => openExperimentTab(id, "overview", intent))
          }
          onOpenFile={(path, sessionId, line, exp, ref, intent) =>
            openFromRightTab(expTab, () =>
              openChatFile(path, sessionId ?? undefined, line, exp, ref, intent),
            )
          }
          project={activeProject}
          view={expTab.view}
          runs={runs}
          selectedRunId={selectedRunId}
          onSelectRun={setSelectedRunId}
          logSeek={openLogSeek}
          onLogSeekTaken={takeLogSeek}
          parentExperiment={
            experiments.find(
              (experiment) => experiment.id === tabExperiment.parentExperimentId,
            ) ?? null
          }
          onOpenView={(view, runId, intent) => {
            if (view !== expTab.view) promoteRightTab(expTab);
            openExperimentTab(tabExperiment.id, view, intent, runId);
          }}
          onOpenCode={(view, intent) =>
            openFromRightTab(expTab, () =>
              openCodeTabForExperiment(
                tabExperiment.id,
                tabExperiment.branchName,
                view,
                intent,
              ),
            )
          }
        />
      )}
    </TabBody>
  );
}
