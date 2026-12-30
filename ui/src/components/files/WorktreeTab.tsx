import { useWorkspace } from "@/hooks/useWorkspace";

import { FolderOpen } from "lucide-react";
import { WorkspaceEmptyState } from "@/components/layout/WorkspaceEmptyState";
import { isImmutableQuery } from "@/queries/invalidation";
import { mutManageProjectFile } from "@/mutations/files";
import { useQuery } from "@tanstack/react-query";

import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { githubBranchUrl, type FileAction, type Project } from "@/api/api";

import { CodeBrowserHeader, type CodeBrowserView } from "./CodeBrowserHeader";
import { buildTree, TreeLevel } from "./codeTree";
import { GitDiffExplorer, TruncatedDiffNotice } from "./GitDiff";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { CodeTabBody, CodeTabNote } from "@/components/layout/TabBody";
import {
  FileContextMenu,
  copyFilePath,
  fileContextMenuTarget,
  type FileContextMenuTarget,
} from "./FileTreeActions";
import { showAlert } from "@/utils/showAlert";

export type WorktreeView = CodeBrowserView;

export function WorktreeTab({
  sessionId,
  project,
  view,
  toggled,
  onViewChange,
  onToggledChange,
  onOpenFile,
  canRenameFile,
  remote = false,
}: {
  sessionId?: string;
  project: Project;
  remote?: boolean;
  view: WorktreeView;
  toggled: ReadonlySet<string>;
  onViewChange: (view: WorktreeView) => void;
  onToggledChange: (toggled: ReadonlySet<string>) => void;
  onOpenFile: (
    path: string,
    sessionId: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  canRenameFile: (path: string) => boolean;
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;

  const { listChatSessionsQuery, getSessionWorktreeQuery, getCodeTreeQuery } = useWorkspace().queries;
  const workspace = useWorkspace();
  const { queryClient, workspaceKey } = workspace;
  const { revealFileInManager } = workspace.api;

  const projectId = project.id;
  const sessions = useQuery(listChatSessionsQuery(projectId));
  const busy = sessions.data?.some((session) => session.id === sessionId && session.busy) ?? false;
  const worktree = useQuery({ ...getSessionWorktreeQuery(sessionId ?? ""), enabled: Boolean(sessionId), refetchInterval: busy ? 5_000 : false });
  const wt = worktree.data;
  const source = sessionId && wt?.exists ? { sessionId } : { ref: project.baselineBranch };
  const files = useQuery({ ...getCodeTreeQuery(projectId, source), enabled: !sessionId || worktree.isSuccess, refetchInterval: busy ? 5_000 : false });
  const tree = files.data;
  const error = (worktree.error ?? files.error)?.message;
  const loading = worktree.isFetching || files.isFetching;
  const [contextMenu, setContextMenu] = useState<FileContextMenuTarget | null>(null);
  const [renamingPath, setRenamingPath] = useState<string | null>(null);
  const load = useCallback(() => {
    if (sessionId) void queryClient.invalidateQueries(getSessionWorktreeQuery(sessionId));
    void queryClient.invalidateQueries({ queryKey: workspaceKey("getCodeTree", projectId), predicate: (query) => !isImmutableQuery(query) });
  }, [sessionId, projectId, queryClient, workspaceKey, getSessionWorktreeQuery]);
  const wasBusy = useRef(busy);
  useEffect(() => {
    if (wasBusy.current && !busy) load();
    wasBusy.current = busy;
  }, [busy, load]);

  const filesTree = useMemo(() => (tree ? buildTree(tree.entries) : null), [tree]);

  const toggle = useCallback(
    (path: string) => {
      const next = new Set(toggled);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      onToggledChange(next);
    },
    [toggled, onToggledChange],
  );

  const liveWorktree = sessionId && wt?.exists ? wt : null;
  const checkedOut =
    liveWorktree?.branch ??
    (liveWorktree?.baselineBranch ? m.worktree_detached_at({ branch: ltr(liveWorktree.baselineBranch) }) : m.settings_detached());
  const fileCount = liveWorktree?.files.length ?? 0;
  const branchChip = liveWorktree
    ? m.worktree_current({ branch: ltr(`${checkedOut}${fileCount > 0 ? "*" : ""}`) })
    : m.worktree_default_branch({ branch: ltr(project.baselineBranch) });
  const githubBranch = liveWorktree ? liveWorktree.branch : project.baselineBranch;
  const openFile = (path: string, intent: TabOpenIntent) =>
    liveWorktree
      ? onOpenFile(path, sessionId, undefined, intent)
      : onOpenFile(path, undefined, project.baselineBranch, intent);
  const canManageFiles = tree?.root === "worktree";
  const manage = (path: string, action: FileAction) => mutManageProjectFile.run(workspace, projectId, sessionId, path, action);
  const copyPath = (path: string) => {
    const root = tree?.path ?? project.repoPath;
    copyFilePath(root, path);
  };
  const reveal = async (path: string) => {
    try {
      await revealFileInManager(projectId, path, { sessionId });
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };

  return (
    <div className="code-tab flex flex-col h-full min-h-0 wt-tab">
      <CodeBrowserHeader
        view={liveWorktree ? view : "files"}
        onViewChange={onViewChange}
        showViewToggle={Boolean(liveWorktree)}
        branchLabel={branchChip}
        branchTitle={branchChip}
        githubHref={
          project.githubEnabled && githubBranch
            ? githubBranchUrl(project.githubOwner, project.githubRepo, githubBranch)
            : undefined
        }
        githubTitle={githubBranch ? m.a11y_open_branch_github({ branch: ltr(githubBranch) }) : undefined}
        refreshing={loading}
        onRefresh={load}
      />
      {error && (wt || tree) && <CodeTabNote>{m.worktree_tab_refresh_failed()} {ltr(error)}</CodeTabNote>}
      {!tree || (sessionId && !wt) ? (
        <CodeTabBody>
          <CodeTabNote>{error ? m.common_failed_to_load({ error: ltr(error) }) : m.common_loading()}</CodeTabNote>
        </CodeTabBody>
      ) : liveWorktree && view === "changes" ? (
        <CodeTabBody className="wt-changes px-4 pb-6 pt-0 [&_>_:first-child]:mt-3.5">
          {fileCount === 0 ? (
            <div className="changes-note text-sm text-muted">{m.worktree_tab_no_changes_yet()}</div>
          ) : (
            <>
              {liveWorktree.diff.truncated && (
                <TruncatedDiffNotice
                  bytesRead={liveWorktree.diff.bytesRead}
                  byteLimit={liveWorktree.diff.byteLimit}
                />
              )}
              <GitDiffExplorer
                diff={liveWorktree.diff.diff}
                partial={liveWorktree.diff.truncated}
              />
            </>
          )}
        </CodeTabBody>
      ) : (
        <CodeTabBody>
          {tree.truncated && (
            <CodeTabNote>{m.worktree_tab_listing_truncated()}</CodeTabNote>
          )}
          {!filesTree ? (
            <CodeTabNote>{m.worktree_tab_loading()}</CodeTabNote>
          ) : filesTree.dirs.size === 0 && filesTree.files.length === 0 ? (
            <WorkspaceEmptyState
              icon={FolderOpen}
              title={m.worktree_tab_no_files()}
              description={m.files_empty_description()}
            />
          ) : (
            <div data-keyboard-list className="file-tree py-1.5 px-0 text-sm">
              <TreeLevel
                node={filesTree}
                parentPath=""
                depth={0}
                toggled={toggled}
                onToggle={toggle}
                onOpenFile={openFile}
                renamingPath={renamingPath}
                onContextMenu={(event, path) => {
                  setContextMenu(fileContextMenuTarget(event, path));
                }}
                onRename={(path, name) => {
                  setRenamingPath(null);
                  manage(path, { action: "rename", newName: name });
                }}
                onCancelRename={() => setRenamingPath(null)}
              />
            </div>
          )}
        </CodeTabBody>
      )}
      {contextMenu && (
        <FileContextMenu
          target={contextMenu}
          onOpen={() => openFile(contextMenu.path, "keepOpen")}
          onReveal={canManageFiles && !remote
            ? () => void reveal(contextMenu.path)
            : undefined}
          onRename={canManageFiles && canRenameFile(contextMenu.path)
            ? () => setRenamingPath(contextMenu.path)
            : undefined}
          onDuplicate={canManageFiles
            ? () => manage(contextMenu.path, { action: "duplicate" })
            : undefined}
          onCopyPath={() => copyPath(contextMenu.path)}
          onDelete={canManageFiles
            ? () => {
              showConfirmDialog({
                title: m.chat_panel_delete(),
                description: m.file_tree_delete_confirm({ path: ltr(contextMenu.path) }),
                destructive: true,
                confirmLabel: m.chat_panel_delete(),
                onConfirm: async () => {
                  await mutManageProjectFile.runAsHeadlessPromise(workspace, projectId, sessionId, contextMenu.path, { action: "delete" }, {});
                },
                onCancel: "close",
              });
            }
            : undefined}
          onClose={() => setContextMenu(null)}
        />
      )}
    </div>
  );
}
