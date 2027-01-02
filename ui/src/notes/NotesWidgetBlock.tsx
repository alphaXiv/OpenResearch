import { type PointerEvent as ReactPointerEvent, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createReactBlockSpec } from "@blocknote/react";
import { Blocks, RefreshCw, Trash2 } from "lucide-react";
import { showAlert } from "./host";
import type { MinimalBlockTreeEditor } from "./blockHierarchyHelpers";
import { NoteCardFrame, WidgetFrameResizeContext, type WidgetFrameResizeContextValue } from "./NoteCardFrame";
import { NotesHostContext } from "./NotesContext";
import { CapsuleIconButton, LatexFigureCaption } from "./NotesUiPrimitives";
import { renderPluginWidget, useNotePlugins } from "./pluginRegistry";
import type { NotePluginEditorBridge } from "./pluginTypes";
import { startSymmetricalResize } from "./resizeHelpers";
import { useNoteComponents } from "./widgetStore";
import { buildWidgetSrcDoc, type NoteComponentEntry } from "./widgetTypes";

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value && typeof value === "object" && !Array.isArray(value));
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null;
}

function toPartialWidgetProps(patch: Record<string, unknown>): Partial<WidgetBlockProps> {
  const next: {
    componentId?: string;
    propsJson?: string;
    caption?: string;
    collapsed?: boolean;
    widthPx?: number;
    heightPx?: number;
  } = {};
  if (typeof patch.componentId === "string") next.componentId = patch.componentId;
  if (typeof patch.propsJson === "string") next.propsJson = patch.propsJson;
  if (typeof patch.caption === "string") next.caption = patch.caption;
  if (typeof patch.collapsed === "boolean") next.collapsed = patch.collapsed;
  if (typeof patch.widthPx === "number") next.widthPx = patch.widthPx;
  if (typeof patch.heightPx === "number") next.heightPx = patch.heightPx;
  return next;
}

const FALLBACK_THEME_VARS: Readonly<Record<string, string>> = {
  "--base": "var(--background)",
  "--bg": "var(--background)",
  "--surface": "var(--surface)",
  "--panel": "var(--surface)",
  "--text": "var(--text)",
  "--subtext": "var(--subtext)",
  "--muted": "var(--muted)",
  "--border": "var(--border)",
  "--accent": "var(--accent)",
  "--accent-teal": "var(--accent-teal)",
  "--accent-red": "var(--accent-red)",
};

function resolveNotesTheme(hostEl: HTMLElement | null): { dark: boolean; vars: Record<string, string> } {
  const vars: Record<string, string> = {};
  if (typeof window === "undefined" || typeof document === "undefined") {
    return { dark: false, vars };
  }
  const notesRoot = hostEl?.closest<HTMLElement>(".orx-notes-root") ?? document.querySelector<HTMLElement>(".orx-notes-root");
  const rootStyle = window.getComputedStyle(notesRoot ?? document.documentElement);
  for (const key of Object.keys(FALLBACK_THEME_VARS)) {
    const val = rootStyle.getPropertyValue(key).trim();
    if (val) vars[key] = val;
  }
  const dark =
    document.documentElement.classList.contains("dark") ||
    document.documentElement.getAttribute("data-theme") === "dark";
  return { dark, vars };
}

function parsePropsObject(raw: string, fallback: Record<string, unknown>): Record<string, unknown> {
  if (!raw.trim()) return { ...fallback };
  try {
    const parsed: unknown = JSON.parse(raw);
    const rec = asRecord(parsed);
    return rec ? { ...fallback, ...rec } : { ...fallback };
  } catch {
    return { ...fallback };
  }
}

let widgetSeq = 0;
function createWidgetInstanceId(): string {
  widgetSeq += 1;
  return `orx_w_${Date.now().toString(36)}_${widgetSeq.toString(36)}`;
}

function useWidgetViewport(wrapRef: React.RefObject<HTMLDivElement | null>): { near: boolean; visible: boolean } {
  const [state, setState] = useState({ near: true, visible: true });
  useEffect(() => {
    const el = wrapRef.current;
    if (!el || typeof IntersectionObserver === "undefined") return undefined;
    const obs = new IntersectionObserver(
      (entries) => {
        const [entry] = entries;
        setState({ near: true, visible: entry.isIntersecting });
      },
      { rootMargin: "600px 0px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
  }, [wrapRef]);
  return state;
}

export function SandboxedWidgetFrame({
  entry,
  propsObj,
  editable,
  forcedHeightPx = 0,
  minHeight = 68,
  onAutoHeight,
  onPatchProps,
}: {
  entry: NoteComponentEntry;
  propsObj: Record<string, unknown>;
  editable: boolean;
  forcedHeightPx?: number;
  minHeight?: number;
  onAutoHeight?: (h: number) => void;
  onPatchProps?: (patch: Record<string, unknown>) => void;
}) {
  const [instanceId] = useState(createWidgetInstanceId);
  const wrapRef = useRef<HTMLDivElement>(null);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const [autoHeight, setAutoHeight] = useState<number>(Math.max(minHeight, entry.manifest.defaultHeight ?? 180));
  const [reloadNonce, setReloadNonce] = useState(0);
  const { near, visible } = useWidgetViewport(wrapRef);

  const latestPropsRef = useRef(propsObj);
  latestPropsRef.current = propsObj;
  const onPatchPropsRef = useRef(onPatchProps);
  onPatchPropsRef.current = onPatchProps;
  const onAutoHeightRef = useRef(onAutoHeight);
  onAutoHeightRef.current = onAutoHeight;
  const editableRef = useRef(editable);
  editableRef.current = editable;
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const appliedRevRef = useRef(0);

  const srcDoc = useMemo(() => {
    void entry.manifest.id;
    void entry.manifest.updatedAt;
    void near;
    void reloadNonce;
    const theme = resolveNotesTheme(wrapRef.current);
    return buildWidgetSrcDoc({
      code: entry.code,
      dark: theme.dark,
      themeVars: theme.vars,
      initialProps: latestPropsRef.current,
      editable: editableRef.current,
      visible: visibleRef.current,
      instanceId,
    });
  }, [entry.code, entry.manifest.id, entry.manifest.updatedAt, instanceId, near, reloadNonce]);

  useEffect(() => {
    iframeRef.current?.contentWindow?.postMessage({ type: "orx-widget-props", instanceId, props: propsObj, rev: appliedRevRef.current }, "*");
  }, [instanceId, propsObj]);

  useEffect(() => {
    iframeRef.current?.contentWindow?.postMessage({ type: "orx-widget-editable", instanceId, editable }, "*");
  }, [editable, instanceId, srcDoc]);

  useEffect(() => {
    iframeRef.current?.contentWindow?.postMessage({ type: "orx-widget-visible", instanceId, visible }, "*");
  }, [instanceId, srcDoc, visible]);

  useEffect(() => {
    const onMessage = (ev: MessageEvent) => {
      const frame = iframeRef.current?.contentWindow;
      if (!frame || ev.source !== frame) return;
      const msg = asRecord(ev.data);
      if (!msg || msg.instanceId !== instanceId) return;
      if (msg.type === "orx-widget-resize" && typeof msg.height === "number" && Number.isFinite(msg.height)) {
        const clamped = Math.max(minHeight, Math.min(2400, Math.round(msg.height)));
        setAutoHeight(clamped);
        onAutoHeightRef.current?.(clamped);
      } else if (msg.type === "orx-widget-set-props") {
        const patch = asRecord(msg.patch);
        if (patch && editableRef.current) {
          if (typeof msg.rev === "number") appliedRevRef.current = Math.max(appliedRevRef.current, msg.rev);
          onPatchPropsRef.current?.(patch);
        }
      } else if (msg.type === "orx-widget-toast" && typeof msg.message === "string") {
        const kind = msg.kind === "error" || msg.kind === "success" ? msg.kind : "info";
        showAlert(msg.message, kind);
      } else if (msg.type === "orx-widget-open-url" && typeof msg.url === "string" && /^https?:\/\//i.test(msg.url)) {
        window.open(msg.url, "_blank", "noopener,noreferrer");
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [instanceId, minHeight]);

  const height = forcedHeightPx > 0 ? forcedHeightPx : autoHeight;
  return (
    <div ref={wrapRef} className="relative w-full">
      <iframe
        ref={iframeRef}
        title={entry.manifest.name}
        srcDoc={srcDoc}
        sandbox="allow-scripts"
        style={{ height }}
        className="block w-full border-0 bg-transparent"
      />
      {editable && (
        <button
          type="button"
          onClick={() => setReloadNonce((n) => n + 1)}
          title="重新加载组件"
          className="absolute end-1.5 top-1.5 rounded bg-background/80 p-1 text-muted opacity-0 hover:text-text group-hover/capsule:opacity-100"
        >
          <RefreshCw size={11} />
        </button>
      )}
    </div>
  );
}

interface WidgetBlockProps {
  readonly componentId: string;
  readonly propsJson: string;
  readonly caption: string;
  readonly collapsed: boolean;
  readonly widthPx: number;
  readonly heightPx: number;
}

interface WidgetEditorBlockRef {
  id: string;
  type: string;
  props: Record<string, unknown>;
}

export interface NotesWidgetBlockRenderProps {
  block: {
    id: string;
    type: "widget";
    props: WidgetBlockProps;
  };
  editor: MinimalBlockTreeEditor & {
    isEditable: boolean;
    getBlock: (id: string) => WidgetEditorBlockRef | undefined;
    updateBlock: (block: { id: string }, update: { props?: Partial<WidgetBlockProps> }) => unknown;
    removeBlocks: (blocks: Array<{ id: string }>) => unknown;
  };
}

export function NotesWidgetBlockView(props: NotesWidgetBlockRenderProps) {
  const host = useContext(NotesHostContext);
  const activePlugins = useNotePlugins();
  const { components } = useNoteComponents();
  const componentId = props.block.props.componentId.trim();
  const rawPropsJson = props.block.props.propsJson;
  const storedCaption = props.block.props.caption;
  const storedWidthPx = props.block.props.widthPx;
  const storedHeightPx = props.block.props.heightPx;
  const editable = props.editor.isEditable;
  const canResize = editable || Boolean(host.onPatchWidgetBlock);

  const [collapsed, setCollapsed] = useState(props.block.props.collapsed);
  const [fullscreen, setFullscreen] = useState(false);
  const [editingCaption, setEditingCaption] = useState(false);
  const [dragWidthPx, setDragWidthPx] = useState<number | null>(null);
  const [dragHeightPx, setDragHeightPx] = useState<number | null>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const figureRef = useRef<HTMLElement>(null);

  useEffect(() => {
    setCollapsed(props.block.props.collapsed);
  }, [props.block.props.collapsed]);

  const entry = useMemo(
    () => components.find((c) => c.manifest.id === componentId) ?? null,
    [componentId, components],
  );

  const parsedProps = useMemo(
    () => parsePropsObject(rawPropsJson, entry?.manifest.defaultProps ?? {}),
    [entry?.manifest.defaultProps, rawPropsJson],
  );

  const updateBlockProps = useCallback(
    (patch: Record<string, unknown>) => {
      if (editable) {
        props.editor.updateBlock(props.block, { props: toPartialWidgetProps(patch) });
      } else {
        host.onPatchWidgetBlock?.(props.block.id, toPartialWidgetProps(patch));
      }
    },
    [editable, host, props.block, props.editor],
  );

  const patchWidgetProps = useCallback(
    (patch: Record<string, unknown>) => {
      const next = { ...parsedProps, ...patch };
      updateBlockProps({ propsJson: JSON.stringify(next) });
    },
    [parsedProps, updateBlockProps],
  );

  const toggleCollapsed = useCallback(() => {
    setCollapsed((prev) => {
      const next = !prev;
      updateBlockProps({ collapsed: next });
      return next;
    });
  }, [updateBlockProps]);

  const handleResizeStart = useCallback(
    (axis: "left" | "right" | "height", e: ReactPointerEvent<HTMLDivElement>) => {
      if (!canResize) return;
      const targetBox = boxRef.current ?? figureRef.current;
      startSymmetricalResize({
        event: e,
        boxEl: targetBox,
        axis,
        minWidth: 260,
        minHeight: 160,
        maxHeight: 1400,
        initialHeight: storedHeightPx > 0 ? storedHeightPx : undefined,
        onWidthPreview: (w) => setDragWidthPx(w),
        onHeightPreview: (h) => setDragHeightPx(h),
        onCommit: (res) => {
          setDragWidthPx(null);
          setDragHeightPx(null);
          const patch: Record<string, unknown> = {};
          if (res.widthPx !== undefined) {
            patch.widthPx = Math.abs(res.widthPx - res.maxWidthPx) <= 24 ? 0 : res.widthPx;
          }
          if (res.heightPx !== undefined) {
            patch.heightPx = res.heightPx;
          }
          if (Object.keys(patch).length > 0) updateBlockProps(patch);
        },
      });
    },
    [canResize, storedHeightPx, updateBlockProps],
  );

  const handleResetSize = useCallback(() => {
    if (!canResize) return;
    setDragWidthPx(null);
    setDragHeightPx(null);
    updateBlockProps({ widthPx: 0, heightPx: 0 });
  }, [canResize, updateBlockProps]);

  const handleResetHeight = useCallback(() => {
    if (!canResize) return;
    setDragHeightPx(null);
    updateBlockProps({ heightPx: 0 });
  }, [canResize, updateBlockProps]);

  const liveWidthPx = dragWidthPx ?? storedWidthPx;
  const liveHeightPx = dragHeightPx ?? storedHeightPx;
  const sizeLabel = useMemo(() => {
    if (dragWidthPx !== null && dragHeightPx !== null) return `${dragWidthPx} × ${dragHeightPx}px`;
    if (dragWidthPx !== null) return `宽 ${dragWidthPx}px`;
    if (dragHeightPx !== null) return `高 ${dragHeightPx}px`;
    return undefined;
  }, [dragHeightPx, dragWidthPx]);

  const resizeContextValue = useMemo<WidgetFrameResizeContextValue>(
    () => ({
      blockId: props.block.id,
      widthPx: storedWidthPx,
      dragWidthPx,
      dragHeightPx,
      resizable: canResize,
      heightResizable: canResize,
      onResizeStart: handleResizeStart,
      onResetSize: handleResetSize,
      onResetHeight: handleResetHeight,
      sizeLabel,
    }),
    [canResize, dragHeightPx, dragWidthPx, handleResetHeight, handleResetSize, handleResizeStart, props.block.id, sizeLabel, storedWidthPx],
  );

  const pluginNode = useMemo(() => {
    void activePlugins;
    if (!componentId) return null;
    const editorBridge: NotePluginEditorBridge = {
      document: [],
      isEditable: props.editor.isEditable,
      getBlock: (id) => props.editor.getBlock(id),
      updateBlock: (target, patch) => {
        if (patch.props) props.editor.updateBlock({ id: target.id }, { props: toPartialWidgetProps(patch.props) });
      },
      insertBlocks: () => {},
      removeBlocks: (targets) => {
        props.editor.removeBlocks(targets.map((t) => (typeof t === "string" ? { id: t } : { id: t.id })));
      },
    };
    const liveBlock = {
      ...props.block,
      props: {
        ...props.block.props,
        widthPx: liveWidthPx,
        heightPx: liveHeightPx,
      },
    };
    return renderPluginWidget({
      componentId,
      block: liveBlock,
      editor: editorBridge,
      editable,
      parsedProps,
      patchWidgetProps,
      updateBlockProps,
      liveHeightPx,
      liveWidthPx,
      dragWidthPx,
      dragHeightPx,
      onResizeStart: canResize ? handleResizeStart : undefined,
      onResetSize: canResize ? handleResetSize : undefined,
      onResetHeight: canResize ? handleResetHeight : undefined,
      sizeLabel,
    });
  }, [
    activePlugins,
    canResize,
    componentId,
    dragHeightPx,
    dragWidthPx,
    editable,
    handleResetHeight,
    handleResetSize,
    handleResizeStart,
    liveHeightPx,
    liveWidthPx,
    parsedProps,
    patchWidgetProps,
    props.block,
    props.editor,
    sizeLabel,
    updateBlockProps,
  ]);

  if (!componentId) {
    return (
      <div className="orx-widget-block my-2 w-full rounded-lg border border-dashed border-border bg-surface/35 p-3 text-xs text-subtext">
        <div className="mb-2 flex items-center justify-between">
          <span className="inline-flex items-center gap-1.5 font-medium text-text">
            <Blocks size={13} />
            <span>选择组件</span>
          </span>
          {editable && (
            <CapsuleIconButton title="删除空组件块" onClick={() => props.editor.removeBlocks([props.block])}>
              <Trash2 size={12} />
            </CapsuleIconButton>
          )}
        </div>
        {components.length === 0 ? (
          <p className="text-muted">当前无已注册组件；可通过插件中心或 MCP 安装扩展组件。</p>
        ) : (
          <div className="flex flex-wrap gap-1.5">
            {components.map((c) => (
              <button
                key={c.manifest.id}
                type="button"
                onClick={() =>
                  updateBlockProps({
                    componentId: c.manifest.id,
                    propsJson: JSON.stringify(c.manifest.defaultProps),
                  })
                }
                className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border bg-background px-2 py-1 text-xs text-text hover:bg-surface"
              >
                <span>{c.manifest.icon || "🧩"}</span>
                <span>{c.manifest.name}</span>
              </button>
            ))}
          </div>
        )}
      </div>
    );
  }

  if (pluginNode !== null) {
    return (
      <figure ref={figureRef} className="orx-widget-block my-1 w-full" contentEditable={false}>
        <WidgetFrameResizeContext.Provider value={resizeContextValue}>
          {pluginNode}
        </WidgetFrameResizeContext.Provider>
        <LatexFigureCaption
          value={storedCaption}
          editable={editable}
          editing={editingCaption}
          onEditingChange={setEditingCaption}
          onCommit={(cleaned) => updateBlockProps({ caption: cleaned })}
        />
      </figure>
    );
  }

  return (
    <figure ref={figureRef} className="orx-widget-block my-1 w-full" contentEditable={false}>
      <NoteCardFrame
        boxRef={boxRef}
        title={entry ? `${entry.manifest.icon || "🧩"} ${entry.manifest.name}` : `组件 · ${componentId}`}
        versionBadge={entry?.manifest.version ? `v${entry.manifest.version}` : undefined}
        subtitle={entry?.manifest.description}
        collapsed={collapsed}
        onToggleCollapse={toggleCollapsed}
        fullscreen={fullscreen}
        onToggleFullscreen={() => setFullscreen((v) => !v)}
        blockId={props.block.id}
        widthPx={storedWidthPx}
        dragWidthPx={dragWidthPx}
        dragHeightPx={dragHeightPx}
        resizable={canResize}
        heightResizable={canResize}
        onResizeStart={handleResizeStart}
        onResetSize={handleResetSize}
        onResetHeight={handleResetHeight}
        sizeLabel={sizeLabel}
        headerActions={
          editable ? (
            <CapsuleIconButton title="删除组件块" onClick={() => props.editor.removeBlocks([props.block])}>
              <Trash2 size={12} />
            </CapsuleIconButton>
          ) : undefined
        }
      >
        {entry ? (
          <SandboxedWidgetFrame
            entry={entry}
            propsObj={parsedProps}
            editable={editable}
            forcedHeightPx={fullscreen ? 0 : liveHeightPx}
            onPatchProps={patchWidgetProps}
          />
        ) : (
          <div className="py-2 text-xs text-muted">
            未安装或未启用组件扩展 <code className="font-mono text-text">{componentId}</code>（数据已无损保留，可在插件中心启用）
          </div>
        )}
      </NoteCardFrame>
      <LatexFigureCaption
        value={storedCaption}
        editable={editable}
        editing={editingCaption}
        onEditingChange={setEditingCaption}
        onCommit={(cleaned) => updateBlockProps({ caption: cleaned })}
      />
    </figure>
  );
}

export const createWidgetBlock = createReactBlockSpec(
  {
    type: "widget",
    propSchema: {
      componentId: { default: "" },
      propsJson: { default: "{}" },
      caption: { default: "" },
      collapsed: { default: false },
      widthPx: { default: 0 },
      heightPx: { default: 0 },
    },
    content: "none",
  },
  {
    render: (props) => <NotesWidgetBlockView block={props.block} editor={props.editor} />,
    toExternalHTML: (props) => (
      <div data-widget-component-id={props.block.props.componentId}>
        {`[Component: ${props.block.props.componentId}]`}
      </div>
    ),
  },
);
