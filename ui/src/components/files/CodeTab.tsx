import { useWorkspace } from "@/hooks/useWorkspace";
import { useIsFetching, useQuery } from "@tanstack/react-query";

import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";

import { useCallback, useMemo } from "react";
import {
  githubBranchUrl,
  type Project,
} from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { BranchChanges } from "./BranchChanges";
import { CodeBrowserHeader, type CodeBrowserView } from "./CodeBrowserHeader";
import { buildTree, TreeLevel } from "./codeTree";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { CodeTabBody, CodeTabNote } from "@/components/layout/TabBody";

export type CodeView = CodeBrowserView;

export function CodeTab({
  projectId,
  project,
  experiment,
  view,
  toggled,
  onViewChange,
  onToggledChange,
  onOpenFile,
}: {
  projectId: string;
  project: Project;
  experiment: LocalExperiment;
  view: CodeView;
  toggled: ReadonlySet<string>;
  onViewChange: (view: CodeView) => void;
  onToggledChange: (toggled: ReadonlySet<string>) => void;
  onOpenFile: (
    path: string,
    sessionId: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
}) {
  const { getCodeTreeQuery, getSessionWorktreeQuery, getExperimentDiffQuery } = useWorkspace().queries;
  const { queryClient } = useWorkspace();

  const branch = experiment.branchName;
  const files = useQuery({ ...getCodeTreeQuery(projectId, { ref: branch }), enabled: view === "files", subscribed: view === "files" });
  const worktree = useQuery({ ...getSessionWorktreeQuery(experiment.chatSessionId ?? ""), enabled: view === "files" && Boolean(experiment.chatSessionId), subscribed: view === "files" && Boolean(experiment.chatSessionId) });
  const { data } = files;
  const error = files.error?.message;
  const loading = files.isFetching;
  const diffOptions = getExperimentDiffQuery(experiment.id);
  const changesLoading = useIsFetching({ queryKey: diffOptions.queryKey }) > 0;
  const editSessionId = worktree.data?.exists && worktree.data.branch === branch ? experiment.chatSessionId ?? undefined : undefined;
  const load = () => { void files.refetch(); };

  const tree = useMemo(() => (data ? buildTree(data.entries) : null), [data]);
  const refreshing = view === "files" ? loading : changesLoading;

  const toggle = useCallback(
    (path: string) => {
      const next = new Set(toggled);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      onToggledChange(next);
    },
    [toggled, onToggledChange],
  );

  return (
    <div className="code-tab flex flex-col h-full min-h-0">
      <CodeBrowserHeader
        view={view}
        onViewChange={onViewChange}
        branchLabel={branch}
        branchTitle={`Committed branch ${branch}`}
        githubHref={
          project.githubEnabled
            ? githubBranchUrl(project.githubOwner, project.githubRepo, branch)
            : undefined
        }
        githubTitle={m.a11y_open_branch_github({ branch: ltr(branch) })}
        refreshing={refreshing}
        onRefresh={() =>
          view === "files" ? load() : void queryClient.invalidateQueries(diffOptions)
        }
      />
      {view === "changes" ? (
        <BranchChanges
          key={experiment.id}
          experiment={experiment}
        />
      ) : (
        <>
          {data?.truncated && <CodeTabNote>{m.code_tab_listing_truncated()}</CodeTabNote>}
          {error && tree && <CodeTabNote>{m.code_tab_refresh_failed()} {ltr(error)}</CodeTabNote>}
          <CodeTabBody>
            {!tree ? (
              <CodeTabNote>
                {error ? m.common_failed_to_load({ error: ltr(error) }) : m.common_loading()}
              </CodeTabNote>
            ) : tree.dirs.size === 0 && tree.files.length === 0 ? (
              <CodeTabNote>{m.code_tab_no_files()}</CodeTabNote>
            ) : (
              <div data-keyboard-list className="file-tree py-1.5 px-0 text-sm">
                <TreeLevel
                  node={tree}
                  parentPath=""
                  depth={0}
                  toggled={toggled}
                  onToggle={toggle}
                  onOpenFile={(path, intent) =>
                    editSessionId
                      ? onOpenFile(path, editSessionId, undefined, intent)
                      : onOpenFile(path, undefined, branch, intent)
                  }
                />
              </div>
            )}
          </CodeTabBody>
        </>
      )}
    </div>
  );
}
