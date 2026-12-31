import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutInitializeProjectGit, mutEnableProjectGithub, mutDisableProjectGithub } from "@/mutations/settings";
import { errorText } from "@/utils/errorText";

function syncErrorMessage(err: unknown) {
  const message = errorText(err);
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

export function useProjectGithubSync(projectId: string) {
  const workspace = useWorkspace();
  const { getProjectGitStatusQuery, repoAccessQuery, githubAccountQuery, githubOrganizationsQuery } = workspace.queries;

  const statusQuery = useQuery(getProjectGitStatusQuery(projectId));
  const status = statusQuery.data ?? null;
  const [saving, setSaving] = useState(false);
  const [actionError, setError] = useState<string | null>(null);
  const error = actionError ?? statusQuery.error?.message ?? null;
  const hasGithubRepository = Boolean(status?.github.owner && status.github.repo);
  const accessQuery = useQuery({
    ...repoAccessQuery(status?.github.owner ?? "", status?.github.repo ?? ""),
    enabled: hasGithubRepository && Boolean(status?.github.authenticated) && !status?.github.enabled,
  });
  const [ownerMenuOpen, setOwnerMenuOpen] = useState(false);
  const accountQuery = useQuery({ ...githubAccountQuery(), enabled: ownerMenuOpen });
  const organizationsQuery = useQuery({ ...githubOrganizationsQuery(), enabled: ownerMenuOpen });
  const githubLogin = accountQuery.data?.login ?? null;

  const showError = (err: unknown) => setError(errorText(err));
  const initialize = () => mutInitializeProjectGit.runWithOptions(workspace, projectId, { onError: showError });

  const enableSync = (owner?: string) => {
    setOwnerMenuOpen(false);
    setSaving(true);
    setError(null);
    mutEnableProjectGithub.runWithOptions(workspace, projectId, owner === githubLogin ? undefined : owner, {
      onError: (err) => setError(syncErrorMessage(err)),
      onSettled: () => setSaving(false),
    });
  };

  const disableSync = () => {
    setSaving(true);
    mutDisableProjectGithub.runWithOptions(workspace, projectId, { onError: showError, onSettled: () => setSaving(false) });
  };

  return {
    status,
    error: error && status ? syncErrorMessage(error) : error,
    saving,
    hasGithubRepository,
    checkingAccess: hasGithubRepository && !accessQuery.data && !accessQuery.error,
    accessQuery,
    ownerMenuOpen,
    setOwnerMenuOpen,
    accountQuery,
    organizationsQuery,
    initialize,
    enableSync,
    disableSync,
  };
}
