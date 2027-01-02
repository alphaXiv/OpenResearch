import { useEffect, useMemo, useRef, useState } from "react";
import { ExternalLink, FileText, X } from "lucide-react";
import { FileViewer } from "./host";
import { IconButton, Tooltip } from "./host";
import { FileBufferSession } from "./host";
import {
  resolveSidebarFileTarget,
  type NotesOpenFileHandler,
  type SidebarFileTarget,
} from "./NotesContext";
export type { SidebarFileTarget };

const DEFAULT_FILE_SIDEBAR_WIDTH = 480;
const MIN_FILE_SIDEBAR_WIDTH = 300;
const MAX_FILE_SIDEBAR_WIDTH = 820;

/**
 * Right-Side Resizable File Reader Sidebar (`右侧文件预览栏`):
 * Opens `file://` note links and embedded-chat file chips side-by-side inside Notes
 * using OpenResearch's native `FileViewer` (code, Markdown, LaTeX, images, PDFs, CSV),
 * with an optional button to pop out into the main workspace tab.
 */
export function NotesFileSidebar({
  file,
  projectId,
  onClose,
  onOpenNestedFile,
  onOpenInMainPane,
}: {
  file: SidebarFileTarget;
  projectId: string | null;
  onClose: () => void;
  onOpenNestedFile: (next: SidebarFileTarget) => void;
  onOpenInMainPane?: NotesOpenFileHandler;
}) {
  const [width, setWidth] = useState(DEFAULT_FILE_SIDEBAR_WIDTH);
  const [showSource, setShowSource] = useState(false);
  const buffersRef = useRef(new Map<string, FileBufferSession>());
  const resizeCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      resizeCleanupRef.current?.();
      resizeCleanupRef.current = null;
    };
  }, []);

  const resolved = useMemo(
    () => resolveSidebarFileTarget(file.path, file.sessionId, Boolean(projectId)),
    [file.path, file.sessionId, projectId],
  );

  const fileKey = `${projectId ?? ""}:${resolved.source}:${resolved.path}:${resolved.sessionId ?? ""}:${file.ref ?? ""}`;
  let bufferSession = buffersRef.current.get(fileKey);
  if (!bufferSession) {
    // Keep at most 12 file buffers in RAM (evicting oldest non-dirty entry first)
    if (buffersRef.current.size >= 12) {
      for (const [oldKey, oldBuf] of buffersRef.current) {
        if (!oldBuf.needsProtection) {
          buffersRef.current.delete(oldKey);
          break;
        }
      }
    }
    bufferSession = new FileBufferSession();
    buffersRef.current.set(fileKey, bufferSession);
  }

  const fileName = useMemo(() => {
    const clean = file.path.replace(/[\\/]+$/, "");
    const idx = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
    return idx >= 0 ? clean.slice(idx + 1) : clean || "未命名文件";
  }, [file.path]);

  const startResize = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    resizeCleanupRef.current?.();
    const startX = e.clientX;
    const startW = width;
    const rtl =
      window.getComputedStyle(e.currentTarget).direction === "rtl";
    const onMove = (mv: PointerEvent) => {
      const delta = rtl ? mv.clientX - startX : startX - mv.clientX;
      const next = Math.min(
        MAX_FILE_SIDEBAR_WIDTH,
        Math.max(MIN_FILE_SIDEBAR_WIDTH, Math.round(startW + delta)),
      );
      setWidth(next);
    };
    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", cleanup);
      window.removeEventListener("pointercancel", cleanup);
      if (resizeCleanupRef.current === cleanup) {
        resizeCleanupRef.current = null;
      }
    };
    resizeCleanupRef.current = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", cleanup);
    window.addEventListener("pointercancel", cleanup);
  };

  return (
    <aside
      style={{ width }}
      aria-label="笔记右侧文件预览栏"
      className="relative flex h-full max-w-full shrink-0 flex-col border-s border-border-variant/70 bg-background"
    >
      {/* Start drag-resize edge */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="拖拽调整文件栏宽度"
        title="拖拽调整文件栏宽度 · 双击还原"
        onDoubleClick={() => setWidth(DEFAULT_FILE_SIDEBAR_WIDTH)}
        onPointerDown={startResize}
        className="absolute inset-y-0 start-0 z-10 w-1.5 cursor-col-resize motion-safe:transition-colors hover:bg-resizer-hover active:bg-border-strong"
      />

      {/* Minimalist Academic Header */}
      <div className="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-border-variant/70 px-3">
        <div className="flex min-w-0 items-center gap-1.5" title={file.path}>
          <FileText size={13} className="shrink-0 text-subtext" />
          <span className="truncate text-xs font-medium text-text">{fileName}</span>
          {typeof file.line === "number" && file.line > 0 && (
            <span className="shrink-0 rounded bg-surface px-1 py-0.2 font-mono text-2xs text-muted">
              :{file.line}
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {onOpenInMainPane && (
            <button
              type="button"
              title="在主工作区标签页打开"
              onClick={() =>
                onOpenInMainPane(
                  file.path,
                  file.sessionId,
                  file.line,
                  file.exp,
                  file.ref,
                  "keepOpen",
                )
              }
              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded px-1.5 text-xs text-subtext motion-safe:transition-colors motion-safe:duration-120 hover:bg-surface hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-1"
            >
              <ExternalLink size={11} />
              <span>主栏</span>
            </button>
          )}
          <Tooltip interactive content="关闭右侧文件栏">
            <IconButton size="small" aria-label="关闭右侧文件栏" onClick={onClose}>
              <X size={13} />
            </IconButton>
          </Tooltip>
        </div>
      </div>

      {/* Native OpenResearch FileViewer Body */}
      <div className="min-h-0 flex-1 overflow-hidden">
        <FileViewer
          key={fileKey}
          projectId={projectId ?? ""}
          path={resolved.path}
          source={resolved.source}
          sessionId={resolved.sessionId}
          gitRef={file.ref}
          line={file.line}
          bufferSession={bufferSession}
          showSource={showSource}
          onShowSourceChange={setShowSource}
          onOpenFile={(nextPath, nextSessionId, nextRef) => {
            onOpenNestedFile({
              path: nextPath,
              sessionId: nextSessionId ?? file.sessionId,
              ref: nextRef,
            });
          }}
        />
      </div>
    </aside>
  );
}
