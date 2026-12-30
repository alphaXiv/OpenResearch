import { routePath } from "./apiPath";
import type { FilePresentation } from "./api.gen";
import type { ArtifactFileMetadata, CheckoutRef, FileTextBody, ProjectFile } from "./api";
import type { WorkspaceClient } from "./client";
import type { Requests } from "./requests";

const checkoutQuery = (opts: CheckoutRef, params: URLSearchParams = new URLSearchParams()) => {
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

  const overleafUploadUrl = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    url(
      `${routePath("projects.file.overleaf.upload", { id: projectId })}?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
    );

  const getProjectFile = (projectId: string, path: string, opts: CheckoutRef = {}, signal?: AbortSignal) =>
    call("files.get", { id: projectId }, { path, sessionId: opts.sessionId || null, ref: opts.ref || null }, signal).then((file): ProjectFile => {
      const { root } = file;
      if (root === "abs") throw new Error(`${path} was answered from outside the project`);
      return { ...file, root };
    });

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
    overleafUploadUrl,
    getProjectFile,
    getArtifactFileText,
    getArtifactFileMetadata,
  };
}
