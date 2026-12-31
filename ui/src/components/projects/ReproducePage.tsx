import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useRouteContext } from "@tanstack/react-router";
import { useEffect, useRef } from "react";

import { m } from "@/paraglide/messages.js";

import { useRuntime } from "@/components/layout/RemoteRuntime";
import { RouteFailure, RoutePending } from "@/components/layout/routePages";
import { NewProjectDialog } from "./ProjectsHome";
import { showAlert } from "@/utils/showAlert";

const VERSION_SUFFIX = /([^-])v\d+$/;
const ARXIV_ID = /^\d{4}\.\d{4,5}(v\d+)?$|\//;

export function ReproducePage({ paperId }: { paperId: string | null }) {
  const { composers } = useWorkspace();
  const { showCustomDialog } = useWorkspace().dialogs;

  const { listProjectsQuery, getUiStateQuery, resolvePaperQuery } = useWorkspace().queries;

  const runtime = useRuntime();
  const navigate = useNavigate();
  const { queryClient } = useRouteContext({ from: "__root__" });
  const projectsQuery = useQuery(listProjectsQuery());
  const stateQuery = useQuery(getUiStateQuery());
  useQuery({ ...resolvePaperQuery(paperId ?? ""), enabled: Boolean(paperId) });
  const shownPaper = useRef<string | null>(null);
  const projects = projectsQuery.data;
  const state = stateQuery.data;
  const onboarding = projects?.length === 0 && state?.onboardingCompleted === false;
  useEffect(() => {
    if (!paperId || onboarding) void navigate({ to: "/", replace: true });
  }, [paperId, onboarding, navigate]);
  const error = projectsQuery.error ?? stateQuery.error;
  const retry = () => { void projectsQuery.refetch(); void stateQuery.refetch(); };
  useEffect(() => {
    if (!paperId || !projects || !state || onboarding || error || shownPaper.current === paperId) return;
    shownPaper.current = paperId;
    showCustomDialog({
      component: NewProjectDialog,
      props: {
        remote: runtime.kind === "ssh",
        preferredAgent: state.preferredAgent,
        initialPaperId: paperId,
        onCreated: (project, publicationError) => {
          if (project.paperId === paperId.replace(VERSION_SUFFIX, "$1")) {
            const title = queryClient.getQueryData(resolvePaperQuery(paperId).queryKey)?.title?.trim() || project.name;
            const source = ARXIV_ID.test(paperId) ? `arXiv:${paperId}` : `alphaxiv.org/abs/${paperId}`;
            composers.seedComposer(project.id, m.reproduce_paper_prompt({ title, source }));
          }
          void navigate({
            href: `/projects/${encodeURIComponent(project.id)}${publicationError ? "/settings/project" : ""}`,
            replace: true,
          });
          if (publicationError) showAlert(publicationError, "error");
        },
      },
      onConfirm: () => {},
      onCancel: () => { void navigate({ to: "/", replace: true }); },
    });
  }, [paperId, projects, state, onboarding, error, runtime.kind, navigate, queryClient, composers, showCustomDialog, resolvePaperQuery]);
  if (error) return <RouteFailure error={error} reset={retry} />;
  if (!paperId || !projects || !state || onboarding) return <RoutePending />;
  return <div className="app flex flex-col h-full bg-background" />;
}
