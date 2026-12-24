import { useWorkspace } from "../workspace";

import { useQuery } from "@tanstack/react-query";
import { useFileManagerLabel } from "./useFileManagerLabel";
import { mutSaveArtifactFile, mutSaveProjectFile, type LoadedFile } from "../queries/files";

import { m } from "../paraglide/messages.js";
import { fmtBytes, ltr } from "../i18n";

import {
  Check,
  Code,
  Copy,
  Download,
  ExternalLink,
  FileOutput,
  FileText,
  FolderOpen,
  GitBranch,
  Pencil,
  X,
} from "lucide-react";
import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { formatForDisplay, useHotkey } from "@tanstack/react-hotkeys";
import { FILE_PREVIEW_BYTES, FileChangedError } from "../api";
import type { ArtifactEntry } from "../api.gen";
import { useFileVersion } from "../useFileVersion";
import {
  conflictAfterRefresh,
  confirmingFileDiscard,
  createFileBuffer,
  fileBufferContent,
  isDirtyFileBuffer,
  normalizedFileContent,
  updateFileDraft,
  type FileBufferSession,
} from "../fileSync";
import { useLatexCompile } from "../useLatexCompile";
import { useOverleafSync } from "../useOverleafSync";
import {
  documentAssetTarget,
  isExternalMarkdownTarget,
  markdownTargetUrl,
  nativeMarkdownPath,
  resolveMarkdownTarget,
  splitLineSuffix,
  type ImageCandidate,
} from "../markdownTarget";
import { CodeView } from "./CodeView";
import { CodeEditor } from "./CodeEditor";
import { FileFind } from "./FileFind";
import { appHotkeys } from "../hotkeys";
import { CurrentTabContext } from "../currentTab";
import { commandRegion, subscribeCommandRegion } from "../keyboardRegion";
import { MarkdownEditor } from "./MarkdownEditor";
import { findArtifactEntry } from "./ArtifactsTab";
import type { TabOpenIntent } from "../tabPreview";
import { CsvTable } from "./CsvTable";
import { FileTypeIcon, isCsvFile, isHtmlFile, isLatexFile, isMarkdownFile } from "./FileTypeIcon";
import { HtmlPreview } from "./HtmlPreview";
import { OverleafButton } from "./OverleafPanel";
import { MediaPreview, mediaPreviewKind } from "./MediaPreview";
import { MediaToolbarSlot } from "./mediaToolbar";
import { Button, IconButton, IconButtonLink, Spinner, showAlert } from "./ui";

const NO_ARTIFACT_ENTRIES: ArtifactEntry[] = [];

export interface FileScrollPosition {
  top: number;
  left: number;
}

function CopyableCommand({ command }: { command: string }) {
  const [state, setState] = useState<"idle" | "copied" | "select">("idle");
  const codeRef = useRef<HTMLElement>(null);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command);
      setState("copied");
      setTimeout(() => setState("idle"), 1500);
    } catch {
      const node = codeRef.current;
      if (node) {
        const range = document.createRange();
        range.selectNodeContents(node);
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(range);
      }
      setState("select");
      setTimeout(() => setState("idle"), 4000);
    }
  };

  return (
    <div className="mt-2 flex items-center gap-2">
      <code
        ref={codeRef}
        className="font-mono text-xs text-text bg-panel border border-border-variant rounded-xs py-1 px-2"
      >
        {command}
      </code>
      <IconButton
        data-tip={
          state === "copied"
            ? m.common_copied()
            : state === "select"
              ? m.file_viewer_selected_copy_shortcut({ shortcut: formatForDisplay("Mod+C") })
              : m.file_viewer_copy_command()
        }
        aria-label={m.file_viewer_copy_install_command()}
        onClick={() => void copy()}
      >
        {state === "copied" ? <Check size={14} /> : <Copy size={14} />}
      </IconButton>
    </div>
  );
}

function useOsFileAction(run: () => Promise<unknown>) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const trigger = async () => {
    setBusy(true);
    setError(null);
    try {
      await run();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, trigger };
}

export function FileViewer({
  projectId,
  path,
  source = "repo",
  sessionId,
  gitRef,
  line,
  branchLabel,
  onOpenFile,
  scrollPosition,
  onScrollPositionChange,
  lineScrollRequest,
  onLineScrollRequestHandled,
  onEdit,
  artifactVersion,
  artifactEntries = NO_ARTIFACT_ENTRIES,
  bufferSession,
  remote = false,
  restored = false,
  onRestoreActivated,
  showSource = false,
  onShowSourceChange,
}: {
  projectId: string;
  path: string;
  source?: "repo" | "artifacts" | "abs";
  sessionId?: string;
  gitRef?: string;
  line?: number;
  branchLabel?: string;
  onOpenFile?: (
    path: string,
    sessionId: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  scrollPosition?: FileScrollPosition;
  onScrollPositionChange?: (position: FileScrollPosition) => void;
  lineScrollRequest?: number;
  onLineScrollRequestHandled?: () => void;
  onEdit?: () => void;
  artifactVersion?: string | null;
  artifactEntries?: ArtifactEntry[];
  bufferSession: FileBufferSession;
  remote?: boolean;
  restored?: boolean;
  onRestoreActivated?: () => void;
  showSource?: boolean;
  onShowSourceChange?: (showSource: boolean) => void;
}) {
  const { resolvedFileQuery, refreshFile } = useWorkspace().queries;
  const workspace = useWorkspace();
  const { queryClient } = workspace;
  const {
    absoluteFileUrl,
    absoluteFileViewUrl,
    artifactUrl,
    artifactViewUrl,
    projectFileUrl,
    projectFileViewUrl,
    openFileInEditor,
    revealFileInManager,
  } = useWorkspace().api;

  const fileOptions = resolvedFileQuery(projectId, path, source, sessionId, gitRef);
  const fileQuery = useQuery({ ...fileOptions, enabled: !bufferSession.saving });
  const loaded = fileQuery.data ?? null;
  const error = fileQuery.error?.message ?? null;
  const [nonce, setNonce] = useState(0);
  const isArtifacts = source === "artifacts";
  const isAbsolute = source === "abs";
  const isMarkdown = isMarkdownFile(path);
  const isLatex = isLatexFile(path);
  const isHtml = isHtmlFile(path);
  const isCsv = isCsvFile(path);
  const rendersByDefault = isMarkdown || isHtml || isCsv;
  const [activated, setActivated] = useState(false);
  const autoRun = !restored || activated;
  const activate = () => {
    setActivated(true);
    onRestoreActivated?.();
  };
  useSyncExternalStore(bufferSession.subscribe, bufferSession.getRevision);
  const editState = bufferSession.getSnapshot();
  const updateEditState = bufferSession.set;
  const { saving } = bufferSession;
  const { setSaving } = bufferSession;
  const { saveRevision } = bufferSession;
  const { saveError } = bufferSession;
  const { setSaveError } = bufferSession;
  const { editing } = bufferSession;
  const bodyRef = useRef<HTMLDivElement>(null);
  const selectableContentRef = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const [copiedContents, setCopiedContents] = useState(false);
  const [mediaToolbarSlot, setMediaToolbarSlot] = useState<HTMLDivElement | null>(null);
  const scrollPositionRef = useRef(scrollPosition);
  const data = loaded?.file ?? null;
  const filePath = editState && isDirtyFileBuffer(editState)
    ? editState.path
    : loaded?.source === "checkout" || loaded?.source === "artifact" ? loaded.file.path : path;
  const parentFolder = filePath.split("/").slice(0, -1).join("/");
  const artifactsMode = loaded?.source === "artifact";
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
  const onOpenFileRef = useRef(onOpenFile);
  onOpenFileRef.current = onOpenFile;
  const openResolvedFile = useCallback(
    (target: string, intent: TabOpenIntent = "preview") =>
      onOpenFileRef.current?.(artifactsMode ? `artifacts/${target}` : target, sessionId, gitRef, intent),
    [artifactsMode, gitRef, sessionId],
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
        onOpenFileRef.current?.(native, sessionId, gitRef, intent);
        return;
      }
      if (isExternalMarkdownTarget(path)) {
        if (/^(?:https?|mailto):/i.test(href)) window.open(href, "_blank", "noopener,noreferrer");
        return;
      }
      const target = resolveMarkdownFilePath(path);
      if (target) openResolvedFile(target, intent);
    },
    [gitRef, openResolvedFile, resolveMarkdownFilePath, sessionId],
  );
  const mediaKind = mediaPreviewKind(data?.presentation);
  const viaArtifacts = loaded?.source === "artifact" && !isArtifacts;
  const viaCheckout = isArtifacts && loaded?.source === "checkout";
  const onDiskCheckout = !gitRef && loaded?.source === "checkout" && data != null && !data.notFound;
  const onDiskArtifact = !gitRef && loaded?.source === "artifact" && data != null && !data.notFound;
  const viaPrunedWorktree =
    sessionId != null && loaded?.source === "checkout" && loaded.file.root === "clone";
  const editableText =
    (onDiskCheckout || onDiskArtifact) &&
    !data.binary &&
    !data.truncated &&
    !mediaKind &&
    !viaPrunedWorktree;
  const unsafeRemoteEdit = editableText && data.version === undefined;
  const hasDraft = editState !== null && isDirtyFileBuffer(editState);
  const editable = !unsafeRemoteEdit && (
    (editableText && typeof data.version === "string") || hasDraft
  );
  // The editor replaces the read-only view for editable files — except markdown,
  // which stays rendered until its source toggle is on.
  // A <textarea> normalizes line endings to LF, so track the buffer in LF and
  // re-apply the file's original EOL on write (else a CRLF file's every line flips).
  const draft = editState?.draft ?? normalizedFileContent(data?.content ?? "");
  const baseline = editState?.baseline ?? normalizedFileContent(data?.content ?? "");
  const dirty = editable && editState !== null && isDirtyFileBuffer(editState);
  const staleBuffer = editState !== null && !hasDraft
    && typeof data?.version === "string" && editState.version !== data.version;
  const settledLineScrollRequest = fileQuery.isFetching || staleBuffer ? undefined : lineScrollRequest;

  const save = async (expectedVersion?: string): Promise<boolean> => {
    const savingState = bufferSession.getSnapshot();
    if (!editable || !savingState || !isDirtyFileBuffer(savingState)) return true;
    if (bufferSession.saving) return false;
    if (savingState.conflict && expectedVersion === undefined) {
      setSaveError(savingState.conflict.exists
        ? m.file_viewer_changed_on_disk()
        : m.file_viewer_deleted_on_disk());
      return false;
    }
    const savedDraft = savingState.draft;
    const content = fileBufferContent(savingState);
    setSaving(true);
    setSaveError(null);
    try {
      await queryClient.cancelQueries(fileOptions);
      const result = artifactsMode
        ? await mutSaveArtifactFile.runAsHeadlessPromise(
          workspace, projectId, filePath, content, expectedVersion ?? savingState.version, {},
        )
        : await mutSaveProjectFile.runAsHeadlessPromise(
          workspace, projectId, sessionId, filePath, content, expectedVersion ?? savingState.version, {},
        );
      if (!bufferSession.getSnapshot()) return false;
      bufferSession.saved(savedDraft, result.version);
      return true;
    } catch (e) {
      if (e instanceof FileChangedError) {
        const current = bufferSession.getSnapshot();
        if (!current) return false;
        if (!isDirtyFileBuffer(current)) return false;
        updateEditState({
          ...current,
          conflict: { currentVersion: e.currentVersion, exists: e.exists },
        });
        return false;
      }
      setSaveError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setSaving(false);
    }
  };

  const liveTex = isLatex && onDiskCheckout && !viaPrunedWorktree;
  const [findOpen, setFindOpen] = useState(false);
  const latex = useLatexCompile({
    projectId,
    filePath,
    sessionId,
    enabled: liveTex,
    autoRun,
    revealOnCompile: !findOpen,
    onManualAction: activate,
    ready: data != null && !data.notFound,
    source: editable ? draft : (data?.content ?? ""),
  });

  const overleaf = useOverleafSync({
    projectId,
    filePath,
    sessionId,
    enabled: liveTex,
    autoRun,
    onManualAction: activate,
    savedSource: baseline,
    dirty,
    onPulled: useCallback(
      (paths: string[]) => {
        if (paths.includes(filePath)) setNonce((n) => n + 1);
      },
      [filePath],
    ),
  });

  const showingPdf = isLatex && latex.showPdf && latex.compiled != null;
  const showingUnsafeDraft = unsafeRemoteEdit && hasDraft;
  const showingEditor = (editable || showingUnsafeDraft) &&
    !(rendersByDefault && !showSource) &&
    !showingPdf;
  const showingMarkdownPreview = isMarkdown && !showSource && !showingPdf &&
    data !== null && (!data.notFound || hasDraft) && !data.binary && !mediaKind;
  const markdownReadOnly = !editable || !editing || showingUnsafeDraft;
  const canCopyContents = data !== null && !data.notFound && !data.binary && !mediaKind && !showingPdf;
  const canSelectContents = canCopyContents && !showingEditor && !showingMarkdownPreview && (!(isHtml || isCsv) || showSource);
  const findInput = useRef<HTMLInputElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const currentTab = useContext(CurrentTabContext);
  const takesKeys = useSyncExternalStore(subscribeCommandRegion, commandRegion) === "right" && currentTab;
  const openFind = () => {
    latex.setShowPdf(false);
    if ((isHtml || isCsv) && !showSource) onShowSourceChange?.(true);
    if (findOpen) {
      findInput.current?.focus();
      findInput.current?.select();
      return;
    }
    returnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setFindOpen(true);
  };
  useHotkey(appHotkeys["chat.find"], openFind, { enabled: canCopyContents && takesKeys, capture: true, ignoreInputs: false, requireReset: true, conflictBehavior: "allow" });

  const onDraftChange = (next: string) => {
    const current = bufferSession.getSnapshot() ?? (
      data && typeof data.version === "string"
        ? createFileBuffer(filePath, data.content, data.version)
        : null
    );
    if (current) updateEditState(updateFileDraft(current, next));
    onEdit?.();
    if (saveError) setSaveError(null);
  };

  const copyContents = async () => {
    if (!data) return;
    try {
      if (data.truncated && !showingEditor && !editable) {
        // WebKit requires the clipboard write to start during the click.
        const content = workspace.download(rawFileUrl(filePath), {}, async (response) => {
          if (!response.ok) throw new Error();
          return new Blob([await response.text()], { type: "text/plain" });
        });
        await navigator.clipboard.write([new ClipboardItem({ "text/plain": content })]);
      } else {
        await navigator.clipboard.writeText(editable || showingEditor ? draft : data.content);
      }
      setCopiedContents(true);
      window.setTimeout(() => setCopiedContents(false), 1500);
    } catch {
      showAlert(m.file_viewer_copy_failed(), "error");
    }
  };

  useHotkey(
    "Mod+A",
    () => {
      const content = selectableContentRef.current;
      if (!content) return;
      const range = document.createRange();
      range.selectNodeContents(content);
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
    },
    { target: rootRef },
  );

  const compiledPdfUrl = latex.compiled
    ? `${projectFileUrl(projectId, latex.compiled.path, { sessionId })}&v=${latex.compiled.version}`
    : null;
  // The viewer is re-created on every show, so the URL must differ each time —
  // same URL, new element leaves Chrome's PDF viewer blank.
  const pdfPaneUrl = compiledPdfUrl
    ? `${compiledPdfUrl}&view=${latex.viewNonce}#toolbar=0&navpanes=0&statusbar=0`
    : null;
  const compiledPdfName = latex.compiled
    ? (latex.compiled.path.split("/").pop() ?? latex.compiled.path)
    : null;

  const compileFromDisk = async () => {
    if (dirty && !(await save())) return;
    if (isLatex && latex.engine) latex.compile();
  };
  const saveAndCompile = async () => {
    if (!dirty) return;
    if (autoRun) await compileFromDisk();
    else await save();
  };

  const openEditor = useOsFileAction(() =>
    openFileInEditor(projectId, filePath, { sessionId }),
  );
  const revealLabel = useFileManagerLabel();
  const revealManager = useOsFileAction(() =>
    revealFileInManager(projectId, filePath, { sessionId }),
  );
  const osActionBlocker = remote
    ? m.file_viewer_os_action_local_only()
    : data?.notFound
      ? m.file_viewer_not_found()
      : gitRef
        ? m.file_viewer_os_action_committed_version({ branch: ltr(gitRef) })
        : onDiskCheckout
          ? null
          : m.file_viewer_os_action_not_on_disk();
  const reload = useCallback(() => {
    if (!bufferSession.saving) setNonce((value) => value + 1);
  }, [bufferSession]);
  const discardAndReload = () => {
    updateEditState(null);
    setSaveError(null);
    reload();
  };

  const { version: diskVersion, known: diskVersionKnown } = useFileVersion(isAbsolute ? null : projectId, rawFileUrl(filePath), !gitRef && !saving);
  const previewReady = diskVersionKnown || !!gitRef || saving;

  useEffect(() => {
    if (!error || gitRef) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState !== "hidden") reload();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [error, gitRef, reload]);

  const versionQuery = `v=${encodeURIComponent(diskVersion ?? artifactVersion ?? "")}&reload=${nonce}`;
  const rawUrl = `${rawFileUrl(filePath)}&${versionQuery}`;

  useEffect(() => {
    if (!loaded || bufferSession.saving) return;
    const next = loaded;
    const current = bufferSession.getSnapshot();
    if (current && isDirtyFileBuffer(current)) {
      const diskFile = next.source === "checkout" || next.source === "artifact" ? next.file : null;
      const sameTarget = diskFile !== null &&
        diskFile.path === current.path &&
        (next.source === "artifact" || (next.source === "checkout" && (!sessionId || next.file.root === "worktree")));
      const conflict = conflictAfterRefresh(
        current,
        sameTarget && typeof diskFile.version === "string" ? diskFile.version : null,
        sameTarget && !diskFile.notFound,
      );
      if (
        conflict &&
        (conflict.currentVersion !== current.conflict?.currentVersion ||
          conflict.exists !== current.conflict.exists)
      ) {
        updateEditState({ ...current, conflict });
      }
      else if (!conflict && current.conflict) updateEditState({ ...current, conflict: null });
    }
    const behind = !current || (!isDirtyFileBuffer(current)
      && (current.version !== next.file.version || current.path !== next.file.path));
    const writableSource = (next.source === "checkout" && (!sessionId || next.file.root === "worktree"))
      || next.source === "artifact";
    if (behind && !gitRef && writableSource &&
      !next.file.notFound && !next.file.binary && !next.file.truncated && typeof next.file.version === "string") {
      updateEditState(createFileBuffer(next.file.path, next.file.content, next.file.version));
      setSaveError(null);
    }
  }, [loaded, bufferSession, sessionId, gitRef, saving, saveRevision, editState, updateEditState, setSaveError]);
  const sourceKey = JSON.stringify(fileOptions.queryKey);
  const previousVersion = useRef({ sourceKey, nonce, artifactVersion, diskVersion });
  useEffect(() => {
    const previous = previousVersion.current;
    previousVersion.current = { sourceKey, nonce, artifactVersion, diskVersion };
    if (previous.sourceKey !== sourceKey) return;
    if (previous.nonce !== nonce || (previous.diskVersion !== null && previous.diskVersion !== diskVersion)
      || (previous.artifactVersion != null && previous.artifactVersion !== artifactVersion)) {
      void refreshFile(projectId, path, source, sessionId, gitRef);
    }
  }, [sourceKey, nonce, artifactVersion, diskVersion, projectId, path, source, sessionId, gitRef, refreshFile]);

  // Stays a layout effect: the code views scroll to a `file:line` target in
  // passive effects, which run after this and so win over the restore.
  useLayoutEffect(() => {
    const body = bodyRef.current;
    const position = scrollPositionRef.current;
    if (!body || !data || !position) return;
    body.scrollTop = position.top;
    body.scrollLeft = position.left;
  }, [data]);

  const notFoundCopy = (d: LoadedFile) => {
    if (d.source === "absolute") return m.file_viewer_not_found_on_disk();
    if (isArtifacts)
      return m.file_viewer_not_found_artifacts_or_root({ root: sessionId ? m.file_viewer_session_worktree() : m.file_viewer_project_clone() });
    if (gitRef) return m.file_viewer_not_found_on_branch({ branch: ltr(gitRef) });
    if (sessionId && d.source === "checkout" && d.file.root === "clone")
      return m.file_viewer_worktree_unavailable_not_found();
    const root = d.source === "checkout" ? d.file.root : d.checkoutRoot;
    return m.file_viewer_not_found_root_or_artifacts({ root: root === "worktree" ? m.file_viewer_session_worktree() : m.file_viewer_project_clone() });
  };

  return (
    <div ref={rootRef} className="file-view flex flex-col h-full min-h-0 min-w-0">
      <div className="file-view-header @container flex w-full min-w-0 min-h-9 items-center gap-1 px-4 py-1 bg-background text-text shrink-0">
        <FileTypeIcon name={filePath} />
        <span className="file-view-path flex-1 min-w-0 truncate text-sm text-subtext" data-tip={ltr(filePath)}>
          {filePath.split("/").pop() || filePath}
        </span>
        {branchLabel && (
          <span className="file-view-branch inline-flex items-center gap-1 min-w-0 text-xs text-muted border border-border-variant rounded-sm py-px px-1.5 max-w-65 overflow-hidden text-ellipsis whitespace-nowrap [&_svg]:flex-none" title={m.a11y_branch({ branch: ltr(branchLabel) })}>
            <GitBranch size={12} />
            {branchLabel}
          </span>
        )}
        {(editable || showingEditor) && !showingPdf && (saving || dirty || saveError) && (
          <span
            className={`file-view-save-status inline-flex items-center gap-1 text-sm shrink-0 ${saveError ? "text-accent-red" : "text-muted"}`}
            title={saveError ?? (saving ? m.common_saving() : m.file_viewer_unsaved_tip({ shortcut: formatForDisplay("Mod+S") }))}
          >
            {saving ? (
              <>
                <Spinner /> {m.file_viewer_saving()}
              </>
            ) : saveError ? (
              m.file_viewer_save_failed()
            ) : (
              m.file_viewer_unsaved()
            )}
          </span>
        )}
        <div ref={setMediaToolbarSlot} className="contents" />
        {isLatex && latex.compiled && (
          <IconButton
            size="small"
            active={!latex.showPdf}
            data-tip={
              latex.stale && latex.showPdf
                ? m.file_viewer_pdf_out_of_date()
                : latex.showPdf
                  ? m.common_view_source()
                  : m.file_viewer_show_compiled_pdf()
            }
            data-tip-align="end"
            aria-label={latex.showPdf ? m.common_view_source() : m.file_viewer_show_compiled_pdf()}
            onClick={() => { setFindOpen(false); latex.setShowPdf(!latex.showPdf); }}
          >
            {latex.showPdf ? (
              <Code size={14} />
            ) : (
              <FileText size={14} className={latex.stale ? "text-accent-amber" : undefined} />
            )}
          </IconButton>
        )}
        {isLatex && compiledPdfUrl && compiledPdfName && (
          <IconButtonLink
            size="small"
            data-tip={
              latex.stale
                ? m.file_viewer_download_stale_pdf({ name: ltr(compiledPdfName) })
                : m.a11y_download_file({ name: ltr(compiledPdfName) })
            }
            data-tip-align="end"
            aria-label={m.a11y_download_file({ name: ltr(compiledPdfName) })}
            href={compiledPdfUrl}
            download={compiledPdfName}
          >
            <Download size={14} className={latex.stale ? "text-accent-amber" : undefined} />
          </IconButtonLink>
        )}
        {liveTex && <OverleafButton overleaf={overleaf} />}
        {isLatex && onDiskCheckout && (
          <IconButton
            size="small"
            data-tip={latex.compiled ? m.file_viewer_recompile_pdf() : m.file_viewer_compile_pdf()}
            data-tip-align="end"
            aria-label={latex.compiled ? m.file_viewer_recompile_pdf() : m.file_viewer_compile_pdf()}
            disabled={latex.compiling || !latex.engine}
            onClick={() => void compileFromDisk()}
          >
            {latex.compiling ? <Spinner /> : <FileOutput size={14} />}
          </IconButton>
        )}
        {isMarkdown && editable && (
          <IconButton
            size="small"
            active={editing}
            data-tip={editing ? m.file_viewer_stop_editing() : m.file_viewer_edit()}
            data-tip-align="end"
            aria-label={editing ? m.file_viewer_stop_editing() : m.file_viewer_edit()}
            onClick={() => {
              if (editing && dirty && !editState.conflict) void save();
              bufferSession.setEditing(!editing);
            }}
          >
            <Pencil size={14} />
          </IconButton>
        )}
        {rendersByDefault && (
          <IconButton
            size="small"
            active={showSource}
            data-tip={showSource ? m.common_rendered_view() : m.common_view_source()}
            data-tip-align="end"
            aria-label={showSource ? m.common_rendered_view() : m.common_view_source()}
            onPointerDown={(event) => event.preventDefault()}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => {
              if (showSource && (isHtml || isCsv)) setFindOpen(false);
              onShowSourceChange?.(!showSource);
            }}
          >
            <Code size={14} />
          </IconButton>
        )}
        {canCopyContents && (
          <IconButton
            size="small"
            data-tip={copiedContents ? m.common_copied() : m.file_viewer_copy_contents()}
            data-tip-align="end"
            aria-label={copiedContents ? m.common_copied() : m.file_viewer_copy_contents()}
            onClick={() => void copyContents()}
          >
            {copiedContents ? <Check size={14} /> : <Copy size={14} />}
          </IconButton>
        )}
        {data != null && (
          <>
            <IconButton
              size="small"
              data-tip={osActionBlocker ?? openEditor.error ?? m.file_viewer_open_in_default_editor()}
              data-tip-align="end"
              aria-label={m.file_viewer_open_in_default_editor()}
              aria-description={osActionBlocker ?? undefined}
              disabled={openEditor.busy || osActionBlocker != null}
              onClick={() => void openEditor.trigger()}
            >
              {openEditor.busy ? <Spinner /> : <ExternalLink size={14} />}
            </IconButton>
            <IconButton
              size="small"
              data-tip={osActionBlocker ?? revealManager.error ?? revealLabel}
              data-tip-align="end"
              aria-label={revealLabel}
              aria-description={osActionBlocker ?? undefined}
              disabled={revealManager.busy || osActionBlocker != null}
              onClick={() => void revealManager.trigger()}
            >
              {revealManager.busy ? <Spinner /> : <FolderOpen size={14} />}
            </IconButton>
          </>
        )}
      </div>
      {/* Outside the scroll body, unlike its siblings: this state can be
          editable, and the editor's `h-full` would push it out of view. */}
      {!error && viaCheckout && (
        <div className="file-view-note py-2.5 px-4 text-sm text-muted border-b border-b-border-variant shrink-0">
          {m.file_viewer_not_in_artifacts_showing_root({ root: loaded.file.root === "worktree" ? m.file_viewer_session_worktree() : m.file_viewer_project_clone() })}
        </div>
      )}
      {unsafeRemoteEdit && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-accent-amber">
          {m.file_viewer_update_remote_to_edit_safely()}
        </div>
      )}
      {error && data !== null && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-accent-red">
          {m.file_viewer_failed_to_load_file()} {ltr(error)}
        </div>
      )}
      {editState?.conflict && (
        <div
          className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 flex items-center flex-wrap gap-2 text-sm text-accent-amber"
        >
          <span className="flex-1 min-w-0" role="status">
            {editState.conflict.exists
              ? m.file_viewer_changed_on_disk()
              : m.file_viewer_deleted_on_disk()}
          </span>
          {editState.conflict.exists && editState.conflict.currentVersion && (
            <Button
              disabled={saving}
              onPointerDown={(event) => event.preventDefault()}
              onClick={() => void save(editState.conflict?.currentVersion ?? undefined)}
            >
              {m.file_viewer_overwrite_disk_file()}
            </Button>
          )}
          <Button disabled={saving} onPointerDown={(event) => event.preventDefault()} onClick={discardAndReload}>
            {m.file_viewer_reload_from_disk()}
          </Button>
        </div>
      )}
      {(latex.error || latex.log) && (
        <div className="file-view-note shrink-0 max-h-45 overflow-auto border-b border-b-border-variant py-2.5 px-4">
          <div className="flex items-start gap-2">
            <span
              className={`flex-1 min-w-0 text-sm ${
                latex.builtWithErrors ? "text-subtext" : "text-accent-red"
                }`}
            >
              {latex.error ??
                (latex.builtWithErrors
                  ? m.file_viewer_compiled_with_errors()
                  : m.file_viewer_compile_failed())}
            </span>
            <IconButton
              data-tip={m.file_viewer_dismiss()}
              data-tip-align="end"
              aria-label={m.file_viewer_dismiss_compile_message()}
              onClick={latex.dismiss}
            >
              <X size={14} />
            </IconButton>
          </div>
          {latex.log && (
            <pre className="mt-1.5 mb-0 font-mono text-xs text-subtext whitespace-pre-wrap wrap-anywhere">
              {latex.log}
            </pre>
          )}
        </div>
      )}
      {liveTex && overleaf.staleOnDisk && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 flex items-center flex-wrap gap-2 text-sm text-accent-amber">
          <span className="flex-1 min-w-0">
            {m.file_viewer_overleaf_apos_s_copy_of_this_file_was()}
          </span>
          <Button
            onClick={() => {
              overleaf.reloaded();
              setNonce((n) => n + 1);
            }}
          >
            {m.file_viewer_discard_my_edits_and_reload()}
          </Button>
        </div>
      )}
      {isLatex && onDiskCheckout && latex.engine === null && latex.installHint && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-subtext">
          {latex.installHint}
          {latex.installCommand && <CopyableCommand command={latex.installCommand} />}
        </div>
      )}
      {latex.note && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2 px-4 text-sm text-accent-amber">
          {latex.note}
        </div>
      )}
      {showingPdf && latex.stale && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2 px-4 text-sm text-subtext">
          {m.file_viewer_this_pdf_was_compiled_from_an_earlier_version()}
        </div>
      )}
      {!showingEditor && !error && !isArtifacts && loaded?.source === "checkout" && !loaded.file.notFound && !gitRef && sessionId && loaded.file.root === "clone" && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-muted">
          {m.file_viewer_this_session_apos_s_worktree_isn_apos_t()}
        </div>
      )}
      {!error && loaded?.source === "artifact" && !loaded.file.notFound && viaArtifacts && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-muted">
          {m.file_viewer_artifact_fallback({ root: loaded.checkoutRoot === "worktree" ? m.file_viewer_session_worktree() : m.file_viewer_project_clone() })}
        </div>
      )}
      {showingMarkdownPreview && data.truncated && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-muted">
          {m.file_viewer_file_truncated({ size: fmtBytes(FILE_PREVIEW_BYTES) })}
        </div>
      )}
      {findOpen && (
        <FileFind bodyRef={bodyRef} inputRef={findInput} active={takesKeys} onClose={() => {
          setFindOpen(false);
          const target = returnFocus.current;
          target?.focus({ preventScroll: true });
          if (!target || target === document.body || document.activeElement !== target) {
            (bodyRef.current?.querySelector("textarea") ?? bodyRef.current)?.focus({ preventScroll: true });
          }
        }} />
      )}
      <div
        ref={bodyRef}
        className="file-view-body flex-1 min-h-0 overflow-auto bg-background"
        tabIndex={canSelectContents ? 0 : undefined}
        onScroll={(event) => {
          const position = {
            top: Math.max(0, event.currentTarget.scrollTop),
            left: Math.max(0, event.currentTarget.scrollLeft),
          };
          scrollPositionRef.current = position;
          onScrollPositionChange?.(position);
        }}
      >
        {error && data === null ? (
          <div className="file-view-note py-2.5 px-4 text-sm text-muted">{m.file_viewer_failed_to_load_file()} {ltr(error)}</div>
        ) : data === null ? (
          <div className="file-view-note py-2.5 px-4 text-sm text-muted">{m.file_viewer_loading()}</div>
        ) : showingEditor ? (
          <CodeEditor
            value={draft}
            onChange={onDraftChange}
            onSave={() => void saveAndCompile()}
            onBlur={() => { if (!confirmingFileDiscard) void saveAndCompile(); }}
            readOnly={showingUnsafeDraft || (isMarkdown && !editing)}
            path={path}
            highlightLine={line}
            scrollRequest={settledLineScrollRequest}
            onScrollRequestHandled={onLineScrollRequestHandled}
            scrollPosition={scrollPositionRef.current}
            onScrollPositionChange={(position) => {
              scrollPositionRef.current = position;
              onScrollPositionChange?.(position);
            }}
          />
        ) : showingMarkdownPreview ? (
          <MarkdownEditor
            value={editable || showingUnsafeDraft ? draft : data.content}
            onChange={editable ? onDraftChange : undefined}
            onSave={() => void save()}
            onBlur={() => { if (!confirmingFileDiscard) void save(); }}
            readOnly={markdownReadOnly}
            path={path}
            highlightLine={line}
            scrollRequest={settledLineScrollRequest}
            onScrollRequestHandled={onLineScrollRequestHandled}
            scrollPosition={scrollPositionRef.current}
            onScrollPositionChange={(position) => {
              scrollPositionRef.current = position;
              onScrollPositionChange?.(position);
            }}
            resolveImage={resolveMarkdownImage}
            onOpenLink={openMarkdownLink}
            onOpenFile={openResolvedFile}
          />
        ) : data.notFound ? (
          <div className="file-view-note py-2.5 px-4 text-sm text-muted">
            {loaded ? notFoundCopy(loaded) : m.file_viewer_not_found()}
          </div>
        ) : mediaKind ? (
          previewReady && (
            <MediaToolbarSlot.Provider value={mediaToolbarSlot}>
              <MediaPreview
                kind={mediaKind}
                url={rawUrl}
                name={path.split("/").pop() ?? path}
              />
            </MediaToolbarSlot.Provider>
          )
        ) : data.binary ? (
          <div className="file-view-note py-2.5 px-4 text-sm text-muted">
            {m.file_viewer_binary_file_no_inline_preview()} <a href={rawUrl} download={path.split("/").pop() ?? path}>{m.file_viewer_download()}</a>
          </div>
        ) : showingPdf && pdfPaneUrl && compiledPdfName ? (
          <MediaToolbarSlot.Provider value={mediaToolbarSlot}>
            <MediaPreview
              key={pdfPaneUrl}
              kind="pdf"
              url={pdfPaneUrl}
              name={compiledPdfName}
              download={false}
            />
          </MediaToolbarSlot.Provider>
        ) : isHtml && !showSource ? (
          previewReady && (
            <HtmlPreview
              url={`${viewFileUrl(filePath)}?${versionQuery}`}
              name={filePath}
              onOpenLink={onOpenFile && openHtmlLink}
              onFind={openFind}
            />
          )
        ) : isCsv && !showSource ? (
          <CsvTable
            text={data.content}
            path={path}
            truncated={data.truncated}
            scrollPosition={scrollPositionRef.current}
            onScrollPositionChange={(position) => {
              scrollPositionRef.current = position;
              onScrollPositionChange?.(position);
            }}
          />
        ) : (
          <>
            <div ref={selectableContentRef} data-file-find-content>
              <CodeView
                text={data.content}
                path={path}
                highlightLine={line}
                scrollRequest={settledLineScrollRequest}
                onScrollRequestHandled={onLineScrollRequestHandled}
              />
            </div>
            {data.truncated && (
              <div className="file-view-note py-2.5 px-4 text-sm text-muted">{m.file_viewer_file_truncated({ size: fmtBytes(FILE_PREVIEW_BYTES) })}</div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
