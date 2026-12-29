import type { AgentIcon, Commands, DataDirValidation, LitSourcesSettings, ReleaseChannel, RestartReq, RunBannerLevel, SetEnvVarReq, SetGitSettingsReq, UploadSkillReq } from "./api.gen";
import type { AgentSelection, UiEvent } from "./api";
import type { WorkspaceClient } from "./client";
import { OpenResearchAccountError, AlphaXivNotConnectedError } from "./apiErrors";
import type { Requests } from "./requests";
import type { GlobalWorkspace } from "@/utils/workspaceState";

export function createSettingsApi({ replaceWorkspace }: WorkspaceClient, { json, request, call }: Requests) {
  const getUiState = (signal?: AbortSignal) => call("settings.uiState.get", null, null, signal);

  const getModelFeed = (signal?: AbortSignal) => call("modelFeed", null, null, signal);

  const getAnnouncement = (signal?: AbortSignal) =>
    call("announcement.get", null, null, signal).then(({ announcement }) => announcement ?? null);

  const dismissAnnouncement = (id: string) => call("announcement.dismiss", null, { id });

  const saveGlobalWorkspace = (workspace: GlobalWorkspace, keepalive = false) =>
    request("settings.uiState.set", null, { workspace }, { keepalive }).then((r) => json(r, "settings.uiState.set"));

  const updateUiState = (body: {
    workspace?: GlobalWorkspace;
    tourCompleted?: boolean;
    preferredAgent?: AgentSelection;
    nestedDelegation?: boolean;
    opencodeFreeModels?: boolean;
    opencodeReviewModel?: string;
    favoriteModels?: string[];
    hiddenModels?: string[];
    hiddenAgents?: string[];
    modelSectionOrder?: string[];
    collapsedModelSections?: string[];
    runBanner?: RunBannerLevel;
    runWatching?: boolean;
    keepResearching?: boolean;
    seenNudges?: string[];
    machineIcon?: AgentIcon | null;
    machineNames?: Record<string, string>;
  }) => call("settings.uiState.set", null, body);

  const getUpdateStatus = (signal?: AbortSignal) => call("update.status", null, null, signal);

  const getPendingWork = (signal?: AbortSignal) => call("pendingWork.get", null, null, signal);

  const getBuildNotes = (signal?: AbortSignal) => call("update.notes", null, null, signal);

  const applyUpdate = () => call("update.apply", null, null);

  const restartApp = (stop: RestartReq) => call("update.restart", null, stop);

  const setAutoUpdate = (enabled: boolean) => call("update.auto", null, { enabled });

  const setReleaseChannel = (channel: ReleaseChannel) => call("update.channel", null, { channel });

  const installCli = (force = false) => call("update.installCli", null, { force });

  const getEnvVars = (projectId?: string, signal?: AbortSignal) =>
    call("settings.env.get", null, { projectId }, signal);

  const setEnvVar = (change: SetEnvVarReq) => call("settings.env.set", null, change);

  const deleteEnvVar = (key: string, projectId?: string) => call("settings.env.delete", { key }, { projectId });

  const getDataDir = (signal?: AbortSignal) => call("settings.dataDir.get", null, null, signal);

  const validateDataDir = (path: string): Promise<DataDirValidation> => call("settings.dataDir.validate", null, { path });

  const setDataDir = (path: string) =>
    call("settings.dataDir.set", null, { path }).then((result) => { replaceWorkspace(); return result; });

  const moveDataDir = (path: string) =>
    call("settings.dataDir.move", null, { path });
  const getOpenResearchAccount = async (signal?: AbortSignal) => {
    const result = await call("account.openresearch", null, null, signal);
    if ("failure" in result) throw new OpenResearchAccountError(result.failure.kind, result.failure.apiUrl, result.failure.status ?? null);
    return result;
  };

  async function alphaXiv<K extends "alphaxiv.me" | "alphaxiv.folders" | "alphaxiv.papers">(name: K, input: Commands[K]["input"], signal?: AbortSignal) {
    const response = await request(name, null, input, { signal });
    if (response.status === 401) throw new AlphaXivNotConnectedError();
    return json(response, name);
  }
  const getAlphaXivMe = (signal?: AbortSignal) => alphaXiv("alphaxiv.me", null, signal);
  const getAlphaXivFolders = (signal?: AbortSignal) => alphaXiv("alphaxiv.folders", null, signal);
  const getAlphaXivPapers = (folder: string | null, cursor: string | null, search?: string, signal?: AbortSignal) =>
    alphaXiv("alphaxiv.papers", { folder: folder || null, cursor: cursor || null, search: search || null }, signal);

  const logoutOpenResearch = () => call("account.openresearch.logout", null, null);
  const getGitSettings = () => call("settings.git.get", null, null);

  const saveGitSettings = (body: SetGitSettingsReq) => call("settings.git.set", null, body);

  const getLitSources = (signal?: AbortSignal) => call("settings.litSources.get", null, null, signal);

  const setLitSources = (body: LitSourcesSettings) => call("settings.litSources.set", null, body);

  const getProjectDefaults = (signal?: AbortSignal) => call("settings.projects.get", null, null, signal);

  const setProjectDefaults = (
    githubForNewProjects: boolean,
    githubDefaultPromptSeen?: boolean,
  ) =>
    call("settings.projects.set", null, {
      githubForNewProjects,
      ...(githubDefaultPromptSeen === undefined ? {} : { githubDefaultPromptSeen }),
    });

  const getTelemetry = (signal?: AbortSignal) => call("settings.telemetry.get", null, null, signal);

  const getBugReports = (signal?: AbortSignal) => call("settings.bugReports.get", null, null, signal);

  const setBugReports = (linear: boolean) => call("settings.bugReports.set", null, { linear });

  const setTelemetry = (enabled: boolean) => call("settings.telemetry.set", null, { enabled });

  const captureUiEvent = (event: UiEvent): void => {
    void call("telemetry.event", null, event).catch(() => {});
  };

  const reportLocale = (locale: string, signal?: AbortSignal) => call("telemetry.locale", null, { locale }, signal);

  const getSkills = (signal?: AbortSignal, harness?: string, projectId?: string) =>
    call("skills.list", null, { harness: harness || null, project: projectId || null }, signal);

  const getSkillContent = (name: string, projectId?: string, signal?: AbortSignal, harness?: string | null) =>
    call("skills.get", { name }, { project: projectId || null, harness: harness || null }, signal).then((r) => r.content);

  const listLatexTemplates = (signal?: AbortSignal) =>
    call("latexTemplates.list", null, null, signal).then((r) => r.templates);

  const uploadLatexTemplate = (body: UploadSkillReq) =>
    call("latexTemplates.upload", null, body).then((r) => r.template);

  const deleteLatexTemplate = (name: string) =>
    call("latexTemplates.delete", null, { name });

  const listUserSkills = (signal?: AbortSignal) =>
    call("userSkills.list", null, null, signal);

  const uploadUserSkill = (req: UploadSkillReq) =>
    call("userSkills.upload", null, req).then((r) => r.skill);

  const deleteUserSkill = (name: string) =>
    call("userSkills.delete", null, { name });

  const getUserSkillContent = (name: string) =>
    call("userSkills.get", { name }, null).then((r) => r.content);

  const getInstructions = (signal?: AbortSignal) => call("settings.instructions.get", null, null, signal);

  const saveInstructions = (content: string, baseVersion: string) =>
    call("settings.instructions.save", null, { content, baseVersion });

  const updateUserSkill = (name: string, content: string) =>
    call("userSkills.update", { name }, { content }).then((r) => r.skill);

  return {
    getUiState,
    saveGlobalWorkspace,
    updateUiState,
    getUpdateStatus,
    getPendingWork,
    getBuildNotes,
    applyUpdate,
    restartApp,
    setAutoUpdate,
    setReleaseChannel,
    installCli,
    getEnvVars,
    setEnvVar,
    deleteEnvVar,
    getDataDir,
    validateDataDir,
    setDataDir,
    moveDataDir,
    getOpenResearchAccount,
    getAlphaXivMe,
    getAlphaXivFolders,
    getAlphaXivPapers,
    logoutOpenResearch,
    getGitSettings,
    saveGitSettings,
    getLitSources,
    setLitSources,
    getProjectDefaults,
    setProjectDefaults,
    getTelemetry,
    setTelemetry,
    getBugReports,
    setBugReports,
    captureUiEvent,
    reportLocale,
    getSkills,
    getSkillContent,
    listLatexTemplates,
    uploadLatexTemplate,
    deleteLatexTemplate,
    listUserSkills,
    uploadUserSkill,
    deleteUserSkill,
    getUserSkillContent,
    updateUserSkill,
    getInstructions,
    saveInstructions,
    getModelFeed,
    getAnnouncement,
    dismissAnnouncement,
  };
}
