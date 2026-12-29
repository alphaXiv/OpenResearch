import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { useLocale } from "@/utils/locale";

export function useProjectData(projectId: string) {
  const {
    listProjectsQuery,
    getUiStateQuery,
    listExperimentsQuery,
    getProjectSettingsQuery,
    listRunsQuery,
    getArtifactsQuery,
  } = useWorkspace().queries;
  const locale = useLocale();
  const projectsQuery = useQuery(listProjectsQuery());
  const projects = projectsQuery.data ?? null;
  const uiStateQuery = useQuery(getUiStateQuery());
  const uiState = uiStateQuery.data ?? null;
  const failedStartupItems = [
    !projectsQuery.data && projectsQuery.error ? m.app_projects() : null,
    !uiStateQuery.data && uiStateQuery.error ? m.app_settings() : null,
  ].filter((item) => item !== null);
  const startupError = failedStartupItems.length
    ? m.app_startup_load_failed({ items: new Intl.ListFormat(locale).format(failedStartupItems) })
    : null;
  const projectSettingsQuery = useQuery(getProjectSettingsQuery(projectId));
  const projectSettings = projectSettingsQuery.data;
  const experimentsQuery = useQuery(listExperimentsQuery(projectId));
  const experiments = useMemo(() => experimentsQuery.data ?? [], [experimentsQuery.data]);
  const experimentDataReady = !experimentsQuery.isPending;
  const runsQuery = useQuery(listRunsQuery(projectId));
  const runs = useMemo(() => runsQuery.data ?? [], [runsQuery.data]);
  const runDataReady = !runsQuery.isPending;
  const artifactsQuery = useQuery(getArtifactsQuery(projectId));
  const artifacts = artifactsQuery.data ?? null;
  const refetchStartupData = () => {
    void projectsQuery.refetch();
    void uiStateQuery.refetch();
  };
  return {
    projects,
    uiState,
    startupError,
    refetchStartupData,
    projectSettingsQuery,
    projectSettings,
    experiments,
    experimentDataReady,
    runs,
    runDataReady,
    artifacts,
  };
}
