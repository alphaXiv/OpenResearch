import picomatch from "picomatch/posix.js";
import type { ArtifactEntry } from "@/api/api.gen.ts";
import { splitLineSuffix } from "./markdownTarget.ts";

export type FileResolution =
  | { kind: "exact"; path: string; line?: number }
  | { kind: "choices"; paths: string[]; total: number; line?: number }
  | { kind: "none" };

export function artifactFiles(entries: readonly ArtifactEntry[]): string[] {
  return entries.flatMap((entry) => entry.isDir ? artifactFiles(entry.children ?? []) : [entry.path]);
}

const MAX_CHOICES = 200;

export const GLOB_CHARS = /[*?{]/;

export function looksLikeFilePath(text: string): boolean {
  if (text.length > 200 || !/^[\w.@+\-/*?[\]{},:#]+$/.test(text) || text.includes("://")) return false;
  const { path } = splitLineSuffix(text);
  if (path.startsWith("/") || path.endsWith("/") || path.split("/").includes("..")) return false;
  return path.includes("/") || /\.[A-Za-z0-9]{1,8}$/.test(path);
}

const byDepthThenName = (a: string, b: string) =>
  a.split("/").length - b.split("/").length || (a < b ? -1 : a > b ? 1 : 0);

function choices(matches: string[], line: number | undefined): FileResolution {
  if (matches.length === 0) return { kind: "none" };
  return { kind: "choices", paths: matches.sort(byDepthThenName).slice(0, MAX_CHOICES), total: matches.length, line };
}

const exactIndexes = new WeakMap<readonly string[], Set<string>>();

export function resolveFileReference(entries: readonly string[], text: string): FileResolution {
  const { path: typed, line } = splitLineSuffix(text);
  const path = typed.replace(/^(?:\.\/)+/, "");

  if (GLOB_CHARS.test(path)) {
    const matcher = picomatch(path, { nocase: true, dot: true, basename: !path.includes("/") });
    return choices(entries.filter((entry) => matcher(entry)), line);
  }

  let exact = exactIndexes.get(entries);
  if (!exact) exactIndexes.set(entries, exact = new Set(entries));
  if (exact.has(path)) return { kind: "exact", path, line };

  const lower = path.toLowerCase();
  return choices(entries.filter((entry) => {
    const entryLower = entry.toLowerCase();
    return entryLower === lower || entryLower.endsWith(`/${lower}`);
  }), line);
}

export const ARTIFACTS_PREFIX = /^(?:\.\/)*artifacts\//i;

export function resolveArtifactReference(files: readonly string[], text: string): FileResolution {
  const resolution = resolveFileReference(files, text.replace(ARTIFACTS_PREFIX, ""));
  if (resolution.kind === "exact") return { ...resolution, path: `artifacts/${resolution.path}` };
  if (resolution.kind === "choices") return { ...resolution, paths: resolution.paths.map((path) => `artifacts/${path}`) };
  return resolution;
}
