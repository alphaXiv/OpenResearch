import { WorkspaceDomContext } from "../WorkspaceDom";
import { useWorkspace } from "../workspace";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Menu } from "@base-ui/react/menu";
import { useQuery } from "@tanstack/react-query";
import { ChevronDown, FileCode } from "lucide-react";
import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import { ltr } from "../i18n";
import { RuntimeContext } from "../RemoteRuntime";
import { ARTIFACTS_PREFIX, artifactFiles, GLOB_CHARS, resolveArtifactReference, resolveFileReference, type FileResolution } from "../fileReferences";
import { splitMentionPath } from "../fileMentions";
import { isWindowsDrivePath, splitLineSuffix } from "../markdownTarget";
import { m } from "../paraglide/messages.js";
import type { ProjectArtifacts } from "../api";

import { tabOpenGestureHandlers, type TabOpenIntent } from "../tabPreview";
import { copyFilePath, copyPathText, FileContextMenu, fileContextMenuTarget, type FileContextMenuEvent, type FileContextMenuTarget } from "./FileTreeActions";
import { MenuItem, showAlert } from "./ui";

export type OpenFile = (
  path: string,
  line: number | undefined,
  exp: string | undefined,
  ref: string | undefined,
  intent: TabOpenIntent,
) => void;

export const FileScopeContext = createContext<{ projectId: string; sessionId?: string | null } | undefined>(undefined);

type ChipLocation =
  | { kind: "checkout"; path: string }
  | { kind: "artifact"; path: string }
  | { kind: "absolute"; path: string };

function chipLocation(path: string, exp: string | undefined): ChipLocation | null {
  if (exp != null) return null;
  const file = splitLineSuffix(path).path;
  if (!file || GLOB_CHARS.test(file)) return null;
  if (ARTIFACTS_PREFIX.test(file)) return { kind: "artifact", path: file.replace(ARTIFACTS_PREFIX, "") };
  if (file.startsWith("/") || isWindowsDrivePath(file)) return { kind: "absolute", path: file };
  if (file.startsWith("~")) return null;
  return { kind: "checkout", path: file };
}

function useChipFileActions(path: string, exp: string | undefined) {
  const workspace = useWorkspace();
  const { queryClient } = workspace;
  const { getCodeTreeQuery, getArtifactsQuery } = workspace.queries;
  const { revealFileInManager, revealArtifactInManager } = workspace.api;
  const scope = useContext(FileScopeContext);
  const runtime = useContext(RuntimeContext);
  const location = chipLocation(path, exp);
  if (!location) return null;
  if (location.kind === "absolute") return { prepare: () => {}, copyPath: () => copyPathText(location.path), reveal: undefined };
  if (!scope) return null;
  const { projectId } = scope;
  const sessionId = scope.sessionId ?? undefined;
  const fail = (error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error");
  const artifact = location.kind === "artifact";
  const artifactsQuery = getArtifactsQuery(projectId);
  const treeQuery = getCodeTreeQuery(projectId, sessionId ? { sessionId } : {});
  const copyFrom = (dir: string | undefined) => {
    if (dir) copyFilePath(dir, location.path);
    else fail(m.file_viewer_os_action_not_on_disk());
  };
  return {
    prepare: () => void (artifact ? queryClient.prefetchQuery(artifactsQuery) : queryClient.prefetchQuery(treeQuery)),
    copyPath: () => {
      const cached = artifact
        ? queryClient.getQueryData(artifactsQuery.queryKey)?.dir
        : queryClient.getQueryData(treeQuery.queryKey)?.path;
      if (cached) copyFrom(cached);
      else {
        const fetched = artifact
          ? queryClient.fetchQuery(artifactsQuery).then((data) => data.dir)
          : queryClient.fetchQuery(treeQuery).then((data) => data.path);
        void fetched.then(copyFrom, fail);
      }
    },
    reveal: runtime?.kind === "local"
      ? () => {
        void (location.kind === "artifact"
          ? revealArtifactInManager(projectId, location.path)
          : revealFileInManager(projectId, location.path, { sessionId })
        ).catch(fail);
      }
      : undefined,
  };
}

export function FileChip({ path, line, exp, onOpenFile }: {
  path: string;
  line?: number;
  exp?: string;
  onOpenFile?: OpenFile;
}) {
  const name = path.split("/").pop() || path;
  const label = line != null ? `${name}:${line}` : name;
  if (onOpenFile) return <OpenableFileChip path={path} line={line} exp={exp} label={label} onOpenFile={onOpenFile} />;
  return (
    <button className="file-chip" title={path} disabled>
      <FileCode size={12} />
      <span className="file-chip-label">{label}</span>
    </button>
  );
}

function OpenableFileChip({ path, line, exp, label, onOpenFile }: {
  path: string;
  line?: number;
  exp?: string;
  label: string;
  onOpenFile: OpenFile;
}) {
  const actions = useChipFileActions(path, exp);
  const [menu, setMenu] = useState<FileContextMenuTarget | null>(null);
  return (
    <>
      <button
        className="file-chip"
        title={m.a11y_open_file_in_panel({ path: ltr(path) })}
        {...tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
          onOpenFile(path, line, exp, undefined, intent),
        )}
        onContextMenu={actions
          ? (event: FileContextMenuEvent) => {
            event.preventDefault();
            actions.prepare();
            setMenu(fileContextMenuTarget(event, path));
          }
          : undefined}
      >
        <FileCode size={12} />
        <span className="file-chip-label">{label}</span>
      </button>
      {menu && actions && (
        <FileContextMenu
          target={menu}
          onOpen={() => onOpenFile(path, line, exp, undefined, "keepOpen")}
          onReveal={actions.reveal}
          onCopyPath={actions.copyPath}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

function FileChoices({ label, paths, total, line, onOpenFile }: {
  label: string;
  paths: string[];
  total: number;
  line?: number;
  onOpenFile: OpenFile;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const title = m.md_pick_file({ path: ltr(label) });
  return (
    <DirectionProvider direction={document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root modal={false}>
        <Menu.Trigger className="file-chip" title={title} aria-label={title}>
          <FileCode size={12} />
          <span className="file-chip-label">{label}</span>
          <ChevronDown size={12} />
        </Menu.Trigger>
        <Menu.Portal container={portalContainer}>
          <Menu.Positioner className="z-50" positionMethod="fixed" align="start" sideOffset={4} collisionPadding={8}>
            <Menu.Popup aria-label={title} className="outline-none max-h-(--available-height) overflow-y-auto min-w-48 max-w-[min(32rem,calc(100vw-2rem))] rounded-lg border border-border bg-background p-1.5 shadow-menu">
              {paths.map((path) => {
                const { name, parent } = splitMentionPath(path);
                return (
                  <Menu.Item key={path} nativeButton render={<MenuItem size="compact" className="text-sm data-highlighted:bg-surface" />}
                    onClick={() => onOpenFile(path, line, undefined, undefined, "preview")}>
                    <span dir="ltr" className="min-w-0 truncate">
                      <span className="font-medium">{name}</span>
                      {parent && <span className="ms-2 text-subtext">{parent}</span>}
                    </span>
                  </Menu.Item>
                );
              })}
              {total > paths.length && (
                <div className="px-2 py-1 text-xs text-subtext">{m.common_more_count({ count: total - paths.length })}</div>
              )}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </DirectionProvider>
  );
}

const isProjectRelative = (path: string) =>
  !path.startsWith("/") && !path.startsWith("~") && !isWindowsDrivePath(path);

const NO_MATCH: FileResolution = { kind: "none" };

const artifactListing = (data: ProjectArtifacts) => ({ files: artifactFiles(data.entries), truncated: data.truncated });

export function FileReference({ path, line, exp, optimistic, fallback, onOpenFile }: {
  path: string;
  line?: number;
  exp?: string;
  optimistic: boolean;
  fallback: ReactNode;
  onOpenFile: OpenFile;
}) {
  const { getCodeTreeQuery, getProjectFileQuery, getArtifactsQuery, getArtifactFileMetadataQuery } = useWorkspace().queries;

  const scope = useContext(FileScopeContext);
  const checkable = scope != null && exp == null && isProjectRelative(path);
  const citesArtifact = ARTIFACTS_PREFIX.test(path);
  const tree = useQuery({
    ...getCodeTreeQuery(scope?.projectId ?? "", scope?.sessionId ? { sessionId: scope.sessionId } : {}),
    staleTime: 5_000,
    enabled: checkable && !citesArtifact,
  });
  const entries = tree.data?.entries;
  const resolution = useMemo(
    () => (citesArtifact ? NO_MATCH : entries ? resolveFileReference(entries, path) : null),
    [citesArtifact, entries, path],
  );
  const unlisted = resolution?.kind === "none" && !GLOB_CHARS.test(path);
  const read = useQuery({
    ...getProjectFileQuery(scope?.projectId ?? "", splitLineSuffix(path).path, scope?.sessionId ? { sessionId: scope.sessionId } : {}),
    enabled: checkable && unlisted,
  });
  const onDisk = read.isSuccess && !read.data.notFound;
  const readSettled = !unlisted || !read.isPending;
  const searchArtifacts = checkable && (citesArtifact || (unlisted && read.isSuccess && read.data.notFound));
  const artifacts = useQuery({
    ...getArtifactsQuery(scope?.projectId ?? ""),
    staleTime: 5_000,
    select: artifactListing,
    enabled: searchArtifacts,
  });
  const files = artifacts.data?.files;
  const artifactMatch = useMemo(() => (files ? resolveArtifactReference(files, path) : null), [files, path]);
  const artifactPath = splitLineSuffix(path).path.replace(ARTIFACTS_PREFIX, "");
  const hidden = useQuery({
    ...getArtifactFileMetadataQuery(scope?.projectId ?? "", artifactPath),
    enabled: citesArtifact && readSettled && !onDisk && artifactMatch?.kind === "none" && artifacts.data?.truncated === false,
  });
  const chip = <FileChip path={citesArtifact ? path.replace(ARTIFACTS_PREFIX, "artifacts/") : path} line={line} exp={exp} onOpenFile={onOpenFile} />;

  if (!checkable || !resolution) return optimistic ? chip : fallback;
  const match = resolution.kind !== "none" ? resolution
    : !readSettled ? null
    : citesArtifact && artifactMatch?.kind === "exact" ? artifactMatch
    : onDisk ? null
    : artifactMatch;
  if (match?.kind === "exact") return <FileChip path={match.path} line={match.line ?? line} exp={exp} onOpenFile={onOpenFile} />;
  if (match?.kind === "choices") {
    return <FileChoices label={path} paths={match.paths} total={match.total} line={match.line ?? line} onOpenFile={onOpenFile} />;
  }
  if (onDisk || hidden.data) return chip;
  const unsure = (unlisted && read.isPending) || hidden.isLoading || hidden.isError ||
    (searchArtifacts && (artifacts.isPending || artifacts.isError || artifacts.data.truncated));
  return optimistic && unsure ? chip : fallback;
}
