import { skipToken, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutSaveVercelSetup } from "@/mutations/settings";
import { errorText } from "@/utils/errorText";

const VERCEL_NEW_PROJECT = "openresearch";

export function useVercelSetup() {
  const workspace = useWorkspace();
  const { getVercelScopes } = workspace.api;
  const { getVercelSettingsQuery } = workspace.queries;

  const settingsQuery = useQuery(getVercelSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const [token, setToken] = useState("");
  const [pickedTeam, setPickedTeam] = useState<string | null>(null);
  const [pickedProject, setPickedProject] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const typedToken = useDebouncedValue(token.trim(), 400);

  const savedScopes = settings?.scopes ?? null;
  const lookup = typedToken || (pickedTeam && pickedTeam !== savedScopes?.teamId)
    ? { token: typedToken || null, teamId: pickedTeam }
    : null;
  const lookupQuery = useQuery({
    queryKey: workspace.workspaceKey("vercelScopes", lookup?.token, lookup?.teamId),
    queryFn: lookup ? () => getVercelScopes(lookup.token, lookup.teamId) : skipToken,
    retry: false,
    gcTime: 0,
  });
  const scopes = lookup ? lookupQuery.data ?? null : savedScopes;
  const lookupError = lookup ? lookupQuery.error?.message ?? null : settings?.error ?? null;
  const finding = lookup !== null && lookupQuery.isFetching;

  const teamId = pickedTeam ?? scopes?.teamId ?? null;
  const projects = scopes?.teamId === teamId ? scopes.projects : [];
  const hasDefaultProject = projects.some((project) => project.name === VERCEL_NEW_PROJECT);
  const savedProject = teamId === savedScopes?.teamId && projects.some((project) => project.id === settings?.projectId)
    ? settings?.projectId ?? null
    : null;
  const projectId = pickedProject
    ?? savedProject
    ?? projects.find((project) => project.name === VERCEL_NEW_PROJECT)?.id
    ?? "new";
  const projectChoices = [
    ...(hasDefaultProject ? [] : [{ id: "new", label: m.settings_vercel_new_project({ name: VERCEL_NEW_PROJECT }) }]),
    ...projects.map((project) => ({ id: project.id, label: project.name })),
  ];

  const locked = !!settings?.processEnv;
  const changed = !!typedToken || teamId !== savedScopes?.teamId || projectId !== settings?.projectId;
  const canSave = !locked && !saving && !finding && changed && !!scopes && !!teamId && (!!typedToken || !!settings?.maskedToken);

  function changeToken(value: string) {
    setToken(value);
    setPickedTeam(null);
    setPickedProject(null);
  }

  function pickTeam(id: string) {
    setPickedTeam(id);
    setPickedProject(null);
  }

  async function save() {
    if (!canSave || !teamId) return;
    setSaving(true);
    setSaveError(null);
    try {
      await mutSaveVercelSetup.runAsHeadlessPromise(workspace, {
        token: typedToken || null,
        teamId,
        projectId: projectId === "new" ? null : projectId,
        newProject: projectId === "new" ? VERCEL_NEW_PROJECT : null,
      }, {});
      setToken("");
      setPickedTeam(null);
      setPickedProject(null);
    } catch (err) {
      setSaveError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  return {
    settings,
    loadError: settingsQuery.error?.message ?? null,
    token,
    changeToken,
    scopes: { teams: scopes?.teams ?? null, finding, error: lookupError },
    teamId,
    pickTeam,
    projectId,
    projectChoices,
    pickProject: setPickedProject,
    locked,
    canSave,
    saving,
    saveError,
    save,
  };
}
