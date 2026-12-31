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
import type { FileTarget } from "./useResolvedFile";
import { useStableCallback } from "@/hooks/useStableCallback";
import { useWorkspace } from "@/hooks/useWorkspace";

export type OpenViewerFile = (
  path: string,
  sessionId: string | undefined,
  ref: string | undefined,
  intent: TabOpenIntent,
) => void;

export function useFileLinks({
  target: { projectId, source, sessionId, gitRef }, filePath, artifactsMode, artifactEntries, onOpenFile,
}: {
  target: FileTarget;
  filePath: string;
  artifactsMode: boolean;
  artifactEntries: ArtifactEntry[];
  onOpenFile?: OpenViewerFile;
}) {
  const { api } = useWorkspace();
  const isAbsolute = source === "abs";
  const parentFolder = filePath.split("/").slice(0, -1).join("/");
  const artifactEntriesRef = useRef(artifactEntries);
  artifactEntriesRef.current = artifactEntries;
  const resolveMarkdownFilePath = useCallback(
    (target: string) => resolveMarkdownTarget(parentFolder, target, isAbsolute)?.path ?? null,
    [isAbsolute, parentFolder],
  );
  const rawFileUrl = useCallback(
    (target: string) =>
      isAbsolute
        ? api.absoluteFileUrl(target)
        : artifactsMode
          ? api.artifactUrl(projectId, target)
          : api.projectFileUrl(projectId, target, { sessionId, ref: gitRef }),
    [api, artifactsMode, gitRef, isAbsolute, projectId, sessionId],
  );
  const viewFileUrl = useCallback(
    (target: string) =>
      isAbsolute
        ? api.absoluteFileViewUrl(target)
        : artifactsMode
          ? api.artifactViewUrl(projectId, target)
          : api.projectFileViewUrl(projectId, target, { sessionId, ref: gitRef }),
    [api, artifactsMode, gitRef, isAbsolute, projectId, sessionId],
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
        url = `${api.artifactUrl(projectId, target.path)}${querySuffix ? `&${querySuffix}` : ""}${version}${target.hash}`;
      }

      const viewQuery = target.query ? `?${target.query}` : "";
      return {
        url,
        viewUrl: `${viewFileUrl(target.path)}${viewQuery}${target.hash}`,
        resolveLink: (href) => documentAssetTarget(target.path, href, isAbsolute)?.path ?? null,
      };
    },
    [api, artifactsMode, isAbsolute, parentFolder, projectId, rawFileUrl, viewFileUrl],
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
