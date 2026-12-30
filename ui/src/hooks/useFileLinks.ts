import { useCallback, useRef } from "react";
import type { ArtifactEntry } from "@/api/api.gen";
import { findArtifactEntry } from "@/utils/files/findArtifactEntry";
import {
  documentAssetTarget,
  isExternalMarkdownTarget,
  markdownTargetUrl,
  nativeMarkdownPath,
  resolveMarkdownTarget,
  splitLineSuffix,
  type ImageCandidate,
} from "@/utils/files/markdownTarget";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { useStableCallback } from "./useStableCallback";
import { useWorkspace } from "./useWorkspace";

export function useFileLinks({
  projectId,
  filePath,
  sessionId,
  gitRef,
  isAbsolute,
  artifactsMode,
  artifactEntries,
  onOpenFile,
}: {
  projectId: string;
  filePath: string;
  sessionId?: string;
  gitRef?: string;
  isAbsolute: boolean;
  artifactsMode: boolean;
  artifactEntries: ArtifactEntry[];
  onOpenFile?: (
    path: string,
    sessionId: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
}) {
  const {
    absoluteFileUrl,
    absoluteFileViewUrl,
    artifactUrl,
    artifactViewUrl,
    projectFileUrl,
    projectFileViewUrl,
  } = useWorkspace().api;

  const parentFolder = filePath.split("/").slice(0, -1).join("/");
  const artifactEntriesRef = useRef(artifactEntries);
  artifactEntriesRef.current = artifactEntries;
  const resolveMarkdownFilePath = useCallback(
    (target: string) =>
      resolveMarkdownTarget(parentFolder, target, isAbsolute)?.path ?? null,
    [isAbsolute, parentFolder],
  );
  const rawFileUrl = useCallback(
    (target: string) =>
      isAbsolute
        ? absoluteFileUrl(target)
        : artifactsMode
          ? artifactUrl(projectId, target)
          : projectFileUrl(projectId, target, { sessionId, ref: gitRef }),
    [artifactsMode, gitRef, isAbsolute, projectId, sessionId, absoluteFileUrl, artifactUrl, projectFileUrl],
  );
  const viewFileUrl = useCallback(
    (target: string) =>
      isAbsolute
        ? absoluteFileViewUrl(target)
        : artifactsMode
          ? artifactViewUrl(projectId, target)
          : projectFileViewUrl(projectId, target, { sessionId, ref: gitRef }),
    [artifactsMode, gitRef, isAbsolute, projectId, sessionId, absoluteFileViewUrl, artifactViewUrl, projectFileViewUrl],
  );
  const resolveMarkdownImage = useCallback(
    (src: string): ImageCandidate | null => {
      if (isExternalMarkdownTarget(src)) return { url: src, viewUrl: src, resolveLink: () => null };
      const target = resolveMarkdownTarget(parentFolder, src, isAbsolute);
      if (!target) return null;

      let url = markdownTargetUrl(rawFileUrl(target.path), target);
      if (artifactsMode) {
        const query = new URLSearchParams(target.query);
        query.delete("path");
        const querySuffix = query.toString();
        const entry = findArtifactEntry(artifactEntriesRef.current, target.path);
        const version = entry ? `&v=${entry.modifiedAt}:${entry.size}` : "";
        url = `${artifactUrl(projectId, target.path)}${querySuffix ? `&${querySuffix}` : ""}${version}${target.hash}`;
      }

      const viewQuery = target.query ? `?${target.query}` : "";
      return {
        url,
        viewUrl: `${viewFileUrl(target.path)}${viewQuery}${target.hash}`,
        resolveLink: (href) => documentAssetTarget(target.path, href, isAbsolute)?.path ?? null,
      };
    },
    [artifactsMode, artifactUrl, isAbsolute, parentFolder, projectId, rawFileUrl, viewFileUrl],
  );
  const openFile = useStableCallback((path: string, intent: TabOpenIntent) => onOpenFile?.(path, sessionId, gitRef, intent));
  const openResolvedFile = useCallback(
    (target: string, intent: TabOpenIntent = "preview") =>
      openFile(artifactsMode ? `artifacts/${target}` : target, intent),
    [artifactsMode, openFile],
  );
  const openHtmlLink = useCallback(
    (href: string) => {
      const target = resolveMarkdownFilePath(href);
      if (target) openResolvedFile(target);
    },
    [openResolvedFile, resolveMarkdownFilePath],
  );
  const openMarkdownLink = useCallback(
    (href: string, intent: TabOpenIntent) => {
      if (href.startsWith("#")) return;
      const { path } = splitLineSuffix(href);
      const native = nativeMarkdownPath(path);
      if (native) {
        openFile(native, intent);
        return;
      }
      if (isExternalMarkdownTarget(path)) {
        if (/^(?:https?|mailto):/i.test(href)) window.open(href, "_blank", "noopener,noreferrer");
        return;
      }
      const target = resolveMarkdownFilePath(path);
      if (target) openResolvedFile(target, intent);
    },
    [openFile, openResolvedFile, resolveMarkdownFilePath],
  );

  return { rawFileUrl, viewFileUrl, resolveMarkdownImage, openResolvedFile, openHtmlLink, openMarkdownLink };
}
