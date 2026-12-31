import { routePath } from "./apiPath";
import type { FilePresentation } from "./api.gen";
import type { ArtifactFileMetadata, CheckoutRef, FileAction, FileTextBody, ProjectFile } from "./api";
import type { WorkspaceClient } from "./client";
import type { Requests } from "./requests";

export const checkoutQuery = (opts: CheckoutRef, params: URLSearchParams = new URLSearchParams()) => {
  if (opts.sessionId) params.set("sessionId", opts.sessionId);
  if (opts.ref) params.set("ref", opts.ref);
  return params;
};

export const FILE_PREVIEW_BYTES = 512 * 1024;

const decodeFileText = (bytes: ArrayBuffer, truncated: boolean): FileTextBody => {
  const view = new Uint8Array(bytes);
  if (view.includes(0)) return { content: "", binary: true, truncated };
  try {
    const decoder = new TextDecoder("utf-8", { fatal: true });
    const content = decoder.decode(view, { stream: truncated });
    return { content, binary: false, truncated };
  } catch {
    return { content: "", binary: true, truncated };
  }
};

const isFilePresentation = (value: string | null): value is FilePresentation =>
  value === "image" || value === "audio" || value === "video" || value === "pdf" ||
  value === "text" || value === "unknown" || value === "download";

export function createFilesApi({ url, request: fetch }: WorkspaceClient, { call }: Requests) {
  const checkout = (opts: CheckoutRef) => ({ sessionId: opts.sessionId || null, ref: opts.ref || null });

  const projectFileUrl = (
    projectId: string,
    path: string,
    opts: CheckoutRef = {},
  ) =>
    url(
      `${routePath("projects.file.raw", { id: projectId })}?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
    );

  const absoluteFileUrl = (path: string) =>
    url(`${routePath("files.abs.raw", null)}?path=${encodeURIComponent(path)}`);

  const projectFileViewUrl = (projectId: string, path: string, opts: CheckoutRef = {}) => {
    const root = opts.ref ? `ref:${opts.ref}` : opts.sessionId ? `session:${opts.sessionId}` : "checkout";
    return url(routePath("projects.view.path", { id: projectId, root, path }));
  };

  const artifactViewUrl = (projectId: string, path: string) =>
    url(routePath("projects.view.path", { id: projectId, root: "artifacts", path }));

  const absoluteFileViewUrl = (path: string) =>
    url(routePath("files.abs.view.path", { path }));

  const artifactUrl = (projectId: string, path: string) =>
    url(
      `${routePath("projects.files.file", { id: projectId })}?path=${encodeURIComponent(path)}`,
    );

  const getProjectFile = (projectId: string, path: string, opts: CheckoutRef = {}, signal?: AbortSignal) =>
    call("files.get", { id: projectId }, { path, ...checkout(opts) }, signal).then((file): ProjectFile => {
      const { root } = file;
      if (root === "abs") throw new Error(`${path} was answered from outside the project`);
      return { ...file, root };
    });

  const getAbsoluteFile = (path: string, signal?: AbortSignal) =>
    call("files.absolute", null, { path }, signal);

  const saveProjectFile = (
    projectId: string,
    path: string,
    content: string,
    opts: { sessionId?: string; expectedVersion: string },
  ) =>
    call("files.write", { id: projectId }, { path, content, sessionId: opts.sessionId, expectedVersion: opts.expectedVersion });

  const manageProjectFile = (
    projectId: string,
    path: string,
    action: FileAction,
    opts: { sessionId?: string } = {},
  ) =>
    call("files.manage", { id: projectId }, { path, ...action, sessionId: opts.sessionId });

  const openFileInEditor = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("files.open", { id: projectId }, { path, sessionId: opts.sessionId });

  const getFileManager = (locale: string, signal?: AbortSignal) =>
    call("fileManager", null, { locale }, signal);

  const revealFileInManager = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("files.reveal", { id: projectId }, { path, sessionId: opts.sessionId });

  const getLatexEngine = (signal?: AbortSignal) => call("latex.engine", null, null, signal);

  const compileLatex = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("latex.compile", { id: projectId }, { path, sessionId: opts.sessionId });

  const getCodeTree = (projectId: string, opts: CheckoutRef = {}, signal?: AbortSignal) =>
    call("projects.codeTree", { id: projectId }, checkout(opts), signal);

  const getSessionWorktree = (sessionId: string, signal?: AbortSignal) =>
    call("chats.worktree", { id: sessionId }, null, signal);

  const getArtifacts = (projectId: string, signal?: AbortSignal) =>
    call("artifacts.list", { id: projectId }, null, signal);

  const deleteArtifact = (projectId: string, path: string) =>
    call("artifacts.delete", { id: projectId }, { path });

  const manageArtifactFile = (projectId: string, path: string, action: FileAction) =>
    call("artifacts.manage", { id: projectId }, { path, ...action });

  const revealArtifactInManager = (projectId: string, path: string) =>
    call("artifacts.reveal", { id: projectId }, { path });

  const saveArtifactFile = (
    projectId: string,
    path: string,
    content: string,
    opts: { expectedVersion: string },
  ) =>
    call("artifacts.write", { id: projectId }, { path, content, expectedVersion: opts.expectedVersion });

  const getArtifactFileText = (
    projectId: string,
    path: string,
    signal?: AbortSignal,
  ): Promise<FileTextBody | null> => {
    return fetch(artifactUrl(projectId, path), { signal,
      headers: { Range: `bytes=0-${FILE_PREVIEW_BYTES - 1}` },
    }).then((r) => {
      if (r.status === 404) return null;
      const version = r.headers.get("x-openresearch-version") ?? undefined;
      if (r.status === 416 && r.headers.get("content-range") === "bytes */0") {
        return { content: "", binary: false, truncated: false, version };
      }
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const total = Number(r.headers.get("content-range")?.split("/").pop());
      return r.arrayBuffer().then((bytes) => {
        const body = decodeFileText(bytes, Number.isFinite(total) && total > bytes.byteLength);
        return !body.truncated && !body.binary && version ? { ...body, version } : body;
      });
    });
  };

  const getArtifactFileMetadata = (
    projectId: string,
    path: string,
    signal?: AbortSignal,
  ): Promise<ArtifactFileMetadata | null> =>
    fetch(artifactUrl(projectId, path), { signal, method: "HEAD" }).then((r) => {
      if (r.status === 404) return null;
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const presentation = r.headers.get("x-openresearch-presentation");
      return {
        size: Number(r.headers.get("content-length")) || 0,
        presentation: isFilePresentation(presentation) ? presentation : "download",
      };
    });

  return {
    projectFileUrl,
    projectFileViewUrl,
    absoluteFileUrl,
    absoluteFileViewUrl,
    artifactUrl,
    artifactViewUrl,
    getProjectFile,
    getAbsoluteFile,
    saveProjectFile,
    manageProjectFile,
    openFileInEditor,
    getFileManager,
    revealFileInManager,
    getLatexEngine,
    compileLatex,
    getCodeTree,
    getSessionWorktree,
    getArtifacts,
    deleteArtifact,
    manageArtifactFile,
    revealArtifactInManager,
    saveArtifactFile,
    getArtifactFileText,
    getArtifactFileMetadata,
  };
}
