import { defaultUrlTransform } from "react-markdown";

export interface MarkdownTarget {
  path: string;
  query: string;
  hash: string;
}

export function isNetworkImage(target: string): boolean {
  return /^(https?:)?\/\//i.test(target.trim());
}

export function isExternalMarkdownTarget(target: string): boolean {
  return /^[a-z][a-z0-9+.-]*:/i.test(target) || target.startsWith("//");
}

export function resolveMarkdownTarget(
  folder: string,
  target: string,
  preserveLeadingSlash = false,
): MarkdownTarget | null {
  const hashAt = target.indexOf("#");
  const beforeHash = hashAt === -1 ? target : target.slice(0, hashAt);
  const hash = hashAt === -1 ? "" : target.slice(hashAt);
  const queryAt = beforeHash.indexOf("?");
  const encodedPath = queryAt === -1 ? beforeHash : beforeHash.slice(0, queryAt);
  const query = queryAt === -1 ? "" : beforeHash.slice(queryAt + 1);

  let pathname: string;
  try {
    pathname = decodeURIComponent(encodedPath.replace(/%(?![0-9a-f]{2})/gi, "%25"));
  } catch {
    return null;
  }
  if (!pathname || pathname.includes("\0")) return null;

  const drive = preserveLeadingSlash ? /^[a-z]:(?=\/|$)/i.exec(folder)?.[0] : undefined;
  const root = drive ? [drive] : [];
  const leadingSlash = pathname.startsWith("/");
  const parts = leadingSlash ? [...root] : folder.split("/").filter(Boolean);
  for (const part of pathname.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (parts.length === root.length) return null;
      parts.pop();
      continue;
    }
    parts.push(part);
  }

  if (parts.length === root.length) return null;
  return {
    path: `${preserveLeadingSlash && !drive && (leadingSlash || folder.startsWith("/")) ? "/" : ""}${parts.join("/")}`,
    query,
    hash,
  };
}

export function encodeMarkdownPath(path: string): string {
  return path.replace(/[%#?:]/g, encodeURIComponent);
}

export function documentAssetTarget(documentPath: string, src: string, preserveLeadingSlash = false): MarkdownTarget | null {
  return resolveMarkdownTarget(documentPath.split("/").slice(0, -1).join("/"), src, preserveLeadingSlash);
}

export interface ImageCandidate {
  url: string;
  viewUrl: string;
  resolveLink: (href: string) => string | null;
}

export function citedFilePath(path: string, resolveFilePath?: (path: string) => string | null): string | null {
  const native = nativeMarkdownPath(path);
  if (native || /^file:/i.test(path)) return native;
  if (resolveFilePath) return resolveFilePath(path);
  try {
    const decoded = decodeURIComponent(path);
    return decoded.includes("\0") ? null : decoded;
  } catch {
    return null;
  }
}

export function markdownTargetUrl(url: string, target: MarkdownTarget): string {
  return `${url}${target.query ? `&${target.query}` : ""}${target.hash}`;
}

export function splitLineSuffix(target: string): { path: string; line?: number } {
  const match = /^(.+?)(?::(\d+)(?:[:-]\d+)?|#L(\d+)(?:C\d+)?(?:-L?\d+(?:C\d+)?)?)$/.exec(target);
  if (!match) return { path: target };
  const line = Number(match.at(2) ?? match[3]);
  return line > 0 ? { path: match[1], line } : { path: match[1] };
}

export function firstCitedLine(lines: string): number | undefined {
  const line = Number.parseInt(lines.replace(/^L/i, ""), 10);
  return line > 0 ? line : undefined;
}

export function isWindowsDrivePath(src: string): boolean {
  return /^[a-z]:[\\/]/i.test(src);
}

export function isFileHref(href: string): boolean {
  if (nativeMarkdownPath(href)) return true;
  if (/^[a-z][a-z0-9+.-]*:/i.test(href)) return false; // has a scheme
  if (href.startsWith("#") || href.startsWith("//")) return false;
  return true;
}

export function nativeMarkdownPath(target: string): string | null {
  let path = target;
  const fileUrl = /^file:/i.test(target);
  if (fileUrl) {
    if (!/^file:\/\/(?:localhost)?\//i.test(target)) return null;
    try {
      const url = new URL(target);
      if (url.hostname && url.hostname !== "localhost") return null;
      path = url.pathname;
    } catch {
      return null;
    }
  }
  try {
    path = decodeURIComponent(path);
  } catch {
    return null;
  }
  if (path.includes("\0")) return null;
  if (fileUrl && /^\/[a-z]:[\\/]/i.test(path)) path = path.slice(1);
  if (isWindowsDrivePath(path)) return path.replaceAll("\\", "/");
  return fileUrl && path.startsWith("/") && !path.startsWith("//") ? path : null;
}

export function chatImageTarget(src: string): (Pick<MarkdownTarget, "path" | "hash"> & { source: "absolute" | "artifact" | "checkout" }) | null {
  const windows = isWindowsDrivePath(src);
  if (!windows && isExternalMarkdownTarget(src)) return null;
  const resolved = resolveMarkdownTarget("", windows ? src.replaceAll("\\", "/") : src, true);
  if (!resolved) return null;
  const target = { path: resolved.path, hash: resolved.hash };
  if (isWindowsDrivePath(target.path)) {
    return { ...target, path: target.path.replaceAll("\\", "/"), source: "absolute" };
  }
  if (target.path.startsWith("/") || target.path.startsWith("~/") || windows) {
    return { ...target, source: "absolute" };
  }
  if (target.path.startsWith("artifacts/")) {
    return { ...target, path: target.path.slice("artifacts/".length), source: "artifact" };
  }
  return { ...target, source: "checkout" };
}

export function chatImageTargets(src: string): NonNullable<ReturnType<typeof chatImageTarget>>[] {
  const target = chatImageTarget(src);
  if (!target) return [];
  if (target.source !== "artifact") return [target];
  const path = `artifacts/${target.path}`;
  return [target, { ...target, path, source: "checkout" }, { ...target, path }];
}

interface HastNode {
  type?: string;
  tagName?: string;
  value?: string;
  children?: HastNode[];
  properties?: Record<string, string | number | boolean | (string | number)[] | null | undefined>;
}

export function rehypeNetworkImages() {
  return (tree: HastNode) => {
    const visit = (node: HastNode, insideLink: boolean) => node.children?.forEach((child, index, children) => {
      const src = child.tagName === "img" ? String(child.properties?.src ?? "") : "";
      if (!isNetworkImage(src)) return visit(child, insideLink || child.tagName === "a");

      const text = { type: "text", value: String(child.properties?.alt || src) };
      children[index] = insideLink ? text : { type: "element", tagName: "a", properties: { href: src }, children: [text] };
    });
    visit(tree, false);
  };
}

export function rehypeSafeUrls() {
  return (tree: HastNode) => {
    const visit = (node: HastNode) => {
      for (const key of ["href", "src"]) {
        if (node.properties && Object.hasOwn(node.properties, key)) {
          const value = String(node.properties[key] || "");
          if (key === "href" && (splitLineSuffix(value).line != null || nativeMarkdownPath(value))) node.properties["data-cited-href"] = value;
          node.properties[key] = key === "src" && node.tagName === "img" && isWindowsDrivePath(value)
            ? value : defaultUrlTransform(value);
        }
      }
      node.children?.forEach(visit);
    };
    visit(tree);
  };
}
