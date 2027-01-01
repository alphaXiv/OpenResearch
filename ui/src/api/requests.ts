import { fillPath } from "./apiPath";
import { commands, type Routes, type Commands } from "./api.gen";
import { ConnectionLostError, isUnreachable, type WorkspaceClient } from "./client";
import { FileChangedError, RejectedResponseError, LookTooSoonError, UnlistedError, FieldErrors } from "./apiErrors";
import type { WorkspaceInvalidation } from "@/queries/invalidation";
import { isRecord } from "@/utils/workspaceState";

const isFieldErrors = (value: unknown): value is Record<string, string[]> =>
  isRecord(value) && Object.values(value).every((errors) => Array.isArray(errors));

export function createRequests(client: WorkspaceClient, { invalidateWrite }: WorkspaceInvalidation) {
  const { workspaceScope, isCurrentScope, request: fetch } = client;

  async function refuse(res: Response): Promise<never> {
    const text = await res.text().catch(() => "");
    let message = text;
    try {
      const parsed: unknown = JSON.parse(text);
      if (isRecord(parsed) && typeof parsed.error === "string") {
        message = parsed.error;
        if (res.status === 409 && parsed.code === "fileChanged")
          throw new FileChangedError(message, typeof parsed.currentVersion === "string" ? parsed.currentVersion : null, parsed.exists === true);
        if (res.status === 409 && typeof parsed.notBefore === "number") throw new LookTooSoonError(message, parsed.notBefore);
        if (res.status === 400 && typeof parsed.code === "string" && parsed.code !== "fileChanged") throw new UnlistedError(message, parsed.code);
        if (res.status === 400 && isFieldErrors(parsed.fields)) throw new FieldErrors(message, parsed.fields);
      }
    } catch (error) {
      if (error instanceof FileChangedError || error instanceof RejectedResponseError) throw error;
    }
    const ErrorType = isUnreachable(res) ? ConnectionLostError
      : res.status >= 400 && res.status < 500 ? RejectedResponseError : Error;
    throw new ErrorType(message || `HTTP ${res.status}`);
  }

  async function read(res: Response): Promise<unknown> {
    if (!res.ok) return refuse(res);
    const data: unknown = await res.json();
    if (!isCurrentScope(workspaceScope()))
      throw new DOMException("Workspace changed", "AbortError");
    return data;
  }

  function json<K extends keyof Commands>(res: Response, command: K): Promise<Commands[K]["output"]>;
  function json<K extends keyof Routes>(res: Response, route: K): Promise<Routes[K]["output"]>;
  function json(res: Response): Promise<unknown> {
    return read(res);
  }

  async function write(
    url: string,
    init: RequestInit,
    invalidate?: (scope: ReturnType<typeof workspaceScope>) => void,
  ): Promise<Response> {
    const scope = workspaceScope();
    const response = await fetch(url, init);
    if (!isCurrentScope(scope)) throw new DOMException("Workspace changed", "AbortError");
    if (response.ok || response.status === 409) invalidate?.(scope);
    return response;
  }
  const writeJson = (method: string, url: string, body?: unknown, invalidate?: (scope: ReturnType<typeof workspaceScope>) => void) =>
    write(url, {
      method,
      headers: body === undefined ? {} : { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    }, invalidate);

  function request<K extends keyof typeof commands>(
    name: K,
    params: Commands[K]["params"],
    input: Commands[K]["input"],
    init: { signal?: AbortSignal; keepalive?: boolean } = {},
  ): Promise<Response> {
    const { method, path: template, query: inQuery = false }: { method: string; path: string; query?: boolean } = commands[name];
    const path = fillPath(template, params);
    const invalidate = (scope: ReturnType<typeof workspaceScope>) => invalidateWrite(name, params, scope);
    if (inQuery || method === "GET" || method === "DELETE") {
      const query = new URLSearchParams();
      for (const [key, value] of Object.entries<unknown>(input ?? {})) {
        if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") query.set(key, String(value));
      }
      const target = query.size ? `${path}?${query}` : path;
      if (method === "GET") return fetch(target, { signal: init.signal });
      return write(target, { method, ...init }, invalidate);
    }
    return write(path, {
      method,
      ...init,
      headers: input === null ? {} : { "content-type": "application/json" },
      body: input === null ? undefined : JSON.stringify(input),
    }, invalidate);
  }

  const call = <K extends keyof typeof commands>(
    name: K,
    params: Commands[K]["params"],
    input: Commands[K]["input"],
    signal?: AbortSignal,
  ) => request(name, params, input, { signal }).then((r) => json(r, name));

  return { refuse, read, json, write, writeJson, request, call };
}

export type Requests = ReturnType<typeof createRequests>;
