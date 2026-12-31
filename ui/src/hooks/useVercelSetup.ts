import { skipToken, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useAction } from "@/hooks/useAction";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutSaveVercelSetup } from "@/mutations/settings";

const VERCEL_NEW_PROJECT = "openresearch";

export function useVercelSetup() {
  const workspace = useWorkspace();
  const { call } = workspace;

  const settingsQuery = useQuery(workspace.queries.getVercelSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const [token, setToken] = useState("");
  const [pickedTeam, setPickedTeam] = useState<string | null>(null);
  const [pickedProject, setPickedProject] = useState<string | null>(null);
  const { busy, error: saveError, run } = useAction();
  const saving = busy !== null;
  const typedToken = useDebouncedValue(token.trim(), 400);

  const savedScopes = settings?.scopes ?? null;
  const lookup = typedToken || (pickedTeam && pickedTeam !== savedScopes?.teamId)
    ? { token: typedToken || null, teamId: pickedTeam }
    : null;
  const lookupQuery = useQuery({
    queryKey: workspace.workspaceKey("vercelScopes", lookup?.token, lookup?.teamId),
    queryFn: lookup ? () => call("settings.vercelScopes", null, { token: lookup.token, teamId: lookup.teamId }) : skipToken,
    retry: false,
    gcTime: 0,
  });
  const scopes = lookup ? lookupQuery.data ?? null : savedScopes;
  const lookupError = lookup ? lookupQuery.error?.message ?? null : settings?.error ?? null;
  const finding = lookup !== null && lookupQuery.isFetching;

  const teamId = pickedTeam ?? scopes?.teamId ?? null;
  const projects = scopes?.teamId === teamId ? scopes.projects : [];
  const defaultProject = projects.find((project) => project.name === VERCEL_NEW_PROJECT);
  const savedProject = teamId === savedScopes?.teamId && projects.some((project) => project.id === settings?.projectId)
    ? settings?.projectId ?? null
    : null;
  const projectId = pickedProject ?? savedProject ?? defaultProject?.id ?? "new";
  const projectChoices = [
    ...(defaultProject ? [] : [{ id: "new", label: m.settings_vercel_new_project({ name: VERCEL_NEW_PROJECT }) }]),
    ...projects.map((project) => ({ id: project.id, label: project.name })),
  ];

  const changed = !!typedToken || teamId !== savedScopes?.teamId || projectId !== settings?.projectId;
  const canSave = !settings?.processEnv && !saving && !finding && changed && !!scopes && !!teamId && (!!typedToken || !!settings?.maskedToken);

  function pickTeam(id: string | null) {
    setPickedTeam(id);
    setPickedProject(null);
  }

  function changeToken(value: string) {
    setToken(value);
    pickTeam(null);
  }

  async function save() {
    if (!canSave || !teamId) return;
    await run("save", async () => {
      await mutSaveVercelSetup.runAsHeadlessPromise(workspace, {
        token: typedToken || null,
        teamId,
        projectId: projectId === "new" ? null : projectId,
        newProject: projectId === "new" ? VERCEL_NEW_PROJECT : null,
      }, {});
      changeToken("");
    });
  }

  return { settings, loadError: settingsQuery.error?.message, token, changeToken, scopes, lookupError, finding, teamId, pickTeam, projectId, projectChoices, pickProject: setPickedProject, canSave, saving, saveError, save };
}
