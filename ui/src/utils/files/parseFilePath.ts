import { isWindowsDrivePath } from "@/utils/files/markdownTarget";
import type { FileViewDef } from "@/utils/workspaceTabs";

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function parseFilePath(
  rawPath: string,
  repoPath?: string,
  contextSessionId?: string,
  artifactsDir?: string,
  slug?: string,
): FileViewDef | null {
  let path = rawPath;
  let sessionId: string | undefined;
  const clone = repoPath?.replace(/\/+$/, "");
  const artifacts = artifactsDir?.replace(/\/+$/, "");
  if (path.startsWith("artifacts/")) {
    path = path.slice("artifacts/".length);
    return path ? { path, source: "artifacts" } : null;
  }
  if (path === "~" || path.startsWith("~/") || isWindowsDrivePath(path)) return { path, source: "abs" };
  // `path` relative to `base` (`""` when equal), else null. macOS symlinks
  // `/tmp`→`/private/tmp` and `/var`→`/private/var`, so an agent-inlined path
  // and the stored dir can differ only by that prefix — strip it on both sides.
  const relUnder = (base: string): string | null => {
    const strip = (p: string) => p.replace(/^\/private(?=\/(?:tmp|var)(?:\/|$))/, "");
    const [p, b] = [strip(path), strip(base)];
    if (p === b) return "";
    return p.startsWith(`${b}/`) ? p.slice(b.length).replace(/^\/+/, "") : null;
  };
  const artifactRel = path.startsWith("/") && artifacts ? relUnder(artifacts) : null;
  const cloneRel = path.startsWith("/") && clone ? relUnder(clone) : null;
  if (!path.startsWith("/")) {
    sessionId = contextSessionId;
  } else if (artifactRel !== null) {
    return artifactRel ? { path: artifactRel, source: "artifacts" } : null;
  } else if (cloneRel !== null) {
    path = cloneRel;
  } else {
    const slugPat = slug ? escapeRegExp(slug) : "[^/]+";
    const fd = new RegExp(`/files/${slugPat}/(.+)$`).exec(path);
    const wt = fd ? null : /\/openresearch\/worktrees\/[^/]+\/([^/]+)\/(.+)$/.exec(path);
    const hub = fd || wt ? null : /\/openresearch\/repos\/[^/]+\/[^/]+\/(.+)$/.exec(path);
    if (fd) {
      return { path: fd[1], source: "artifacts" };
    } else if (wt) {
      sessionId = wt[1];
      path = wt[2];
    } else if (hub) {
      path = hub[1];
    }
  }
  if (!path) return null;
  if (path.startsWith("/")) return { path, source: "abs" };
  return { path, sessionId };
}
