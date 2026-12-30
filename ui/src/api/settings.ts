import type { Commands } from "./api.gen";
import type { UiEvent } from "./api";
import { OpenResearchAccountError, AlphaXivNotConnectedError } from "./apiErrors";
import type { Requests } from "./requests";
import type { GlobalWorkspace } from "@/utils/workspaceState";

export function createSettingsApi({ json, request, call }: Requests) {
  const saveGlobalWorkspace = (workspace: GlobalWorkspace, keepalive = false) =>
    request("settings.uiState.set", null, { workspace }, { keepalive }).then((r) => json(r, "settings.uiState.set"));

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

  const captureUiEvent = (event: UiEvent): void => {
    void call("telemetry.event", null, event).catch(() => {});
  };

  return {
    saveGlobalWorkspace,
    getOpenResearchAccount,
    getAlphaXivMe,
    getAlphaXivFolders,
    getAlphaXivPapers,
    captureUiEvent,
  };
}
