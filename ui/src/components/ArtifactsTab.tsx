import { useRuntime } from "../RemoteRuntime";
import { useWorkspace } from "../workspace";

import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import { WorkspaceEmptyState } from "./WorkspaceEmptyState";
import { useQuery } from "@tanstack/react-query";

import { m } from "../paraglide/messages.js";
import { fmtBytes, ltr } from "../i18n";
import { getLocale } from "../paraglide/runtime.js";
import {
  ArrowDownWideNarrow,
  ChevronRight,
  ExternalLink,
  Code,
  Filter,
  MousePointerClick,
  Package,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import rehypeKatex from "rehype-katex";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import { FILE_PREVIEW_BYTES, type ArtifactEntry, type FileAction, type Project, type ProjectArtifacts } from "../api";
import { mutDeleteArtifact, mutManageArtifactFile } from "../queries/files";
import { CodeView } from "./CodeView";
import { FileTypeIcon, isMarkdownFile, isVideoFile } from "./FileTypeIcon";
import { MediaPreview, mediaPreviewKind, type MediaPreviewKind } from "./MediaPreview";
import { MediaToolbarSlot } from "./mediaToolbar";
import { mediaUnavailable } from "./MediaUnavailable";
import { normalizeMarkdownForRendering } from "../markdownNormalization";
import { isExternalMarkdownTarget, rehypeNetworkImages, resolveMarkdownTarget } from "../markdownTarget";
import { remarkFigures } from "../remarkFigures";
import { useFileVersion } from "../useFileVersion";
import { mdCodeComponents, remarkMathOptions, stableComponents } from "./Md";
import { ImageMenu, VideoMenu } from "./ImageMenu";
import { matchPluginViewer, PluginViewerFrame } from "./PluginViewerFrame";
import { fileNameOf } from "../download";
import { filterArtifactEntries, sortArtifactEntries, type ArtifactOrder } from "./artifactTreeModel";
import { OptionPicker } from "./ModelPicker";
import {
  FileContextMenu,
  FileRenameInput,
  copyFilePath,
  fileContextMenuTarget,
  type FileContextMenuEvent,
  type FileContextMenuTarget,
} from "./FileTreeActions";
import { IconButton, IconButtonLink, LoadingRow, showAlert, Spinner, Tooltip } from "./ui";

/** Drop a leading YAML frontmatter block so it doesn't render as markdown. */
function stripFrontmatter(md: string): string {
  if (!md.startsWith("---")) return md;
  const end = md.indexOf("\n---", 3);
  return end === -1 ? md : md.slice(end + 4).replace(/^\r?\n/, "");
}

/** Tree pane width: draggable divider, persisted across reloads. */
const TREE_WIDTH_KEY = "orx:files-tree-width";
const COLLAPSED_DIRS_KEY_PREFIX = "orx:artifacts-collapsed:";
const TREE_MIN_WIDTH = 180;
const TREE_MAX_WIDTH = 320;
const TREE_MAX_INDENT_DEPTH = 8;
const TREE_DEFAULT_WIDTH = 280;
const NO_COLLAPSED_DIRS = new Set<string>();

function initialTreeWidth(): number {
  try {
    const w = Number(localStorage.getItem(TREE_WIDTH_KEY));
    if (Number.isFinite(w) && w >= TREE_MIN_WIDTH && w <= TREE_MAX_WIDTH) return w;
  } catch {
    // storage unavailable — fall through to the default
  }
  return TREE_DEFAULT_WIDTH;
}

function initialCollapsed(projectId: string): Set<string> {
  try {
    const raw = localStorage.getItem(`${COLLAPSED_DIRS_KEY_PREFIX}${projectId}`);
    if (!raw) return new Set();
    const value: unknown = JSON.parse(raw);
    if (!Array.isArray(value)) return new Set();
    return new Set(value.filter((path): path is string => typeof path === "string"));
  } catch {
    return new Set();
  }
}

/** Depth-first lookup of a tree entry by its directory-relative path. */
export function findArtifactEntry(entries: ArtifactEntry[], path: string): ArtifactEntry | null {
  for (const e of entries) {
    if (e.path === path) return e;
    if (e.isDir && path.startsWith(e.path + "/")) {
      const hit = findArtifactEntry(e.children ?? [], path);
      if (hit) return hit;
    }
  }
  return null;
}

function ArtifactVideo({ url, alt, name }: { url: string; alt: string; name: string }) {
  const [failed, setFailed] = useState(false);
  const disabled = mediaUnavailable();
  useEffect(() => setFailed(false), [url]);
  if (disabled || failed) {
    return (
      <span className="my-2 block rounded-sm border border-border-variant bg-surface px-3 py-2 text-sm text-subtext">
        {disabled ? m.media_preview_install_runtime() : m.media_preview_this_browser_can_t_preview_this_media_format()}{" "}
        <a href={url} download={name}>{m.media_preview_download()} {ltr(name)}</a>
      </span>
    );
  }
  return (
    <VideoMenu src={url} name={name}>
      <video
        src={url}
        aria-label={alt || name}
        controls
        playsInline
        preload="metadata"
        onError={() => setFailed(true)}
      />
    </VideoMenu>
  );
}

/** Artifact markdown with relative image/link paths rewritten to the raw
 * artifact endpoint, scoped to the markdown file's parent directory. */
export function ArtifactMarkdown({
  projectId,
  folder,
  markdown,
  entries,
}: {
  projectId: string;
  folder: string;
  markdown: string;
  entries: ArtifactEntry[];
}) {
  const { artifactUrl } = useWorkspace().api;
  // Artifact writes refresh `src` through this ref; a new `img` type would remount images.
  const entriesRef = useRef(entries);
  entriesRef.current = entries;
  const components = useMemo((): Components => {
    const resolve = (src: string) => {
      if (isExternalMarkdownTarget(src)) return src;
      const target = resolveMarkdownTarget(folder, src);
      if (!target) return null;
      const query = new URLSearchParams(target.query);
      query.delete("path");
      const querySuffix = query.toString();
      const entry = findArtifactEntry(entriesRef.current, target.path);
      const version = entry ? `&v=${entry.modifiedAt}:${entry.size}` : "";
      return `${artifactUrl(projectId, target.path)}${querySuffix ? `&${querySuffix}` : ""}${version}${target.hash}`;
    };
    return {
      // In-page anchors (headings, GFM footnotes) keep their hash href
      // and stay in the page; everything else resolves + opens a tab.
      a: ({ href, children, ...rest }) => {
        const isHash = !href || href.startsWith("#");
        const resolved = isHash ? href : resolve(href);
        if (!resolved) return <span>{children}</span>;
        return (
          <a
            {...rest}
            href={resolved}
            {...(isHash ? {} : { target: "_blank", rel: "noopener noreferrer" })}
          >
            {children}
          </a>
        );
      },
      img: ({ src, alt }) => {
        if (!src || typeof src !== "string") return null;
        const url = resolve(src);
        if (!url) return null;
        if (isVideoFile(src)) {
          return (
            <span className="artifact-img">
              <ArtifactVideo url={url} alt={alt ?? ""} name={fileNameOf(src)} />
              {alt && <span className="artifact-img-caption">{alt}</span>}
            </span>
          );
        }
        return (
          <ImageMenu src={url} name={fileNameOf(src)}>
            <a href={url} target="_blank" rel="noopener noreferrer" className="artifact-img">
              <img src={url} alt={alt ?? ""} loading="lazy" />
              {alt && <span className="artifact-img-caption">{alt}</span>}
            </a>
          </ImageMenu>
        );
      },
      ...stableComponents,
      ...mdCodeComponents,
    };
  }, [projectId, folder]);
  return (
    <div className="md min-w-0 wrap-anywhere text-text leading-relaxed [&_>_*:first-child]:mt-0 [&_>_*:last-child]:mb-0 [&_p]:my-2.5 [&_p]:mx-0 [&_strong]:text-text [&_strong]:font-semibold [&_pre]:bg-surface [&_pre]:border [&_pre]:border-border-muted [&_pre]:rounded-md [&_pre]:py-2 [&_pre]:px-3 [&_pre]:overflow-x-auto [&_pre]:text-sm [&_pre]:text-text [&_code]:font-mono [&_code]:text-sm [&_code]:font-normal [&_code]:text-text [&_code]:bg-surface [&_code]:border [&_code]:border-border-variant [&_code]:rounded-xs [&_code]:py-px [&_code]:px-1 [&_.katex]:text-prose-emphasis [&_.katex-display]:my-3 [&_.katex-display]:mx-0 [&_.katex-display]:overflow-x-auto [&_.katex-display]:overflow-y-hidden [&_.katex-display]:py-0.5 [&_.katex-display]:px-0 [&_.file-chip]:inline-flex [&_.file-chip]:items-center [&_.file-chip]:gap-1 [&_.file-chip]:max-w-full [&_.file-chip]:my-0 [&_.file-chip]:mx-px [&_.file-chip]:py-0 [&_.file-chip]:px-1.5 [&_.file-chip]:align-baseline [&_.file-chip]:font-mono [&_.file-chip]:text-sm [&_.file-chip]:font-medium [&_.file-chip]:text-text [&_.file-chip]:bg-panel [&_.file-chip]:border [&_.file-chip]:border-border-variant [&_.file-chip]:rounded-xs [&_.file-chip]:cursor-pointer [&_.file-chip:hover:not(:disabled)]:bg-surface [&_.file-chip_svg]:flex-none [&_.file-chip_svg]:opacity-60 [&_.file-chip-label]:max-w-65 [&_.file-chip-label]:overflow-hidden [&_.file-chip-label]:text-ellipsis [&_.file-chip-label]:whitespace-nowrap [&_.run-chip_svg]:opacity-100 [&_.run-chip_svg]:text-subtext [&_pre_code]:bg-none [&_pre_code]:bg-transparent [&_pre_code]:border-0 [&_pre_code]:text-inherit [&_pre_code]:p-0 [&_pre_code]:font-normal [&_h1]:text-text [&_h1]:font-semibold [&_h2]:text-text [&_h2]:font-semibold [&_h3]:text-text [&_h3]:font-semibold [&_h4]:text-text [&_h4]:font-semibold [&_ul]:my-1.5 [&_ul]:mx-0 [&_ul]:ps-5.5 [&_ol]:my-1.5 [&_ol]:mx-0 [&_ol]:ps-5.5 [&_li::marker]:text-subtext [&_table]:border-collapse [&_table]:text-sm [&_table]:my-2.5 [&_table]:mx-0 [&_table]:border [&_table]:border-border [&_table]:rounded-md [&_th]:border-b [&_th]:border-b-border-variant [&_th]:py-2 [&_th]:px-3.5 [&_th]:text-start [&_th]:text-text [&_th]:break-normal [&_th]:break-words [&_td]:border-b [&_td]:border-b-border-variant [&_td]:py-2 [&_td]:px-3.5 [&_td]:text-start [&_td]:text-text [&_td]:break-normal [&_td]:break-words [&_tr:last-child_td]:border-b-0 [&_thead_th]:bg-surface [&_thead_th]:font-medium [&_thead_th]:text-text [&_thead_th]:border-b [&_thead_th]:border-b-border [&_tbody_tr:hover_td]:bg-surface [&_blockquote]:my-1.5 [&_blockquote]:mx-0 [&_blockquote]:pt-0.5 [&_blockquote]:pe-0 [&_blockquote]:pb-0.5 [&_blockquote]:ps-2.5 [&_blockquote]:border-s-[3px] [&_blockquote]:border-s-border [&_blockquote]:text-subtext [:is(&,_.openresearch-diff,_.file-view)_.token.comment]:italic [:is(&,_.openresearch-diff,_.file-view)_.token.prolog]:italic [:is(&,_.openresearch-diff,_.file-view)_.token.cdata]:italic [:is(&,_.openresearch-diff,_.file-view)_.token.operator]:text-syntax-cyan [:is(&,_.openresearch-diff,_.file-view)_.token.entity]:text-syntax-cyan [:is(&,_.openresearch-diff,_.file-view)_.token.url]:text-syntax-cyan [:is(&,_.openresearch-diff,_.file-view)_.token.comment]:text-syntax-comment [:is(&,_.openresearch-diff,_.file-view)_.token.prolog]:text-syntax-comment [:is(&,_.openresearch-diff,_.file-view)_.token.cdata]:text-syntax-comment [:is(&,_.openresearch-diff,_.file-view)_.token.punctuation]:text-syntax-text [:is(&,_.openresearch-diff,_.file-view)_.token.property]:text-syntax-red [:is(&,_.openresearch-diff,_.file-view)_.token.tag]:text-syntax-red [:is(&,_.openresearch-diff,_.file-view)_.token.deleted]:text-syntax-red [:is(&,_.openresearch-diff,_.file-view)_.token.constant]:text-syntax-orange [:is(&,_.openresearch-diff,_.file-view)_.token.symbol]:text-syntax-orange [:is(&,_.openresearch-diff,_.file-view)_.token.boolean]:text-syntax-orange [:is(&,_.openresearch-diff,_.file-view)_.token.number]:text-syntax-orange [:is(&,_.openresearch-diff,_.file-view)_.token.selector]:text-syntax-green [:is(&,_.openresearch-diff,_.file-view)_.token.attr-name]:text-syntax-green [:is(&,_.openresearch-diff,_.file-view)_.token.char]:text-syntax-green [:is(&,_.openresearch-diff,_.file-view)_.token.inserted]:text-syntax-green [:is(&,_.openresearch-diff,_.file-view)_.token.string]:text-syntax-green [:is(&,_.openresearch-diff,_.file-view)_.token.builtin]:text-syntax-yellow [:is(&,_.openresearch-diff,_.file-view)_.token.atrule]:text-syntax-orange [:is(&,_.openresearch-diff,_.file-view)_.token.attr-value]:text-syntax-orange [:is(&,_.openresearch-diff,_.file-view)_.token.keyword]:text-syntax-purple [:is(&,_.openresearch-diff,_.file-view)_.token.function]:text-syntax-blue [:is(&,_.openresearch-diff,_.file-view)_.token.decorator]:text-syntax-blue [:is(&,_.openresearch-diff,_.file-view)_.token.def]:text-syntax-blue [:is(&,_.openresearch-diff,_.file-view)_.token.class-name]:text-syntax-yellow [:is(&,_.openresearch-diff,_.file-view)_.token.namespace]:text-syntax-yellow [:is(&,_.openresearch-diff,_.file-view)_.token.regex]:text-syntax-green [:is(&,_.openresearch-diff,_.file-view)_.token.important]:text-syntax-red [:is(&,_.openresearch-diff,_.file-view)_.token.variable]:text-syntax-red [:is(&,_.openresearch-diff,_.file-view)_.token.parameter]:text-syntax-text artifact-md text-lg [&_h1]:text-4xl [&_h1]:leading-tight [&_h1]:mt-7 [&_h1]:mx-0 [&_h1]:mb-3.5 [&_h2]:text-3xl [&_h2]:leading-tight [&_h2]:mt-7 [&_h2]:mx-0 [&_h2]:mb-2.5 [&_h3]:text-xl [&_h3]:leading-snug [&_h3]:mt-5.5 [&_h3]:mx-0 [&_h3]:mb-2 [&_h4]:text-lg [&_h4]:leading-snug [&_h4]:mt-4.5 [&_h4]:mx-0 [&_h4]:mb-1.5 [&_table]:block [&_table]:w-max [&_table]:max-w-full [&_table]:overflow-x-auto [&_.artifact-img]:block [&_.artifact-img]:my-3 [&_.artifact-img]:mx-0 [&_.artifact-img_img]:max-w-full [&_.artifact-img_img]:h-auto [&_.artifact-img_img]:border [&_.artifact-img_img]:border-border [&_.artifact-img_img]:rounded-sm [&_.artifact-img_video]:block [&_.artifact-img_video]:max-w-full [&_.artifact-img_video]:max-h-[min(480px,60vh)] [&_.artifact-img_video]:h-auto [&_.artifact-img_video]:border [&_.artifact-img_video]:border-border [&_.artifact-img_video]:rounded-sm [&_.artifact-img-caption]:block [&_.artifact-img-caption]:mt-1 [&_.artifact-img-caption]:text-center [&_.artifact-img-caption]:text-sm [&_.artifact-img-caption]:text-subtext [&_figure_.artifact-img-caption]:hidden">
      <ReactMarkdown
        remarkPlugins={[remarkGfm, [remarkMath, remarkMathOptions], remarkFigures]}
        rehypePlugins={[rehypeNetworkImages, rehypeKatex]}
        components={components as any}
      >
        {normalizeMarkdownForRendering(stripFrontmatter(markdown))}
      </ReactMarkdown>
    </div>
  );
}

type PreviewKind = "markdown" | MediaPreviewKind | "text" | "download";

function previewKind(entry: ArtifactEntry): PreviewKind {
  if (entry.presentation === "text" && isMarkdownFile(entry.name)) return "markdown";
  return mediaPreviewKind(entry.presentation) ??
    (entry.presentation === "text" || entry.presentation === "unknown" ? "text" : "download");
}

/** Fetched body for kinds that need text: markdown or raw text. */
function useTextBody(projectId: string, entry: ArtifactEntry, kind: PreviewKind, version: string | null) {
  const { getArtifactFileTextQuery } = useWorkspace().queries;
  const { queryClient } = useWorkspace();

  const wantsText = kind === "markdown" || (kind === "text" && entry.size <= FILE_PREVIEW_BYTES);
  const options = getArtifactFileTextQuery(projectId, entry.path);
  const query = useQuery({ ...options, enabled: wantsText, subscribed: wantsText });
  const previous = useRef({ projectId, path: entry.path, modifiedAt: entry.modifiedAt, size: entry.size, version });
  useEffect(() => {
    const old = previous.current;
    previous.current = { projectId, path: entry.path, modifiedAt: entry.modifiedAt, size: entry.size, version };
    if (wantsText && old.projectId === projectId && old.path === entry.path
      && (old.modifiedAt !== entry.modifiedAt || old.size !== entry.size || (old.version !== null && old.version !== version))) {
      void queryClient.invalidateQueries({ queryKey: options.queryKey, exact: true });
    }
  }, [projectId, entry.path, entry.modifiedAt, entry.size, version, wantsText]);
  const body = query.data;
  return {
    text: body && !body.binary ? body.content : null,
    binary: body?.binary ?? false,
    truncated: body?.truncated ?? false,
    error: body ? null : query.error?.message ?? (body === null ? m.artifacts_not_found() : null),
    wantsText,
  };
}

/** Right pane: the selected artifact rendered inline — markdown as a document,
 * images/PDFs directly, and everything else as code. */
function PreviewPane({
  projectId,
  entry,
  onDelete,
  artifactEntries,
}: {
  projectId: string;
  entry: ArtifactEntry;
  onDelete: (path: string) => Promise<void>;
  artifactEntries: ArtifactEntry[];
}) {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const { artifactUrl } = workspace.api;
  const plugins = useQuery(workspace.queries.listPluginsQuery()).data;
  const pluginViewer = matchPluginViewer(plugins, entry.name);

  const kind = previewKind(entry);
  const version = useFileVersion(artifactUrl(projectId, entry.path));
  const { text, binary, truncated, error, wantsText } = useTextBody(projectId, entry, kind, version);
  const [showSource, setShowSource] = useState(false);
  const [mediaToolbarSlot, setMediaToolbarSlot] = useState<HTMLDivElement | null>(null);
  const isDoc = kind === "markdown";
  const canToggleSource = isDoc || (pluginViewer != null && wantsText && !binary);
  const mdFolder = entry.path.split("/").slice(0, -1).join("/");
  const rawUrl = `${artifactUrl(projectId, entry.path)}&v=${encodeURIComponent(version ?? `${entry.modifiedAt}:${entry.size}`)}`;

  let body: ReactNode;
  if (pluginViewer && !showSource && (!wantsText || binary || text !== null || error != null)) {
    body = error && wantsText && !binary ? (
      <div className="file-view-note py-2.5 px-4 text-sm text-muted">{m.artifacts_tab_failed_to_load()} {ltr(error)}</div>
    ) : (
      <PluginViewerFrame
        pluginId={pluginViewer.pluginId}
        viewer={pluginViewer.viewer}
        fileUrl={rawUrl}
        fileName={entry.name}
        textContent={wantsText && !binary ? text : undefined}
      />
    );
  } else if (pluginViewer && !showSource) {
    body = (
      <LoadingRow>
        <Spinner /> {m.artifacts_tab_loading()}
      </LoadingRow>
    );
  } else if (kind === "image" || kind === "audio" || kind === "video" || kind === "pdf") {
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
    body = <ArtifactMarkdown projectId={projectId} folder={mdFolder} markdown={text} entries={artifactEntries} />;
  } else {
    body = <CodeView text={text} path={entry.path} />;
  }

  return (
    // `file-view` scopes the shared syntax-token colors onto the code view.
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
        {canToggleSource && (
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
      <div className={`fpreview-body flex-1 min-h-0 overflow-auto [&.doc]:pt-4.5 [&.doc]:px-7 [&.doc]:pb-12 [&.doc_.artifact-md]:max-w-readable [&.doc_.artifact-md]:my-0 [&.doc_.artifact-md]:mx-auto ${isDoc && !showSource && !pluginViewer ? "doc" : ""}`}>
        {body}
        {truncated && (
          <div className="file-view-note py-2.5 px-4 text-sm text-muted">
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
              <div className="file-tree-row flex w-full min-w-0 items-center gap-1.5 py-1 px-2.5 border-0 bg-transparent text-text text-start cursor-pointer font-[inherit] [&:hover]:bg-panel [&_>_svg]:shrink-0 [&_>_svg]:text-subtext [&_>_svg.file-tree-chevron]:text-muted artifact-tree-row [&.selected]:bg-panel [&.selected:hover]:bg-panel [&:hover_.ft-row-delete]:opacity-100" style={indent} onClick={() => onToggle(e.path)}>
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
                  className="ft-row-delete opacity-35 focus-visible:opacity-100"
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
                  <Trash2 size={12} />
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

        // Artifacts keeps preview in this split view; explicit opens use file tabs.
        if (renamingPath === e.path) {
          return (
            <div
              key={e.path}
              className="file-tree-row flex w-full min-w-0 items-center gap-1.5 py-1 px-2.5 border-0 bg-transparent text-text text-start font-[inherit] artifact-tree-row"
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
            className={`file-tree-row flex w-full min-w-0 items-center gap-1.5 py-1 px-2.5 border-0 bg-transparent text-text text-start cursor-pointer font-[inherit] [&:hover]:bg-panel [&_>_svg]:shrink-0 [&_>_svg]:text-subtext [&_>_svg.file-tree-chevron]:text-muted artifact-tree-row [&.selected]:bg-panel [&.selected:hover]:bg-panel [&:hover_.ft-row-delete]:opacity-100 ${selected === e.path ? "selected" : ""}`}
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

/** Middle-pane Artifacts tab — a split explorer over the project's durable outputs
 * on disk. Tree on the left; the selected entry renders inline on the right
 * (markdown as documents, images and PDFs directly, code as highlighted source). */
export function ArtifactsTab({
  project,
  artifacts,
  onOpenFile,
  canRenameFile,
  remote = false,
}: {
  project: Project;
  artifacts: ProjectArtifacts | null;
  onOpenFile: (path: string) => void;
  canRenameFile: (path: string) => boolean;
  /** The dashboard is connected to a remote instance; OS actions would run there. */
  remote?: boolean;
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;

  const workspace = useWorkspace();
  const { revealArtifactInManager } = workspace.api;

  const runtime = useRuntime();
  const storageProjectId = runtime.kind === "ssh" ? `${encodeURIComponent(runtime.session.host)}:${project.id}` : project.id;
  const [selected, setSelected] = useState<string | null>(null);
  // Folders are open by default — including ones that appear later — so this
  // tracks what the user closed instead.
  const [collapsed, setCollapsed] = useState<Set<string>>(() => initialCollapsed(storageProjectId));
  const [treeWidth, setTreeWidth] = useState(initialTreeWidth);
  const [contextMenu, setContextMenu] = useState<FileContextMenuTarget | null>(null);
  const [renamingPath, setRenamingPath] = useState<string | null>(null);
  const [order, setOrder] = useState<ArtifactOrder>("name");
  const [filter, setFilter] = useState("");
  // Folders closed while a filter is active; the saved set stays untouched.
  const [filterCollapsed, setFilterCollapsed] = useState(NO_COLLAPSED_DIRS);
  const [filterOpen, setFilterOpen] = useState(false);
  const filterInputRef = useRef<HTMLInputElement>(null);
  const treeRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    try {
      localStorage.setItem(
        `${COLLAPSED_DIRS_KEY_PREFIX}${storageProjectId}`,
        JSON.stringify([...collapsed]),
      );
    } catch {
      // best-effort persistence
    }
  }, [storageProjectId, collapsed]);

  // Drag the divider to resize the tree pane; width persists across reloads.
  // Mirrors App's end-panel resizer: capture the pointer so views under the
  // cursor don't steal the drag, and suppress text selection while dragging.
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
        // best-effort persistence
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

  // Clear a selection that vanished or became a directory on disk.
  useEffect(() => {
    if (!selected || !artifacts) return;
    const entry = findArtifactEntry(artifacts.entries, selected);
    if (!entry || entry.isDir) setSelected(null);
  }, [selected, artifacts]);

  const sortedEntries = useMemo(
    () => (artifacts ? sortArtifactEntries(artifacts.entries, order) : []),
    [artifacts, order],
  );
  const visibleEntries = useMemo(
    () => (filter.trim() ? filterArtifactEntries(sortedEntries, filter) : sortedEntries),
    [sortedEntries, filter],
  );
  const filterActive = filter.trim() !== "";
  // Each new filter shows every match expanded — the user's saved collapsed
  // set would hide what they just searched for.
  const treeCollapsed = filterActive ? filterCollapsed : collapsed;
  const changeFilter = (next: string) => {
    setFilter(next);
    setFilterCollapsed(NO_COLLAPSED_DIRS);
  };
  const toggle = (path: string) =>
    (filterActive ? setFilterCollapsed : setCollapsed)((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  useEffect(() => {
    if (filterOpen) filterInputRef.current?.focus();
  }, [filterOpen]);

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
      collapsed={treeCollapsed}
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
        <div className="pane-toolbar flex shrink-0 flex-col gap-2 bg-background px-3 pt-2.5 pb-2">
          <div className="artifacts-toolbar-controls flex w-full items-center gap-1">
            <Tooltip interactive content={m.history_order()}>
              <OptionPicker
                triggerIcon={<ArrowDownWideNarrow size={16} />}
                choices={[
                  { id: "name", label: m.artifacts_order_name() },
                  { id: "oldest", label: m.history_order_oldest() },
                  { id: "newest", label: m.history_order_newest() },
                ]}
                value={order}
                header={m.history_order()}
                title={m.history_order()}
                variant="bare"
                dropDown
                align="left"
                onSelect={(id) => {
                  if (id === "newest" || id === "oldest" || id === "name") setOrder(id);
                }}
              />
            </Tooltip>
            <span className="flex-1" />
            <Tooltip interactive content={m.artifacts_filter()}>
              <IconButton
                size="small"
                active={filterActive}
                className="artifacts-filter-trigger [&.active]:text-text"
                aria-label={m.artifacts_filter()}
                aria-pressed={filterOpen}
                onClick={() => {
                  setFilterOpen((open) => !open);
                  if (filterOpen) changeFilter("");
                }}
              >
                <Filter size={16} strokeWidth={2.5} />
              </IconButton>
            </Tooltip>
          </div>
          {filterOpen && (
            <div className="relative flex w-full items-center">
              <input
                ref={filterInputRef}
                className="artifacts-filter-input h-7 w-full rounded-md border border-border bg-background ps-2 pe-7 text-sm text-text outline-none [&:focus]:border-focus-border"
                placeholder={m.artifacts_filter_placeholder()}
                aria-label={m.artifacts_filter()}
                value={filter}
                onChange={(event) => changeFilter(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Escape") {
                    changeFilter("");
                    setFilterOpen(false);
                  }
                }}
              />
              {filterActive && (
                <IconButton
                  size="small"
                  className="absolute end-0.5"
                  aria-label={m.artifacts_filter_clear()}
                  onClick={() => changeFilter("")}
                >
                  <X size={13} />
                </IconButton>
              )}
            </div>
          )}
        </div>
        <div data-keyboard-list className="ftree-scroll flex-1 min-h-0 overflow-y-auto file-tree py-1.5 px-0 text-sm">
          {tree(visibleEntries)}
          {artifacts.truncated && (
            <p className="files-truncated m-0 py-2 px-3.5 text-sm text-muted">{m.artifacts_tab_listing_truncated_the_folder_has_more_artifacts()}</p>
          )}
          {visibleEntries.length === 0 && artifacts.entries.length > 0 && (
            <p className="m-0 py-2 px-3.5 text-sm text-muted">{m.artifacts_filter_no_match()}</p>
          )}
        </div>
      </div>
      {selectedEntry ? (
        // Keyed by path so per-file view state (source toggle, fetched body)
        // starts fresh on every selection instead of leaking across artifacts.
        <PreviewPane
          key={selectedEntry.path}
          projectId={project.id}
          entry={selectedEntry}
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
