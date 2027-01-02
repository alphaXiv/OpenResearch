import {
  createContext,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  type RefObject,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import { Maximize2, Minimize2, Pin } from "lucide-react";
import {
  BlockFullscreenOverlay,
  CapsuleIconButton,
  OpenBlockTabButton,
  ResizableEdgeHandles,
} from "./NotesUiPrimitives";
import { centeredResizableWidthStyle, useResizableContainerBounds } from "./resizeHelpers";

const PIN_KEY = "openresearch-notes-chat-pin-actions";
const PIN_EVENT = "orx:notes-capsule-pin-change";

export interface WidgetFrameResizeContextValue {
  blockId?: string;
  widthPx: number;
  dragWidthPx: number | null;
  dragHeightPx: number | null;
  resizable: boolean;
  heightResizable: boolean;
  onResizeStart?: (axis: "left" | "right" | "height", e: ReactPointerEvent<HTMLDivElement>) => void;
  onResetSize?: () => void;
  onResetHeight?: () => void;
  sizeLabel?: string;
}

export const WidgetFrameResizeContext = createContext<WidgetFrameResizeContextValue | null>(null);

/** Exact Notion-matched solid toggle triangle sharing identical 17px geometry with `.bn-toggle-button > svg`. */
export function ToggleTriangle({
  expanded,
  open,
  className = "",
}: {
  expanded?: boolean;
  open?: boolean;
  className?: string;
}) {
  const isOpen = expanded ?? open ?? false;
  return (
    <svg
      aria-hidden="true"
      viewBox="0 -960 960 960"
      width={17}
      height={17}
      fill="currentColor"
      className={`size-[17px] shrink-0 motion-safe:transition-transform duration-150 ease-[cubic-bezier(0.2,0,0,1)] ${
        isOpen ? "rotate-90" : ""
      } ${className}`}
    >
      <path d="M320-200v-560l440 280-440 280Z" />
    </svg>
  );
}

/** Shared preference hook so all frameless capsules stay in sync on hover-only vs pinned action bars. */
export function useCapsulePinActions(): readonly [boolean, () => void] {
  const [pinned, setPinned] = useState(() => {
    try {
      return window.localStorage.getItem(PIN_KEY) === "1";
    } catch {
      return false;
    }
  });
  useEffect(() => {
    const sync = () => {
      try {
        setPinned(window.localStorage.getItem(PIN_KEY) === "1");
      } catch {
        // Ignore storage errors
      }
    };
    window.addEventListener(PIN_EVENT, sync);
    return () => window.removeEventListener(PIN_EVENT, sync);
  }, []);
  const toggle = useCallback(() => {
    setPinned((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem(PIN_KEY, next ? "1" : "0");
      } catch {
        // Ignore storage errors
      }
      window.dispatchEvent(new Event(PIN_EVENT));
      return next;
    });
  }, []);
  return [pinned, toggle] as const;
}

export interface NoteCardFrameProps {
  boxRef?: RefObject<HTMLDivElement | null>;
  variant?: "frameless" | "card";
  title?: ReactNode;
  versionBadge?: ReactNode;
  subtitle?: ReactNode;
  headerLeft?: ReactNode;
  headerActionsStart?: ReactNode;
  headerActions?: ReactNode;
  headerActionsEnd?: ReactNode;
  afterHeader?: ReactNode;
  subHeader?: ReactNode;
  footer?: ReactNode;
  collapsed: boolean;
  onToggleCollapse: () => void;
  toggleAriaLabel?: string;
  fullscreen?: boolean;
  onToggleFullscreen?: () => void;
  canFullscreen?: boolean;
  blockId?: string;
  showOpenBlockTabButton?: boolean;
  pinActions?: boolean;
  onTogglePinActions?: () => void;
  showPinButton?: boolean;
  hideActions?: boolean;
  forceShowActions?: boolean;
  indentBody?: boolean;
  renderBody?: boolean;
  widthPx?: number;
  dragWidthPx?: number | null;
  dragHeightPx?: number | null;
  resizable?: boolean;
  heightResizable?: boolean;
  onResizeStart?: (axis: "left" | "right" | "height", e: ReactPointerEvent<HTMLDivElement>) => void;
  onResetSize?: () => void;
  onResetHeight?: () => void;
  sizeLabel?: string;
  leftResizeAriaLabel?: string;
  rightResizeAriaLabel?: string;
  bottomResizeAriaLabel?: string;
  dataAttributes?: Record<string, string | undefined>;
  className?: string;
  bodyClassName?: string;
  fullscreenBodyClassName?: string;
  children: ReactNode;
}

export function NoteCardFrame({
  boxRef,
  variant = "frameless",
  title,
  versionBadge,
  subtitle,
  headerLeft,
  headerActionsStart,
  headerActions,
  headerActionsEnd,
  afterHeader,
  subHeader,
  footer,
  collapsed,
  onToggleCollapse,
  toggleAriaLabel,
  fullscreen = false,
  onToggleFullscreen,
  canFullscreen = true,
  blockId,
  showOpenBlockTabButton = true,
  pinActions,
  onTogglePinActions,
  showPinButton = true,
  hideActions = false,
  forceShowActions = false,
  indentBody = true,
  renderBody = true,
  widthPx,
  dragWidthPx,
  dragHeightPx,
  resizable,
  heightResizable,
  onResizeStart,
  onResetSize,
  onResetHeight,
  sizeLabel,
  leftResizeAriaLabel,
  rightResizeAriaLabel,
  bottomResizeAriaLabel,
  dataAttributes,
  className = "",
  bodyClassName = "",
  fullscreenBodyClassName = "",
  children,
}: NoteCardFrameProps) {
  const inheritedResize = useContext(WidgetFrameResizeContext);
  const useInherited =
    inheritedResize !== null &&
    (!blockId || !inheritedResize.blockId || inheritedResize.blockId === blockId);

  const fallbackBoxRef = useRef<HTMLDivElement | null>(null);
  const resolvedBoxRef = boxRef ?? fallbackBoxRef;
  const [internalPinned, toggleInternalPinned] = useCapsulePinActions();
  const effectivePinned = pinActions ?? internalPinned;
  const handleTogglePin = onTogglePinActions ?? toggleInternalPinned;

  const resolvedWidthPx = widthPx ?? (useInherited ? inheritedResize.widthPx : 0);
  const resolvedDragWidthPx = dragWidthPx !== undefined ? dragWidthPx : (useInherited ? inheritedResize.dragWidthPx : null);
  const resolvedDragHeightPx = dragHeightPx !== undefined ? dragHeightPx : (useInherited ? inheritedResize.dragHeightPx : null);
  const resolvedResizeStart = onResizeStart ?? (useInherited ? inheritedResize.onResizeStart : undefined);
  const resolvedResetSize = onResetSize ?? (useInherited ? inheritedResize.onResetSize : undefined);
  const resolvedResetHeight = onResetHeight ?? (useInherited ? inheritedResize.onResetHeight : undefined);
  const resolvedSizeLabel = sizeLabel ?? (useInherited ? inheritedResize.sizeLabel : undefined);
  const canResizeWidth = resizable ?? (useInherited ? inheritedResize.resizable : false);
  const canResizeHeight = heightResizable ?? (resizable ?? (useInherited ? inheritedResize.heightResizable : false));

  const effectiveWidth = resolvedDragWidthPx ?? resolvedWidthPx;
  const containerBounds = useResizableContainerBounds(
    resolvedBoxRef,
    !fullscreen && effectiveWidth > 0,
  );
  const widthStyle = !fullscreen && effectiveWidth > 0
    ? centeredResizableWidthStyle(effectiveWidth, containerBounds)
    : undefined;

  const isOpen = (!collapsed || fullscreen) && renderBody;
  const [everOpened, setEverOpened] = useState(isOpen);
  useEffect(() => {
    if (isOpen && !everOpened) setEverOpened(true);
  }, [everOpened, isOpen]);

  const frameless = variant === "frameless";
  const rootClassName = fullscreen
    ? `flex h-full min-h-0 w-full flex-col overflow-hidden bg-background p-4 text-text outline-none ${className}`
    : frameless
      ? `group/capsule relative min-w-0 bg-transparent text-text outline-none ${
          !collapsed || Boolean(subHeader) ? "my-1" : "my-0"
        } ${effectiveWidth > 0 ? "" : "w-full"} ${className}`
      : `group/capsule relative my-1.5 flex w-full flex-col overflow-hidden rounded-lg border border-border bg-background text-text shadow-2xs ${className}`;

  const headerClassName = frameless && !fullscreen
    ? "group/caphead flex min-h-[26px] min-w-0 shrink-0 items-center justify-between gap-2 py-0 select-none"
    : fullscreen
      ? "group/caphead flex min-h-8 min-w-0 shrink-0 items-center justify-between gap-2 pb-1 select-none"
      : "group/caphead flex min-h-8 shrink-0 items-center justify-between gap-2 border-b border-border-variant/70 bg-surface/40 px-2.5 py-1 select-none";

  const card = (
    <div
      ref={resolvedBoxRef}
      style={widthStyle}
      {...dataAttributes}
      contentEditable={false}
      className={rootClassName}
    >
      <div className={headerClassName}>
        <div className="flex min-w-0 flex-1 items-center overflow-hidden">
          {!fullscreen && (
            <button
              type="button"
              onClick={onToggleCollapse}
              aria-expanded={!collapsed}
              aria-label={toggleAriaLabel ?? (collapsed ? "展开卡片" : "折叠卡片")}
              className="orx-folio-toggle-btn shrink-0 cursor-pointer items-center justify-center rounded outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
            >
              <ToggleTriangle expanded={!collapsed} />
            </button>
          )}
          {headerLeft ?? (
            <button
              type="button"
              onClick={onToggleCollapse}
              className="orx-capsule-title-btn flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left text-text"
            >
              <span className="truncate font-medium">{title}</span>
              {versionBadge && (
                <span className="shrink-0 rounded bg-surface px-1 py-0.2 font-mono text-2xs text-muted">
                  {versionBadge}
                </span>
              )}
              {subtitle && (
                <span className="truncate text-xs font-normal text-muted">{subtitle}</span>
              )}
            </button>
          )}
        </div>

        {!hideActions && (
          <div
            onMouseDown={(e) => e.stopPropagation()}
            className={`flex shrink-0 items-center gap-0.5 motion-safe:transition-opacity duration-150 ease-standard ${
              effectivePinned || fullscreen || forceShowActions || !frameless
                ? "opacity-100"
                : "opacity-0 group-hover/caphead:opacity-100 focus-within:opacity-100"
            }`}
          >
            {headerActionsStart}
            {headerActions}
            {showOpenBlockTabButton && !fullscreen && <OpenBlockTabButton blockId={blockId} />}
            {canFullscreen && onToggleFullscreen && (
              <CapsuleIconButton
                title={fullscreen ? "退出全屏 (Esc)" : "全屏展开"}
                ariaLabel={fullscreen ? "退出全屏" : "全屏展开"}
                onClick={(e) => {
                  e.stopPropagation();
                  onToggleFullscreen();
                }}
              >
                {fullscreen ? <Minimize2 size={12} /> : <Maximize2 size={12} />}
              </CapsuleIconButton>
            )}
            {showPinButton && !fullscreen && (
              <CapsuleIconButton
                active={effectivePinned}
                ariaPressed={effectivePinned}
                ariaLabel={effectivePinned ? "切换为悬停显示工具栏" : "常驻显示工具栏"}
                title={
                  effectivePinned
                    ? "当前：常驻显示（点击改为滑到上面显示）"
                    : "当前：滑到上面显示（点击改为常驻显示）"
                }
                onClick={(e) => {
                  e.stopPropagation();
                  handleTogglePin();
                }}
              >
                <Pin size={11.5} className={effectivePinned ? "" : "rotate-45 opacity-75"} />
              </CapsuleIconButton>
            )}
            {headerActionsEnd}
          </div>
        )}
      </div>

      {afterHeader}
      {subHeader}

      {renderBody &&
        (fullscreen ? (
          <div
            className={
              fullscreenBodyClassName ||
              "mt-2 flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto border-t border-border-variant pt-3"
            }
          >
            {children}
          </div>
        ) : (
          everOpened && (
            <div className="orx-folio-collapse" data-open={isOpen ? "true" : "false"}>
              <div className="orx-folio-collapse-inner">
                <div
                  className={
                    bodyClassName ||
                    (frameless && indentBody
                      ? "ms-2.5 mt-0.5 min-w-0 border-s border-border-variant/85 ps-4"
                      : "mt-0.5 min-w-0")
                  }
                >
                  {children}
                </div>
              </div>
            </div>
          )
        ))}

      {isOpen && !fullscreen && resolvedResizeStart && (canResizeHeight || canResizeWidth) && (
        <>
          {canResizeHeight && (
            <div
              role="separator"
              aria-orientation="horizontal"
              aria-label={bottomResizeAriaLabel ?? "拖拽调节高度"}
              title="上下拖拽调节高度 · 双击还原自动高度"
              onMouseDown={(e) => {
                e.preventDefault();
                e.stopPropagation();
              }}
              onPointerDown={(e) => resolvedResizeStart("height", e)}
              onDoubleClick={resolvedResetHeight ?? resolvedResetSize}
              className={`relative z-20 ms-2.5 flex h-3.5 cursor-ns-resize touch-none select-none items-center justify-center motion-safe:transition-opacity duration-120 ease-standard ${
                resolvedDragHeightPx !== null ? "opacity-100" : "opacity-0 group-hover/capsule:opacity-100"
              }`}
            >
              <span className="h-0.5 w-10 rounded-full bg-border-strong" />
            </div>
          )}
          {canResizeWidth ? (
            <ResizableEdgeHandles
              variant="capsule"
              enableHeight={false}
              dragWidthPx={resolvedDragWidthPx}
              dragHeightPx={resolvedDragHeightPx}
              sizeLabel={resolvedSizeLabel}
              leftAriaLabel={leftResizeAriaLabel}
              rightAriaLabel={rightResizeAriaLabel}
              bottomAriaLabel={bottomResizeAriaLabel}
              hoverVisibilityClass="opacity-0 group-hover/capsule:opacity-100"
              onResizeStart={resolvedResizeStart}
              onResetSize={resolvedResetSize}
            />
          ) : (
            resolvedDragHeightPx !== null &&
            resolvedSizeLabel && (
              <div className="pointer-events-none absolute end-4 bottom-3 z-40 rounded border border-border bg-background/95 px-2 py-0.5 font-mono text-2xs text-text shadow-dropdown">
                {resolvedSizeLabel}
              </div>
            )
          )}
        </>
      )}

      {footer}
    </div>
  );

  return fullscreen && onToggleFullscreen ? (
    <BlockFullscreenOverlay ariaLabel="全屏卡片" onClose={onToggleFullscreen}>
      {card}
    </BlockFullscreenOverlay>
  ) : (
    card
  );
}
