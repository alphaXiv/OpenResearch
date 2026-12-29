import { useRuntime } from "@/components/layout/RemoteRuntime";
import { useWorkspace } from "@/hooks/useWorkspace";

import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import { WorkspaceEmptyState } from "@/components/layout/WorkspaceEmptyState";
import { useQuery } from "@tanstack/react-query";

import { m } from "@/paraglide/messages.js";
import { fmtBytes, ltr } from "@/utils/i18n";
import { getLocale } from "@/paraglide/runtime.js";
import {
  ChevronRight,
  ExternalLink,
  Code,
  MousePointerClick,
  Package,
  Pencil,
  Trash2,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { FileAction, Project } from "@/api/api";
import { FILE_PREVIEW_BYTES } from "@/api/files";
import type { ArtifactEntry, ArtifactsListing } from "@/api/api.gen";
import { mutDeleteArtifact, mutManageArtifactFile } from "@/mutations/files";
import { CodeView } from "./CodeView";
import { FileTypeIcon, isMarkdownFile } from "./FileTypeIcon";
import { MarkdownEditor } from "./MarkdownEditor";
import { MediaPreview, mediaPreviewKind, type MediaPreviewKind } from "./MediaPreview";
import { MediaToolbarSlot } from "./mediaToolbar";
import { documentAssetTarget, isExternalMarkdownTarget, resolveMarkdownTarget, splitLineSuffix, type ImageCandidate } from "@/utils/files/markdownTarget";
import { useFileVersion } from "@/hooks/useFileVersion";
import {
  FileContextMenu,
  FileRenameInput,
  copyFilePath,
  fileContextMenuTarget,
  type FileContextMenuEvent,
  type FileContextMenuTarget,
} from "./FileTreeActions";
import { IconButton, IconButtonLink, LoadingRow, Spinner } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";

const TREE_WIDTH_KEY = "orx:files-tree-width";
const COLLAPSED_DIRS_KEY_PREFIX = "orx:artifacts-collapsed:";
const TREE_MIN_WIDTH = 180;
const TREE_MAX_WIDTH = 320;
const TREE_MAX_INDENT_DEPTH = 8;
const TREE_DEFAULT_WIDTH = 280;

function initialTreeWidth(): number {
  try {
    const w = Number(localStorage.getItem(TREE_WIDTH_KEY));
    if (Number.isFinite(w) && w >= TREE_MIN_WIDTH && w <= TREE_MAX_WIDTH) return w;
  } catch {
  }
  return TREE_DEFAULT_WIDTH;
}

function initialCollapsed(projectId: string): Set<string> {
  try {
    const raw = localStorage.getItem(`${COLLAPSED_DIRS_KEY_PREFIX}${projectId}`);
    if (!raw) return new Set();
    const value: unknown = JSON.parse(raw);
    if (!Array.isArray(value)) return new Set();
    const paths: unknown[] = value;
    return new Set(paths.filter((path): path is string => typeof path === "string"));
  } catch {
    return new Set();
  }
}

export function findArtifactEntry(entries: ArtifactEntry[], path: string): ArtifactEntry | null {
  for (const e of entries) {
    if (e.path === path) return e;
    if (e.isDir && path.startsWith(`${e.path}/`)) {
      const hit = findArtifactEntry(e.children ?? [], path);
      if (hit) return hit;
    }
  }
  return null;
}

type PreviewKind = "markdown" | MediaPreviewKind | "text" | "download";

function previewKind(entry: ArtifactEntry): PreviewKind {
  if (entry.presentation === "text" && isMarkdownFile(entry.name)) return "markdown";
  return mediaPreviewKind(entry.presentation ?? undefined) ??
    (entry.presentation === "text" || entry.presentation === "unknown" ? "text" : "download");
}

function useTextBody(projectId: string, entry: ArtifactEntry, kind: PreviewKind, version: string | null) {
  const { getArtifactFileTextQuery } = useWorkspace().queries;
  const { queryClient } = useWorkspace();

  const wantsText = kind === "markdown" || (kind === "text" && entry.size <= FILE_PREVIEW_BYTES);
  const options = getArtifactFileTextQuery(projectId, entry.path);
  const query = useQuery({ ...options, enabled: wantsText, subscribed: wantsText });
  const previous = useRef({ projectId, path: entry.path, modifiedAt: entry.modifiedAt, size: entry.size, version });
  const queryKeyRef = useRef(options.queryKey);
  queryKeyRef.current = options.queryKey;
  useEffect(() => {
    const old = previous.current;
    previous.current = { projectId, path: entry.path, modifiedAt: entry.modifiedAt, size: entry.size, version };
    if (wantsText && old.projectId === projectId && old.path === entry.path
      && (old.modifiedAt !== entry.modifiedAt || old.size !== entry.size || (old.version !== null && old.version !== version))) {
      void queryClient.invalidateQueries({ queryKey: queryKeyRef.current, exact: true });
    }
  }, [projectId, entry.path, entry.modifiedAt, entry.size, version, wantsText, queryClient]);
  const body = query.data;
  return {
    text: body && !body.binary ? body.content : null,
    binary: body?.binary ?? false,
    truncated: body?.truncated ?? false,
    error: body ? null : query.error?.message ?? (body === null ? m.artifacts_not_found() : null),
    wantsText,
  };
}

function PreviewPane({
  projectId,
  entry,
  onOpenFile,
  onDelete,
  artifactEntries,
}: {
  projectId: string;
  entry: ArtifactEntry;
  onOpenFile: (path: string, editing?: boolean) => void;
  onDelete: (path: string) => Promise<void>;
  artifactEntries: ArtifactEntry[];
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;

  const { artifactUrl, artifactViewUrl } = useWorkspace().api;

  const kind = previewKind(entry);
  const { version } = useFileVersion(projectId, artifactUrl(projectId, entry.path));
  const { text, binary, truncated, error, wantsText } = useTextBody(projectId, entry, kind, version);
  const [showSource, setShowSource] = useState(false);
  const [mediaToolbarSlot, setMediaToolbarSlot] = useState<HTMLDivElement | null>(null);
  const isDoc = kind === "markdown";
  const mdFolder = entry.path.split("/").slice(0, -1).join("/");
  const rawUrl = `${artifactUrl(projectId, entry.path)}&v=${encodeURIComponent(version ?? `${entry.modifiedAt}:${entry.size}`)}`;
  const entriesRef = useRef(artifactEntries);
  entriesRef.current = artifactEntries;
  const resolveImage = useCallback(
    (src: string): ImageCandidate | null => {
      if (isExternalMarkdownTarget(src)) return { url: src, viewUrl: src, resolveLink: () => null };
      const target = resolveMarkdownTarget(mdFolder, src);
      if (!target) return null;

      const query = new URLSearchParams(target.query);
      query.delete("path");
      const querySuffix = query.toString();
      const targetEntry = findArtifactEntry(entriesRef.current, target.path);
      const entryVersion = targetEntry ? `&v=${targetEntry.modifiedAt}:${targetEntry.size}` : "";
      const viewQuery = target.query ? `?${target.query}` : "";
      return {
        url: `${artifactUrl(projectId, target.path)}${querySuffix ? `&${querySuffix}` : ""}${entryVersion}${target.hash}`,
        viewUrl: `${artifactViewUrl(projectId, target.path)}${viewQuery}${target.hash}`,
        resolveLink: (href) => documentAssetTarget(target.path, href)?.path ?? null,
      };
    },
    [artifactUrl, artifactViewUrl, mdFolder, projectId],
  );
  const handleOpenLink = useCallback(
    (href: string) => {
      if (href.startsWith("#")) return;
      const { path } = splitLineSuffix(href);
      if (isExternalMarkdownTarget(path)) {
        if (/^(?:https?|mailto):/i.test(href)) window.open(href, "_blank", "noopener,noreferrer");
        return;
      }
      const target = resolveMarkdownTarget(mdFolder, path);
      if (target) onOpenFile(target.path);
    },
    [mdFolder, onOpenFile],
  );

  let body: ReactNode;
  if (kind === "image" || kind === "audio" || kind === "video" || kind === "pdf") {
    body = (
      <MediaToolbarSlot.Provider value={mediaToolbarSlot}>
        <MediaPreview kind={kind} url={rawUrl} name={entry.name} />
      </MediaToolbarSlot.Provider>
    );
  } else if (kind === "download" || !wantsText || binary) {
    body = (
      <div className="file-view-note py-2.5 px-4 text-sm text-muted">
        {kind === "download" || binary
          ? m.artifacts_binary_no_preview()
          : m.artifacts_too_large_to_preview()}{" "}
        <a
          href={rawUrl}
          {...(kind === "download" || binary
            ? { download: entry.name }
            : { target: "_blank", rel: "noopener noreferrer" })}
        >
          {kind === "download" || binary ? m.file_viewer_download() : m.artifacts_open_raw()}
        </a>
      </div>
    );
  } else if (error) {
    body = <div className="file-view-note py-2.5 px-4 text-sm text-muted">{m.artifacts_tab_failed_to_load()} {ltr(error)}</div>;
  } else if (text === null) {
    body = (
      <LoadingRow>
        <Spinner /> {m.artifacts_tab_loading()}
      </LoadingRow>
    );
  } else if (isDoc && !showSource) {
    body = (
      <div className="flex-1 min-h-0">
        <MarkdownEditor
          value={text}
          readOnly
          path={entry.path}
          resolveImage={resolveImage}
          onOpenLink={handleOpenLink}
          onOpenFile={onOpenFile}
        />
      </div>
    );
  } else {
    body = <CodeView text={text} path={entry.path} />;
  }

  return (
    <div className="fpreview flex-1 min-w-0 bg-background file-view flex flex-col h-full min-h-0 [@container((max-width:_720px))]:hidden">
      <div className="fpreview-head @container flex w-full min-w-0 min-h-9 items-center gap-1 px-4 py-1 bg-background text-subtext shrink-0">
        <FileTypeIcon name={entry.name} />
        <span className="fpreview-path flex-1 min-w-0 truncate text-sm text-subtext" data-tip={ltr(entry.path)}>
          {entry.name}
        </span>
        <span dir="auto" className="fpreview-date text-xs text-muted whitespace-nowrap shrink-0 @max-xl:hidden">
          {m.artifacts_tab_modified()}{" "}
          {new Date(entry.modifiedAt).toLocaleString(getLocale(), {
            dateStyle: "medium",
            timeStyle: "short",
          })}
        </span>
        <div ref={setMediaToolbarSlot} className="contents" />
        {(kind === "text" || kind === "download") && (
          <span className="fpreview-size text-xs text-muted whitespace-nowrap shrink-0">{fmtBytes(entry.size)}</span>
        )}
        {isDoc && (
          <>
            <IconButton
              size="small"
              data-tip={m.artifacts_tab_edit_in_tab()}
              data-tip-align="end"
              aria-label={m.artifacts_tab_edit_in_tab()}
              onClick={() => onOpenFile(entry.path, true)}
            >
              <Pencil size={14} />
            </IconButton>
            <IconButton
              size="small"
              active={showSource}
              data-tip={showSource ? m.common_rendered_view() : m.common_view_source()}
              data-tip-align="end"
              aria-label={showSource ? m.common_rendered_view() : m.common_view_source()}
              onClick={() => setShowSource((s) => !s)}
            >
              <Code size={14} />
            </IconButton>
          </>
        )}
        <IconButtonLink
          size="small"
          href={rawUrl}
          target="_blank"
          rel="noopener noreferrer"
          data-tip={m.artifacts_tab_open_raw_in_new_tab()}
          data-tip-align="end"
          aria-label={m.artifacts_tab_open_raw_in_new_tab()}
        >
          <ExternalLink size={14} />
        </IconButtonLink>
        <IconButton
          size="small"
          data-tip={m.artifacts_tab_delete_artifact()}
          data-tip-align="end"
          aria-label={m.artifacts_tab_delete_artifact()}
          onClick={() => {
            showConfirmDialog({
              title: m.artifacts_tab_delete_artifact(),
              description: m.artifact_delete_confirm({ path: ltr(entry.path) }),
              destructive: true,
              confirmLabel: m.chat_panel_delete(),
              onConfirm: () => onDelete(entry.path),
              onCancel: "close",
            });
          }}
        >
          <Trash2 size={14} />
        </IconButton>
      </div>
      <div className={`fpreview-body flex-1 min-h-0 ${isDoc && !showSource ? "flex flex-col overflow-hidden" : "overflow-auto"}`}>
        {body}
        {truncated && (
          <div className="file-view-note shrink-0 py-2.5 px-4 text-sm text-muted">
            {m.artifacts_tab_file_truncated({ size: fmtBytes(FILE_PREVIEW_BYTES) })}
          </div>
        )}
      </div>
    </div>
  );
}

function TreeRows({
  entries,
  depth,
  collapsed,
  selected,
  onToggle,
  onSelect,
  onOpenFile,
  onDelete,
  renamingPath,
  onContextMenu,
  onRename,
  onCancelRename,
}: {
  entries: ArtifactEntry[];
  depth: number;
  collapsed: Set<string>;
  selected: string | null;
  onToggle: (path: string) => void;
  onSelect: (path: string) => void;
  onOpenFile: (path: string) => void;
  onDelete: (path: string) => Promise<void>;
  renamingPath: string | null;
  onContextMenu: (event: FileContextMenuEvent, path: string) => void;
  onRename: (path: string, name: string) => void;
  onCancelRename: () => void;
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;

  return (
    <div className="flex w-full max-w-full min-w-0 flex-col items-stretch">
      {entries.map((e) => {
        const indent = { paddingInlineStart: 8 + Math.min(depth, TREE_MAX_INDENT_DEPTH) * 14 };
        if (e.isDir) {
          const open = !collapsed.has(e.path);
          return (
            <div key={e.path} className="min-w-0 max-w-full">
              <div className="file-tree-row flex w-full min-w-0 items-center gap-1.5 py-1 ps-2.5 pe-1.75 mac-titlebar:pe-2.25 border-0 bg-transparent text-text text-start cursor-pointer font-[inherit] [&:hover]:bg-panel [&_>_svg]:shrink-0 [&_>_svg]:text-subtext [&_>_svg.file-tree-chevron]:text-muted artifact-tree-row [&.selected]:bg-panel [&.selected:hover]:bg-panel [&:hover_.ft-row-delete]:opacity-100" style={indent} onClick={() => onToggle(e.path)}>
                <button
                  data-keyboard-item
                  data-keyboard-path={e.path}
                  aria-expanded={open}
                  className="file-tree-chevron text-muted shrink-0 [button&]:inline-flex [button&]:items-center [button&]:justify-center [button&]:size-3.5 [button&]:p-0 [button&]:border-0 [button&]:bg-transparent [button&_>_svg]:transition-transform [button&_>_svg]:duration-120 [button&_>_svg]:ease-standard [button&_>_svg.open]:rotate-90"
                  aria-label={open ? m.artifact_collapse_folder({ name: ltr(e.name) }) : m.artifact_expand_folder({ name: ltr(e.name) })}
                  onClick={(ev) => {
                    ev.stopPropagation();
                    onToggle(e.path);
                  }}
                >
                  <ChevronRight size={14} className={open ? "open" : ""} />
                </button>
                <span className="file-tree-name flex-1 min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{e.name}</span>
                <IconButton size="small"
                  className="ft-row-delete -my-1 opacity-35 focus-visible:opacity-100"
                  data-tip={m.artifacts_tab_delete_folder()}
                  data-tip-align="end"
                  aria-label={m.artifact_delete_folder_label({ name: ltr(e.name) })}
                  onClick={(ev) => {
                    ev.stopPropagation();
                    showConfirmDialog({
                      title: m.artifacts_tab_delete_folder(),
                      description: m.artifact_delete_confirm({ path: ltr(e.path) }),
                      destructive: true,
                      confirmLabel: m.chat_panel_delete(),
                      onConfirm: () => onDelete(e.path),
                      onCancel: "close",
                    });
                  }}
                >
                  <Trash2 size={14} />
                </IconButton>
              </div>
              {open && (e.children?.length ?? 0) > 0 && (
                <TreeRows
                  entries={e.children ?? []}
                  depth={depth + 1}
                  collapsed={collapsed}
                  selected={selected}
                  onToggle={onToggle}
                  onSelect={onSelect}
                  onOpenFile={onOpenFile}
                  onDelete={onDelete}
                  renamingPath={renamingPath}
                  onContextMenu={onContextMenu}
                  onRename={onRename}
                  onCancelRename={onCancelRename}
                />
              )}
            </div>
          );
        }

        if (renamingPath === e.path) {
          return (
            <div
              key={e.path}
              className="file-tree-row flex w-full min-w-0 items-center gap-1.5 py-1 ps-2.5 pe-1.75 mac-titlebar:pe-2.25 border-0 bg-transparent text-text text-start font-[inherit] artifact-tree-row"
              style={indent}
            >
              <FileTypeIcon name={e.name} />
              <FileRenameInput
                name={e.name}
                onCommit={(name) => onRename(e.path, name)}
                onCancel={onCancelRename}
              />
            </div>
          );
        }
        return (
          <button
            key={e.path}
            type="button"
            data-keyboard-item
            data-keyboard-path={e.path}
            className={`file-tree-row flex w-full min-w-0 items-center gap-1.5 py-1 ps-2.5 pe-1.75 mac-titlebar:pe-2.25 border-0 bg-transparent text-text text-start cursor-pointer font-[inherit] [&:hover]:bg-panel [&_>_svg]:shrink-0 [&_>_svg]:text-subtext [&_>_svg.file-tree-chevron]:text-muted artifact-tree-row [&.selected]:bg-panel [&.selected:hover]:bg-panel [&:hover_.ft-row-delete]:opacity-100 ${selected === e.path ? "selected" : ""}`}
            style={indent}
            title={m.a11y_artifact_preview({ path: ltr(e.path) })}
            aria-keyshortcuts="Space Enter"
            aria-pressed={selected === e.path}
            onClick={() => onSelect(e.path)}
            onDoubleClick={() => onOpenFile(e.path)}
            onContextMenu={(event) => {
              event.preventDefault();
              onSelect(e.path);
              onContextMenu(event, e.path);
            }}
            onAuxClick={(event) => {
              if (event.button !== 1) return;
              event.preventDefault();
              onSelect(e.path);
              onOpenFile(e.path);
            }}
            onKeyDown={(event) => {
              if (event.key === "ContextMenu" || matchesKeyboardEvent(event.nativeEvent, "Shift+F10")) {
                event.preventDefault();
                onSelect(e.path);
                onContextMenu(event, e.path);
                return;
              }
              if (event.key === " ") {
                event.preventDefault();
                event.stopPropagation();
                onSelect(e.path);
                return;
              }
              if (event.key !== "Enter") return;
              event.preventDefault();
              event.stopPropagation();
              onSelect(e.path);
              onOpenFile(e.path);
            }}
          >
            <FileTypeIcon name={e.name} />
            <span className="file-tree-name flex-1 min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{e.name}</span>
          </button>
        );
      })}
    </div>
  );
}

export function ArtifactsTab({
  project,
  artifacts,
  onOpenFile,
  canRenameFile,
  remote = false,
}: {
  project: Project;
  artifacts: ArtifactsListing | null;
  onOpenFile: (path: string, editing?: boolean) => void;
  canRenameFile: (path: string) => boolean;
  remote?: boolean;
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;

  const workspace = useWorkspace();
  const { revealArtifactInManager } = workspace.api;

  const runtime = useRuntime();
  const storageProjectId = runtime.kind === "ssh" ? `${encodeURIComponent(runtime.session.host)}:${project.id}` : project.id;
  const [selected, setSelected] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => initialCollapsed(storageProjectId));
  const [treeWidth, setTreeWidth] = useState(initialTreeWidth);
  const [contextMenu, setContextMenu] = useState<FileContextMenuTarget | null>(null);
  const [renamingPath, setRenamingPath] = useState<string | null>(null);
  const treeRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    try {
      localStorage.setItem(
        `${COLLAPSED_DIRS_KEY_PREFIX}${storageProjectId}`,
        JSON.stringify([...collapsed]),
      );
    } catch {
    }
  }, [storageProjectId, collapsed]);

  const resizeTree = (e: React.PointerEvent) => {
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    const rect = treeRef.current?.getBoundingClientRect();
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    const onMove = (ev: PointerEvent) => {
      const w = Math.round(ev.clientX - (rect?.left ?? 0));
      const clamped = Math.min(Math.max(w, TREE_MIN_WIDTH), TREE_MAX_WIDTH);
      setTreeWidth(clamped);
      try {
        localStorage.setItem(TREE_WIDTH_KEY, String(clamped));
      } catch {
      }
    };
    const stop = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.body.style.userSelect = prevUserSelect;
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };

  useEffect(() => {
    if (!selected || !artifacts) return;
    const entry = findArtifactEntry(artifacts.entries, selected);
    if (!entry || entry.isDir) setSelected(null);
  }, [selected, artifacts]);

  const toggle = (path: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  const remove = async (path: string) => {
    await mutDeleteArtifact.runAsHeadlessPromise(workspace, project.id, path, {});
  };

  const manage = (path: string, action: FileAction) => mutManageArtifactFile.run(workspace, project.id, path, action);

  const copyPath = (path: string) => {
    if (artifacts) copyFilePath(artifacts.dir, path);
  };

  const reveal = async (path: string) => {
    try {
      await revealArtifactInManager(project.id, path);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };

  if (!artifacts) {
    return (
      <div className="files-tab h-full min-h-0 flex bg-background">
        <LoadingRow className="p-5">
          <Spinner /> {m.artifacts_tab_loading_artifacts()}
        </LoadingRow>
      </div>
    );
  }

  const tree = (entries: ArtifactEntry[]) => (
    <TreeRows
      entries={entries}
      depth={0}
      collapsed={collapsed}
      selected={selected}
      onToggle={toggle}
      onSelect={setSelected}
      onOpenFile={onOpenFile}
      onDelete={remove}
      renamingPath={renamingPath}
      onContextMenu={(event, path) => {
        setContextMenu(fileContextMenuTarget(event, path));
      }}
      onRename={(path, name) => {
        setRenamingPath(null);
        manage(path, { action: "rename", newName: name });
      }}
      onCancelRename={() => setRenamingPath(null)}
    />
  );
  const selectedEntry = selected ? findArtifactEntry(artifacts.entries, selected) : null;

  if (artifacts.entries.length === 0) {
    return (
      <WorkspaceEmptyState
        icon={Package}
        title={m.artifacts_tab_no_artifacts_yet()}
        description={m.artifacts_tab_this_is_the_project_s_durable_output_space()}
      />
    );
  }

  return (
    <div className="files-tab h-full min-h-0 flex bg-background @container">
      <div className="ftree-pane relative shrink-0 flex flex-col min-h-0 border-s border-s-border-variant border-e border-e-border-variant bg-background [@container((max-width:_720px))]:!w-full" ref={treeRef} style={{ width: treeWidth }}>
        <div className="ftree-resizer absolute -end-[3px] top-0 bottom-0 w-1.5 cursor-col-resize z-30 [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover [@container((max-width:_720px))]:hidden" onPointerDown={resizeTree} />
        <div data-keyboard-list className="ftree-scroll flex-1 min-h-0 overflow-y-auto file-tree py-1.5 px-0 text-sm">
          {tree(artifacts.entries)}
          {artifacts.truncated && (
            <p className="files-truncated m-0 py-2 px-3.5 text-sm text-muted">{m.artifacts_tab_listing_truncated_the_folder_has_more_artifacts()}</p>
          )}
        </div>
      </div>
      {selectedEntry ? (
        <PreviewPane
          key={selectedEntry.path}
          projectId={project.id}
          entry={selectedEntry}
          onOpenFile={onOpenFile}
          onDelete={remove}
          artifactEntries={artifacts.entries}
        />
      ) : (
        <div className="fpreview flex-1 min-w-0 flex flex-col min-h-0 bg-background fpreview-none items-center justify-center gap-2 text-sm text-muted [@container((max-width:_720px))]:hidden">
          <MousePointerClick size={22} strokeWidth={1.5} />
          <span>{m.artifacts_tab_click_an_artifact_to_view_it()}</span>
        </div>
      )}
      {contextMenu && (
        <FileContextMenu
          target={contextMenu}
          onOpen={() => onOpenFile(contextMenu.path)}
          onReveal={remote ? undefined : () => void reveal(contextMenu.path)}
          onRename={canRenameFile(contextMenu.path) ? () => setRenamingPath(contextMenu.path) : undefined}
          onDuplicate={() => manage(contextMenu.path, { action: "duplicate" })}
          onCopyPath={() => copyPath(contextMenu.path)}
          onDelete={() => {
            showConfirmDialog({
              title: m.artifacts_tab_delete_artifact(),
              description: m.artifact_delete_confirm({ path: ltr(contextMenu.path) }),
              destructive: true,
              confirmLabel: m.chat_panel_delete(),
              onConfirm: () => remove(contextMenu.path),
              onCancel: "close",
            });
          }}
          onClose={() => setContextMenu(null)}
        />
      )}
    </div>
  );
}
