import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutInitializeProjectGit, mutEnableProjectGithub, mutDisableProjectGithub } from "@/mutations/settings";

function syncErrorMessage(err: unknown) {
  const message = err instanceof Error ? err.message : String(err);
  if (message.startsWith("GitHub denied repository creation")) {
    return message;
  }
  if (message.toLowerCase().includes("archived")) {
    return m.settings_github_archived_error();
  }
  if (message.includes("(fetch first)") || message.includes("non-fast-forward")) {
    return m.settings_github_fetch_first_error();
  }
  if (message.includes("403") || message.toLowerCase().includes("permission denied")) {
    return m.settings_github_permission_error();
  }
  return message;
}

export function useProjectGithubSync(projectId: string, choosingOwner: boolean) {
  const workspace = useWorkspace();
  const {
    getProjectGitStatusQuery,
    repoAccessQuery,
    githubAccountQuery,
    githubOrganizationsQuery,
  } = workspace.queries;

  const statusQuery = useQuery(getProjectGitStatusQuery(projectId));
  const status = statusQuery.data ?? null;
  const [saving, setSaving] = useState(false);
  const [actionError, setError] = useState<string | null>(null);
  const error = actionError ?? statusQuery.error?.message ?? null;
  const hasRepository = Boolean(status?.github.owner && status.github.repo);
  const accessQuery = useQuery({
    ...repoAccessQuery(status?.github.owner ?? "", status?.github.repo ?? ""),
    enabled: hasRepository && Boolean(status?.github.authenticated) && !status?.github.enabled,
  });
  const accountQuery = useQuery({ ...githubAccountQuery(), enabled: choosingOwner });
  const organizationsQuery = useQuery({ ...githubOrganizationsQuery(), enabled: choosingOwner });
  const githubLogin = accountQuery.data?.login ?? null;

  const showError = (err: unknown) => setError(err instanceof Error ? err.message : String(err));

  const initialize = () => mutInitializeProjectGit.runWithOptions(workspace, projectId, { onError: showError });

  const enable = (owner?: string) => {
    setSaving(true);
    setError(null);
    mutEnableProjectGithub.runWithOptions(workspace, projectId, owner === githubLogin ? undefined : owner, {
      onError: (err) => setError(syncErrorMessage(err)),
      onSettled: () => setSaving(false),
    });
  };

  const disable = () => {
    setSaving(true);
    mutDisableProjectGithub.runWithOptions(workspace, projectId, {
      onError: showError,
      onSettled: () => setSaving(false),
    });
  };

  return {
    status,
    error: error && status ? syncErrorMessage(error) : error,
    saving,
    hasRepository,
    access: {
      checking: hasRepository && !accessQuery.data && !accessQuery.error,
      canResume: hasRepository && Boolean(accessQuery.data?.canPush),
      error: accessQuery.error,
      retry: () => void accessQuery.refetch(),
    },
    owners: {
      names: [
        ...(githubLogin ? [githubLogin] : []),
        ...(organizationsQuery.data?.organizations ?? []),
      ],
      loading: accountQuery.isFetching || organizationsQuery.isFetching,
      error: accountQuery.error?.message ?? organizationsQuery.error?.message
        ?? (!githubLogin && !accountQuery.isFetching ? m.settings_github_account_unavailable() : null),
      retry: () => { void accountQuery.refetch(); void organizationsQuery.refetch(); },
    },
    initialize,
    enable,
    disable,
  };
}
