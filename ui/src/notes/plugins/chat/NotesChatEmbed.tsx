import {
  lazy, memo, Suspense, useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState,
  type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { createReactBlockSpec, type ReactCustomBlockRenderProps } from "@blocknote/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowDown, ArrowDownToLine, ArrowLeft, ArrowLeftRight, Bookmark, Brain, CheckCircle2, ChevronRight, Copy,
  CornerDownLeft, ExternalLink, GitBranch, Image as ImageIcon, Link2, Loader2, Maximize2, MessageSquare,
  MessageSquareQuote, Minimize2, MoreHorizontal, Pencil, Pin, Plus, Search, Sparkles, StickyNote, Trash2, Wand2,
  Wrench, X, XCircle,
} from "lucide-react";
import {
  activePath, ChatImageScope, createChatSession, defaultSelection, EscapeScope, getChatSession, IconButton,
  interruptChat, m, Md, ModelPicker, mutCompactChatSession, mutPatchChatSession, openSideChat, reasoningFor,
  reconcileServiceTier, showAlert, subscribeChatEvents, Tooltip, useWorkspace, WorkspaceDomContext,
  type ChatMessage, type ChatPart, type ChatSession, type HarnessId, type ModelSelection, type OpenFile,
} from "../../host";
import { copyToClipboard } from "../../notesClipboard";
import { NotesHostContext, type NotesHostContextValue } from "../../NotesContext";
import { BlockMenuActionsContext } from "../../NotionDragHandleMenu";
import { CapsuleIconButton, InlineRenameInput, ResizableEdgeHandles } from "../../NotesUiPrimitives";
import { centeredResizableWidthStyle, startSymmetricalResize, useResizableContainerBounds } from "../../resizeHelpers";
import { CHAT_COMPOSER_DENSITIES, CHAT_THEMES, resolveChatAppearance, type ChatAppearance } from "./chatAppearance";
import { filterOutAssistantSessions, isChatOrchestratorContextAnnotation } from "./chatAssistantModel";
import {
  appendChatAssistantOutput, buildChatSessionLink, buildSideChatTree, captureChatScrollAnchor, CHAT_PANE_LIMITS,
  extractLatestAssistantMarkdown, extractMessageAnnotations, extractMessageText, extractOpenResearchChatRef,
  formatCompactChatTime, NARROW_BRANCH_DRAWER_BREAKPOINT, normalizeChatPaneLayout, parseChatAssistantOutputs,
  removeChatAssistantOutput, resolveChatBranchLayoutMode, resolveChatPaneWidths, restoreChatScrollAnchor,
  shareSideChatTree, stopAndForkSideChat, type ChatScrollAnchor, type SideChatTreeNode,
} from "./chatEmbedHelpers";
import {
  readEmbedTranscriptSelection, useEmbedAnnotationHighlights, type PendingEmbedAnnotation, type SelectionPopoverState,
} from "./chatSelection";

const LazyNotesChatMindMap = lazy(() => import("./NotesChatMindMap").then((mod) => ({ default: mod.NotesChatMindMap })));

export { NotesHostContext, type NotesHostContextValue };
export interface EnsuredChatSession { sessionId: string; projectId?: string; contextPreamble?: string; }
interface CommentDialogState { mode: "comment" | "branch"; text: string; range: Range; x: number; top: number; }
interface DraftPatch { seq: number; text: string; mode: "replace" | "append"; }
type BuildTurnAnnotations = () => Promise<Array<{ text: string }>> | Array<{ text: string }>;
type DispatchAssistantReply = (markdown: string, action: "fill-main" | "send-main" | "new-branch" | "queue-main") => void;
interface EmbeddedPaneMeta { messageCount: number; latestAssistantMd: string | null; busy: boolean; }
export interface EmbeddedChatScrollController { captureAnchor: () => ChatScrollAnchor; }

const LEGACY_HEIGHT_PX: Record<"compact" | "normal" | "tall", number> = { compact: 280, normal: 420, tall: 620 };
const MIN_EMBED_HEIGHT = 200;
const MAX_EMBED_HEIGHT = 1100;
const MIN_EMBED_WIDTH = 300;
const EMPTY_PANE_META: EmbeddedPaneMeta = { messageCount: 0, latestAssistantMd: null, busy: false };
const COPILOT_PREFIX = "副驾调度 · ";
const PIN_KEY = "openresearch-notes-capsule-pin-actions";
const shortHarness = (h?: string | null) => h === "claude-code" ? "Claude" : h === "codex" ? "Codex" : h === "opencode" ? "OpenCode" : h || "AI";

function parseStringRecord(raw: string | null): Record<string, string> {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return {};
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(parsed)) if (typeof v === "string") out[k] = v;
    return out;
  } catch { return {}; }
}

function toBlockNoteInsertBlocks<T>(blocks: readonly unknown[]): T[] {
  const isTarget = (v: readonly unknown[]): v is T[] => Array.isArray(v);
  return isTarget(blocks) ? blocks : [];
}

function useLocalPinActions(): [boolean, () => void] {
  const [pinned, setPinned] = useState(() => {
    try { return typeof localStorage !== "undefined" && localStorage.getItem(PIN_KEY) === "1"; } catch { return false; }
  });
  const toggle = useCallback(() => {
    setPinned((p) => {
      const next = !p;
      try { if (typeof localStorage !== "undefined") localStorage.setItem(PIN_KEY, next ? "1" : "0"); } catch { /* ignore */ }
      return next;
    });
  }, []);
  return [pinned, toggle];
}

const ReasoningPill = memo(({ parts }: { parts: readonly ChatPart[] }) => {
  const [open, setOpen] = useState(false);
  const combined = parts.map((p) => p.text?.trim() ?? "").filter(Boolean).join("\n\n");
  if (!combined) return null;
  const preview = combined.length > 6000 ? `${combined.slice(0, 6000)}\n\n…（共 ${combined.length} 字）` : combined;
  return (
    <div className="mb-1.5 min-w-0 max-w-full">
      <button type="button" onClick={() => setOpen((v) => !v)} className="inline-flex max-w-full cursor-pointer items-center gap-1 rounded py-0.5 text-xs text-muted hover:text-subtext">
        <ChevronRight size={11} className={`shrink-0 motion-safe:transition-transform ${open ? "rotate-90" : ""}`} />
        <Brain size={11} className="shrink-0 opacity-75" />
        <span className="truncate">思考 · {combined.length} 字</span>
      </button>
      {open && <div className="mt-1 max-h-44 overflow-y-auto border-s border-border-variant py-1 ps-2.5 font-mono text-2xs leading-relaxed whitespace-pre-wrap wrap-anywhere text-subtext">{preview}</div>}
    </div>
  );
});

const ToolsPill = memo(({ parts }: { parts: readonly ChatPart[] }) => {
  const [open, setOpen] = useState(false);
  const [showAll, setShowAll] = useState(false);
  if (parts.length === 0) return null;
  const names = Array.from(new Set(parts.map((p) => p.tool || "tool")));
  const running = parts.some((p) => p.state?.status === "running");
  const hasErr = parts.some((p) => p.state?.status === "error" || Boolean(p.state?.error));
  const displayed = showAll || parts.length <= 25 ? parts : parts.slice(0, 25);
  return (
    <div className="mb-1.5 min-w-0 max-w-full">
      <button type="button" onClick={() => setOpen((v) => !v)} className="inline-flex max-w-full cursor-pointer items-center gap-1 rounded py-0.5 text-xs text-muted hover:text-subtext">
        <ChevronRight size={11} className={`shrink-0 motion-safe:transition-transform ${open ? "rotate-90" : ""}`} />
        {running ? <Loader2 size={11} className="shrink-0 motion-safe:animate-spin text-accent-green" /> : hasErr ? <XCircle size={11} className="shrink-0 text-accent-amber" /> : <Wrench size={11} className="shrink-0 opacity-75" />}
        <span className="truncate">{parts.length} 次工具 · {names.slice(0, 3).join(" · ")}{names.length > 3 ? " 等" : ""}</span>
      </button>
      {open && (
        <div className="mt-1 flex max-h-52 flex-col gap-1 overflow-y-auto border-s border-border-variant py-1 ps-2.5 text-2xs [scrollbar-width:thin]">
          {displayed.map((p) => (
            <div key={p.id} className="flex min-w-0 items-start gap-1.5 text-subtext">
              {p.state?.status === "running" ? <Loader2 size={11} className="mt-0.5 shrink-0 motion-safe:animate-spin text-accent-green" /> : p.state?.status === "error" || p.state?.error ? <XCircle size={11} className="mt-0.5 shrink-0 text-accent-red" /> : <CheckCircle2 size={11} className="mt-0.5 shrink-0 text-muted" />}
              <span className="shrink-0 font-mono font-medium text-text">{p.tool || "tool"}</span>
              {(p.state?.title || p.state?.error) && <span className="min-w-0 flex-1 truncate text-muted">{p.state.error || p.state.title}</span>}
            </div>
          ))}
          {!showAll && parts.length > 25 && (
            <button type="button" onClick={() => setShowAll(true)} className="mt-1 cursor-pointer self-start rounded px-1.5 py-0.5 text-2xs text-subtext hover:bg-surface hover:text-text">
              展开其余 {parts.length - 25} 项工具调用
            </button>
          )}
        </div>
      )}
    </div>
  );
});

const SentAnnotationsPill = memo(({ annotations }: { annotations: readonly { id: string; text: string }[] }) => {
  const [open, setOpen] = useState(false);
  if (annotations.length === 0) return null;
  return (
    <div className="mb-1.5 min-w-0 max-w-full">
      <button type="button" onClick={() => setOpen((v) => !v)} className="inline-flex max-w-full cursor-pointer items-center gap-1 rounded border border-border-variant/70 bg-background/60 px-2 py-0.5 text-2xs text-subtext hover:border-border hover:text-text">
        <MessageSquareQuote size={11} className="shrink-0 text-accent-amber" />
        <span className="shrink-0 font-medium">{annotations.length === 1 ? "划线引用" : `${annotations.length} 处划线引用`}</span>
        {!open && <span className="min-w-0 max-w-52 truncate text-muted">· {annotations[0].text.replace(/\s+/g, " ").trim()}</span>}
        <ChevronRight size={10} className={`shrink-0 motion-safe:transition-transform ${open ? "rotate-90" : ""}`} />
      </button>
      {open && (
        <div className="mt-1 flex flex-col gap-1 border-s-2 border-accent-amber/60 ps-2">
          {annotations.map((ann) => <div key={ann.id} className="text-2xs leading-relaxed whitespace-pre-wrap wrap-anywhere text-subtext">{ann.text}</div>)}
        </div>
      )}
    </div>
  );
});

const CodexCommentDialog = memo(({
  dialog, canBranch, onClose, onSendComment, onStageBatch, onBranchFromComment,
}: {
  dialog: CommentDialogState; canBranch: boolean; onClose: () => void;
  onSendComment: (comment: string) => Promise<void>; onStageBatch: (comment: string) => void; onBranchFromComment: (comment: string) => Promise<void>;
}) => {
  const [comment, setComment] = useState("");
  const [submitting, setSubmitting] = useState<"comment" | "branch" | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  useEffect(() => { const id = window.requestAnimationFrame(() => textareaRef.current?.focus()); return () => window.cancelAnimationFrame(id); }, []);
  useEffect(() => {
    const onDown = (e: PointerEvent) => { if (cardRef.current && e.target instanceof Node && !cardRef.current.contains(e.target)) onClose(); };
    document.addEventListener("pointerdown", onDown, true);
    return () => document.removeEventListener("pointerdown", onDown, true);
  }, [onClose]);

  const vw = typeof window !== "undefined" ? window.innerWidth : 1024;
  const vh = typeof window !== "undefined" ? window.innerHeight : 768;
  const cardW = Math.min(360, vw - 24);
  const isBranchDefault = dialog.mode === "branch";
  const submit = async (kind: "comment" | "branch") => {
    if (submitting) return;
    setSubmitting(kind);
    try { if (kind === "branch") await onBranchFromComment(comment.trim()); else await onSendComment(comment.trim()); }
    finally { setSubmitting(null); }
  };

  return (
    <EscapeScope enabled onEscape={onClose}>
      <div
        ref={cardRef} className="orx-codex-comment-dialog fixed z-[95] overflow-hidden rounded-xl border border-border bg-background shadow-2xl"
        style={{ left: Math.max(12, Math.min(vw - cardW - 12, dialog.x - cardW / 2)), top: Math.max(12, Math.min(vh - 210, dialog.top)), width: cardW }}
        onMouseDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-2 border-b border-border-variant/70 bg-surface/50 px-3 py-1.5 text-2xs font-medium text-text">
          <div className="flex items-center gap-1.5">
            {isBranchDefault ? <><GitBranch size={12} className="text-accent-blue" /><span>创建侧边分支并追问</span></> : <><MessageSquareQuote size={12} className="text-accent-amber" /><span>划线评论 · 发给当前对话</span></>}
          </div>
          <button type="button" onClick={onClose} aria-label="关闭评论框" className="flex h-5 w-5 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-text"><X size={12} /></button>
        </div>
        <div className="border-b border-border-variant/50 bg-surface/25 px-3 py-2">
          <div className="line-clamp-2 border-s-2 border-accent-amber/75 ps-2 text-2xs leading-relaxed text-subtext">{dialog.text.replace(/\s+/g, " ")}</div>
        </div>
        <div className="p-2.5">
          <textarea
            ref={textareaRef} rows={2} spellCheck={false} value={comment} onChange={(e) => setComment(e.target.value)}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Escape") { e.preventDefault(); onClose(); }
              else if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void submit(isBranchDefault ? "branch" : "comment"); }
            }}
            placeholder={isBranchDefault ? "输入要在右侧分支中追问的问题… (Enter 创建并发送)" : "输入针对这段话的评论或追问… (Enter 直接发送)"}
            className="w-full resize-none rounded-lg border border-border-variant bg-surface/40 px-2.5 py-1.5 text-xs leading-relaxed text-text placeholder:text-muted outline-none focus:border-border"
          />
          <div className="mt-2 flex items-center justify-between gap-1.5">
            <div className="flex items-center gap-1">
              {!isBranchDefault && (
                <button type="button" onClick={() => onStageBatch(comment.trim())} className="inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md border border-border-variant bg-surface/70 px-2 text-2xs text-subtext hover:border-border hover:text-text">
                  <Plus size={11} /><span>暂存多条</span>
                </button>
              )}
              {canBranch && !isBranchDefault && (
                <button type="button" disabled={submitting !== null} onClick={() => void submit("branch")} className="inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md border border-border-variant bg-surface/70 px-2 text-2xs text-subtext hover:border-border hover:text-text disabled:opacity-50">
                  {submitting === "branch" ? <Loader2 size={11} className="motion-safe:animate-spin" /> : <GitBranch size={11} className="text-accent-blue" />}<span>分支追问</span>
                </button>
              )}
            </div>
            <button type="button" disabled={submitting !== null} onClick={() => void submit(isBranchDefault ? "branch" : "comment")} className="inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md bg-text px-2.5 text-2xs font-medium text-background hover:opacity-90 disabled:opacity-50">
              {submitting ? <Loader2 size={11} className="motion-safe:animate-spin" /> : isBranchDefault ? <GitBranch size={11} /> : <CornerDownLeft size={11} />}
              <span>{isBranchDefault ? "创建分支" : "发送评论"}</span>
            </button>
          </div>
          <div className="mt-1.5 flex items-center justify-between text-2xs text-muted">
            <span>Enter 发送 · Shift+Enter 换行</span>
            <span>Esc 关闭</span>
          </div>
        </div>
      </div>
    </EscapeScope>
  );
});

const EmbeddedFollowUpComposer = memo(({
  sessionId, session, onEnsureSession, isBusy, inputRef, annotations, quotedExcerpt, onClearQuotedExcerpt,
  composerPlaceholder, composerDensity = "standard", externalDraftPatch, onExternalDraftApplied,
  onBuildTurnAnnotations, onTurnSendError, onRemoveAnnotation, onClearAnnotations, onSent, onTurnStart, onInterrupt,
}: {
  sessionId: string; session?: ChatSession | null; onEnsureSession?: (preferredSelection?: ModelSelection | null) => Promise<EnsuredChatSession>;
  isBusy: boolean; inputRef: React.RefObject<HTMLTextAreaElement | null>; annotations: readonly PendingEmbedAnnotation[];
  quotedExcerpt?: string | null; onClearQuotedExcerpt?: () => void; composerPlaceholder?: string; composerDensity?: ChatAppearance["composerDensity"];
  externalDraftPatch?: DraftPatch | null; onExternalDraftApplied?: (seq: number) => void;
  onBuildTurnAnnotations?: BuildTurnAnnotations; onTurnSendError?: () => void;
  onRemoveAnnotation: (id: string) => void; onClearAnnotations: () => void; onSent: () => void; onTurnStart: () => () => void; onInterrupt: () => void;
}) => {
  const workspace = useWorkspace();
  const [draft, setDraft] = useState("");
  const lastAppliedSeq = useRef(0);
  const [sending, setSending] = useState(false);
  const [switchingAgent, setSwitchingAgent] = useState(false);
  const [annotationsExpanded, setAnnotationsExpanded] = useState(true);
  const [modelOverride, setModelOverride] = useState<Partial<ModelSelection>>({});
  const prevSidRef = useRef(sessionId);
  useEffect(() => { if (prevSidRef.current && prevSidRef.current !== sessionId) setModelOverride({}); prevSidRef.current = sessionId; }, [sessionId]);

  const { data: harnesses = [] } = useQuery(workspace.queries.getHarnessesQuery());
  const baseSelection = useMemo<ModelSelection | null>(() => {
    if (session) {
      const h = harnesses.find((c) => c.id === session.harness && (c.profile?.id ?? null) === (session.profile ?? null));
      const model = session.model ?? h?.defaultModel ?? "";
      if (model) {
        return {
          harness: session.harness, profile: session.profile ?? null, model,
          serviceTier: session.serviceTier ?? (h ? reconcileServiceTier(h, model, null) : null),
          permissionMode: session.permissionMode ?? h?.options?.defaultPermissionMode ?? null,
          reasoningLevel: session.reasoningLevel ?? (h ? reasoningFor(h, model).defaultId : null),
        };
      }
    }
    return defaultSelection(harnesses);
  }, [harnesses, session]);

  const effectiveSelection = useMemo<ModelSelection | null>(() => (baseSelection ? { ...baseSelection, ...modelOverride } : null), [baseSelection, modelOverride]);
  const activeHarness = useMemo(
    () => (effectiveSelection ? harnesses.find((c) => c.id === effectiveSelection.harness && (c.profile?.id ?? null) === (effectiveSelection.profile ?? null)) : undefined),
    [effectiveSelection, harnesses],
  );
  const reasoning = useMemo(() => reasoningFor(activeHarness, effectiveSelection?.model), [activeHarness, effectiveSelection?.model]);

  const handleSelectModel = useCallback((next: ModelSelection) => {
    const otherAgent = Boolean(session && (next.harness !== session.harness || (next.profile ?? null) !== (session.profile ?? null)));
    setModelOverride(next);
    if (otherAgent && session) {
      setSwitchingAgent(true);
      void mutPatchChatSession.runAsHeadlessPromise(workspace, session, { agent: next }, {})
        .then(() => setModelOverride({}))
        .catch((err) => { setModelOverride({}); showAlert(err instanceof Error ? err.message : m.chat_switch_agent_failed(), "error"); })
        .finally(() => setSwitchingAgent(false));
    }
  }, [session, workspace]);

  const handleSelectReasoning = useCallback((id: string) => setModelOverride((p) => ({ ...p, reasoningLevel: id })), []);
  const handleOpenModelSettings = useCallback(() => showAlert("请在左侧「Agents」设置中管理模型与账号", "info"), []);
  const handleCompact = useCallback(async () => {
    if (!activeHarness?.supportsCompaction || !sessionId) return;
    if (isBusy) { showAlert(m.chat_compact_busy(), "info"); return; }
    try {
      await mutCompactChatSession.runAsHeadlessPromise(workspace, sessionId, {});
      void workspace.queries.refreshChatMessages(sessionId).catch(() => {});
    } catch (err) { showAlert(err instanceof Error ? err.message : String(err), "error"); }
  }, [activeHarness?.supportsCompaction, isBusy, sessionId, workspace]);

  const hasAttachment = annotations.length > 0 || Boolean(quotedExcerpt?.trim());
  const canSend = Boolean((draft.trim() || hasAttachment) && (sessionId || onEnsureSession) && !sending && !switchingAgent);
  const minInputHeight = composerDensity === "compact" ? 20 : 26;
  const syncHeight = useCallback(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(Math.max(el.scrollHeight, minInputHeight), 112)}px`;
  }, [inputRef, minInputHeight]);

  useEffect(() => { if (!draft && inputRef.current) inputRef.current.style.height = `${minInputHeight}px`; }, [draft, inputRef, minInputHeight]);
  useLayoutEffect(() => {
    if (!externalDraftPatch || externalDraftPatch.seq <= 0 || externalDraftPatch.seq === lastAppliedSeq.current) return;
    const { seq, text, mode } = externalDraftPatch;
    lastAppliedSeq.current = seq;
    setDraft((prev) => (mode === "append" && prev.trim() ? `${prev.trimEnd()}\n\n${text}` : text));
    onExternalDraftApplied?.(seq);
    requestAnimationFrame(() => { syncHeight(); inputRef.current?.focus(); });
  }, [externalDraftPatch, inputRef, onExternalDraftApplied, syncHeight]);

  const handleSend = useCallback(async () => {
    const rawText = draft.trim();
    if ((!rawText && !hasAttachment) || (!sessionId && !onEnsureSession) || isBusy || sending || switchingAgent) return;
    setSending(true);
    const markTurnAccepted = onTurnStart();
    try {
      let targetSid = sessionId;
      let contextPreamble: string | undefined;
      if (!targetSid && onEnsureSession) {
        const ensured = await onEnsureSession(effectiveSelection);
        targetSid = ensured.sessionId;
        contextPreamble = ensured.contextPreamble;
      }
      if (!targetSid) return;
      const wireList: Array<{ text: string }> = [];
      if (contextPreamble?.trim()) wireList.push({ text: contextPreamble.trim() });
      wireList.push(...(await onBuildTurnAnnotations?.() ?? []));
      if (quotedExcerpt?.trim()) wireList.push({ text: quotedExcerpt.trim() });
      wireList.push(...annotations.map(({ text }) => ({ text })));
      const sent = await workspace.api.sendChatMessage(
        targetSid, rawText || m.chat_asked_about_selection(), `ct_${crypto.randomUUID()}`,
        effectiveSelection ? { model: effectiveSelection.model ?? undefined, reasoningLevel: effectiveSelection.reasoningLevel ?? undefined, serviceTier: effectiveSelection.serviceTier ?? undefined, permissionMode: effectiveSelection.permissionMode ?? undefined } : {},
        undefined,
        wireList.length > 0 ? wireList : undefined,
      );
      if (!sent.ok) throw new Error("未能发送对话消息");
      setDraft(""); onClearAnnotations(); onClearQuotedExcerpt?.(); onSent();
      if ("turn" in sent && sent.turn.turnId && !sent.turn.queued && !sent.turn.existing) markTurnAccepted();
      void workspace.queries.refreshChatMessages(targetSid).catch(() => {});
    } catch (err) {
      onTurnSendError?.(); showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally { setSending(false); }
  }, [annotations, draft, effectiveSelection, hasAttachment, isBusy, onBuildTurnAnnotations, onClearAnnotations, onClearQuotedExcerpt, onEnsureSession, onSent, onTurnSendError, onTurnStart, quotedExcerpt, sending, sessionId, switchingAgent, workspace.api, workspace.queries]);

  return (
    <div data-chat-composer-density={composerDensity} className="group/composer mt-2 min-w-0 max-w-full rounded-xl border border-border-variant bg-surface/35 px-3 py-2 focus-within:border-border data-[chat-composer-density=compact]:mt-1 data-[chat-composer-density=compact]:rounded-lg data-[chat-composer-density=compact]:px-2 data-[chat-composer-density=compact]:py-1" onKeyDown={(e) => e.stopPropagation()}>
      {quotedExcerpt && (
        <div className="mb-1.5 flex min-w-0 items-start gap-1.5 rounded-lg border border-border-variant bg-background/80 px-2 py-1 text-2xs">
          <MessageSquareQuote size={11} className="mt-0.5 shrink-0 text-accent-amber" />
          <span className="min-w-0 flex-1 line-clamp-2 wrap-anywhere text-subtext">{quotedExcerpt.replace(/\s+/g, " ")}</span>
          {onClearQuotedExcerpt && <button type="button" onClick={onClearQuotedExcerpt} aria-label="移除引用" className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:text-text"><X size={10} /></button>}
        </div>
      )}
      {annotations.length > 0 && (
        <div className="mb-1.5 rounded-lg border border-border-variant/75 bg-background/70 px-2 py-1 text-2xs">
          <div className="flex items-center justify-between gap-2">
            <button type="button" onClick={() => setAnnotationsExpanded((v) => !v)} className="inline-flex cursor-pointer items-center gap-1 font-medium text-subtext hover:text-text">
              <ChevronRight size={10} className={`motion-safe:transition-transform ${annotationsExpanded ? "rotate-90" : ""}`} />
              <span>已暂存 {annotations.length} 处划线引用</span>
            </button>
            <button type="button" onClick={onClearAnnotations} className="cursor-pointer text-muted hover:text-text">清空</button>
          </div>
          {annotationsExpanded && (
            <div className="mt-1 flex flex-col gap-1">
              {annotations.map((ann, idx) => (
                <div key={ann.id} className="flex items-start gap-1.5 rounded bg-surface/60 px-1.5 py-1">
                  <span className="shrink-0 font-mono text-2xs text-muted">#{idx + 1}</span>
                  <span className="min-w-0 flex-1 line-clamp-2 wrap-anywhere text-subtext">{ann.text.replace(/\s+/g, " ")}</span>
                  <button type="button" aria-label={`移除划线引用 ${idx + 1}`} onClick={() => onRemoveAnnotation(ann.id)} className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:text-text"><X size={10} /></button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
      <textarea
        ref={inputRef} rows={1} spellCheck={false} value={draft}
        onChange={(e) => { setDraft(e.target.value); syncHeight(); }}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void handleSend(); }
          else if (e.key === "Escape") { e.preventDefault(); e.currentTarget.blur(); }
        }}
        placeholder={annotations.length > 0 ? "补充针对划线的评论或追问…" : quotedExcerpt ? "围绕引用的段落继续向 OpenResearch 追问…" : composerPlaceholder || "继续追问，或在上方划选文字评论与分叉…"}
        className="orx-ghost-input max-h-28 w-full resize-none text-menu leading-relaxed text-text placeholder:text-muted/70"
      />
      <div className="mt-1.5 flex min-w-0 flex-wrap items-center justify-end gap-1.5 border-t border-border-variant/50 pt-1.5 group-data-[chat-composer-density=compact]/composer:mt-0.5 group-data-[chat-composer-density=compact]/composer:pt-0.5">
        <span className="me-auto hidden text-2xs text-muted/80 @[360px]/chatembed:inline">Enter 发送 · Shift+Enter 换行</span>
        {effectiveSelection && (
          <div onMouseDown={(e) => e.stopPropagation()} className="flex min-w-0 max-w-full items-center [&_button.composer-pill]:h-6 [&_button.composer-pill]:px-1.5 [&_button.composer-pill]:text-2xs">
            <ModelPicker value={effectiveSelection} onSelect={handleSelectModel} onOpenSettings={handleOpenModelSettings} reasoningChoices={reasoning.choices} defaultReasoningId={reasoning.defaultId} onSelectReasoning={handleSelectReasoning} disabled={switchingAgent} />
          </div>
        )}
        {activeHarness?.supportsCompaction && sessionId && (
          <button type="button" onClick={() => void handleCompact()} title="压缩对话上下文" className="inline-flex h-6 cursor-pointer items-center rounded border border-border-variant bg-surface/60 px-1.5 text-2xs text-subtext hover:border-border hover:text-text">压缩</button>
        )}
        {isBusy ? (
          <IconButton className="send-btn h-7 w-7" variant="filled" onClick={onInterrupt} aria-label="停止当前生成"><X size={15} /></IconButton>
        ) : (
          <IconButton className="send-btn h-7 w-7" variant="primary" disabled={!canSend} onClick={() => void handleSend()} aria-label="发送给 OpenResearch (Enter)">
            {sending ? <Loader2 size={14} className="motion-safe:animate-spin" /> : <CornerDownLeft size={15} />}
          </IconButton>
        )}
      </div>
    </div>
  );
});

function sameChatPartSlice(prev: readonly ChatPart[], next: readonly ChatPart[]): boolean {
  if (prev === next) return true;
  if (prev.length !== next.length) return false;
  return prev.every((a, i) => {
    const b = next[i];
    return a === b || (a.id === b.id && a.type === b.type && a.text === b.text && a.tool === b.tool && a.state?.status === b.state?.status && a.state?.title === b.state?.title && a.state?.error === b.state?.error && a.prompt?.resolved === b.prompt?.resolved);
  });
}

const EmbeddedMessageRow = memo(
  ({ message, projectId, sessionId, streaming, editable, onExtract, onSaveOutput, onOpenFile }: {
    message: ChatMessage; projectId: string; sessionId: string; streaming: boolean; editable: boolean;
    onExtract: (markdown: string) => void; onSaveOutput?: (markdown: string) => void; onOpenFile?: OpenFile;
  }) => {
    const textContent = extractMessageText(message.parts);
    if (message.role === "user") {
      const attachmentCount = message.parts.filter((p) => p.type === "attachment").length;
      const sentAnnotations = extractMessageAnnotations(message.parts).filter((a) => !isChatOrchestratorContextAnnotation(a.text));
      return (
        <div data-chat-message-id={message.id} className="flex min-w-0 flex-col items-end">
          <div className="max-w-[92%] min-w-0 rounded-xl border border-border-variant/75 bg-surface/65 px-3 py-2 text-menu leading-relaxed text-text">
            <SentAnnotationsPill annotations={sentAnnotations} />
            {attachmentCount > 0 && <div className="mb-1 inline-flex items-center gap-1 rounded bg-background/70 px-1.5 py-0.5 text-2xs text-subtext"><ImageIcon size={11} /><span>{attachmentCount} 个附件</span></div>}
            <div data-embed-message-body="user" className="whitespace-pre-wrap wrap-anywhere">{textContent}</div>
          </div>
        </div>
      );
    }
    return (
      <div data-chat-message-id={message.id} className="group/msg relative min-w-0 max-w-full">
        <ReasoningPill parts={message.parts.filter((p) => p.type === "reasoning" && p.text?.trim())} />
        <ToolsPill parts={message.parts.filter((p) => p.type === "tool")} />
        {textContent && (
          <div data-embed-message-body="assistant" className="orx-chat-embed-md min-w-0 max-w-full text-menu leading-relaxed text-text">
            <ChatImageScope projectId={projectId} sessionId={sessionId}><Md text={textContent} onOpenFile={onOpenFile} /></ChatImageScope>
          </div>
        )}
        {editable && textContent && !streaming && (
          <div className="mt-1 flex items-center gap-1 opacity-0 transition-opacity group-hover/msg:opacity-100 focus-within:opacity-100">
            <button type="button" onClick={() => onExtract(textContent)} className="inline-flex h-5.5 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs text-muted hover:bg-surface hover:text-text">
              <ArrowDownToLine size={11} /><span>摘录到笔记</span>
            </button>
            {onSaveOutput && (
              <button type="button" onClick={() => onSaveOutput(textContent)} className="inline-flex h-5.5 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs text-muted hover:bg-surface hover:text-text">
                <Bookmark size={11} /><span>收藏</span>
              </button>
            )}
          </div>
        )}
      </div>
    );
  },
  (p, n) => p.message.id === n.message.id && p.message.role === n.message.role && p.projectId === n.projectId && p.sessionId === n.sessionId && p.streaming === n.streaming && p.editable === n.editable && p.onExtract === n.onExtract && p.onSaveOutput === n.onSaveOutput && p.onOpenFile === n.onOpenFile && sameChatPartSlice(p.message.parts, n.message.parts),
);

export const EmbeddedChatPane = memo(({
  sessionId, session, projectId, heightPx, fillHeight = false, editable, initialBusy = false,
  composerRef: externalComposerRef, composerDensity = "standard", externalDraftPatch, onExternalDraftApplied,
  onEnsureSession, quickPrompts, emptyHint, quotedExcerpt, onClearQuotedExcerpt, composerPlaceholder,
  onBuildTurnAnnotations, onTurnSendError, onExtractMarkdown, onSaveOutput, onOpenInMainPane, onStartSideBranch,
  onRebind, onMetaChange, latestMarkdownRef, initialVisibleCount = 8, onVisibleCountChange,
  scrollAnchorRef, scrollControllerRef, scrollRestoreTrigger = 0,
}: {
  sessionId: string; session?: ChatSession | null; projectId: string; heightPx: number; fillHeight?: boolean; editable: boolean;
  initialBusy?: boolean; composerRef?: React.RefObject<HTMLTextAreaElement | null>; composerDensity?: ChatAppearance["composerDensity"];
  externalDraftPatch?: DraftPatch | null; onExternalDraftApplied?: (seq: number) => void;
  onEnsureSession?: (preferredSelection?: ModelSelection | null) => Promise<EnsuredChatSession>;
  quickPrompts?: readonly string[]; emptyHint?: string; quotedExcerpt?: string | null; onClearQuotedExcerpt?: () => void;
  composerPlaceholder?: string; contextBadge?: string; distillLabel?: string;
  onBuildTurnAnnotations?: BuildTurnAnnotations; onTurnSendError?: () => void; onExtractMarkdown: (markdown: string) => void;
  onSaveOutput?: (markdown: string) => void;
  onOpenInMainPane?: () => void; onStartSideBranch?: (parentSessionId: string, excerpt?: string, question?: string) => Promise<unknown>;
  onRebind?: () => void; onMetaChange?: (meta: EmbeddedPaneMeta) => void; latestMarkdownRef?: React.RefObject<string | null>;
  onDispatchAssistantReply?: DispatchAssistantReply;
  initialVisibleCount?: number; onVisibleCountChange?: (count: number) => void;
  scrollAnchorRef?: React.RefObject<ChatScrollAnchor | null>;
  scrollControllerRef?: React.RefObject<EmbeddedChatScrollController | null>;
  scrollRestoreTrigger?: number;
}) => {
  const workspace = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const host = useContext(NotesHostContext);
  const highlightOwnerId = useId();
  const internalComposerRef = useRef<HTMLTextAreaElement>(null);
  const composerRef = externalComposerRef ?? internalComposerRef;
  const scrollRef = useRef<HTMLDivElement>(null);
  const contentListRef = useRef<HTMLDivElement>(null);

  const [visibleCount, setVisibleCount] = useState(() => Math.max(8, initialVisibleCount));
  const [liveBusy, setLiveBusy] = useState<boolean | null>(null);
  const [liveSessionOverride, setLiveSessionOverride] = useState<ChatSession | null>(null);
  const [atBottom, setAtBottom] = useState(() => scrollAnchorRef?.current ? scrollAnchorRef.current.wasAtBottom : true);
  const [pendingAnnotations, setPendingAnnotations] = useState<PendingEmbedAnnotation[]>([]);
  const [selectionPopover, setSelectionPopover] = useState<SelectionPopoverState | null>(null);
  const [commentDialog, setCommentDialog] = useState<CommentDialogState | null>(null);
  const [sendingQuick, setSendingQuick] = useState(false);

  const busyRevisionRef = useRef(0);
  const stickBottomRef = useRef(scrollAnchorRef?.current ? scrollAnchorRef.current.wasAtBottom : true);
  const programmaticScrollRef = useRef(false);
  const lastScrollTopRef = useRef(0);
  const lastTouchYRef = useRef<number | null>(null);
  const selectingWithPointerRef = useRef(false);
  const prevSessionIdForResetRef = useRef(sessionId);

  const prepareTurn = useCallback(() => {
    const rev = busyRevisionRef.current;
    return () => { if (busyRevisionRef.current === rev) setLiveBusy(true); };
  }, []);

  const sessionsFallbackQuery = useQuery({ ...workspace.queries.listAllChatSessionsQuery(), enabled: Boolean(sessionId && !session), staleTime: 20_000 });
  const effectiveSession = useMemo(
    () => liveSessionOverride ?? session ?? (sessionsFallbackQuery.data ?? []).find((s: ChatSession) => s.id === sessionId) ?? null,
    [liveSessionOverride, session, sessionId, sessionsFallbackQuery.data],
  );
  const effectiveProjectId = projectId || effectiveSession?.projectId || host.currentProjectId || "";
  const isBusy = liveBusy ?? (initialBusy || Boolean(effectiveSession?.busy));

  useEmbedAnnotationHighlights(highlightOwnerId, pendingAnnotations, commentDialog?.range ?? selectionPopover?.range ?? null);

  useEffect(() => {
    onVisibleCountChange?.(visibleCount);
  }, [onVisibleCountChange, visibleCount]);

  useEffect(() => {
    if (prevSessionIdForResetRef.current === sessionId) return;
    prevSessionIdForResetRef.current = sessionId;
    setVisibleCount(8); setLiveBusy(null); setLiveSessionOverride(null); setPendingAnnotations([]);
    setSelectionPopover(null); setCommentDialog(null); stickBottomRef.current = true; setAtBottom(true);
  }, [sessionId]);

  useEffect(() => {
    if (!scrollControllerRef) return undefined;
    scrollControllerRef.current = {
      captureAnchor: () => captureChatScrollAnchor(scrollRef.current, stickBottomRef.current),
    };
    return () => {
      scrollControllerRef.current = null;
    };
  }, [scrollControllerRef]);

  useEffect(() => {
    if (!sessionId) return undefined;
    return subscribeChatEvents(workspace.events, (event) => {
      if (event.type === "busy" && event.sessionId === sessionId) { busyRevisionRef.current += 1; setLiveBusy(event.busy); }
      else if (event.type === "session" && event.session.id === sessionId) { busyRevisionRef.current += 1; setLiveBusy(event.session.busy); setLiveSessionOverride(event.session); }
      else if (event.type === "reconnected") { busyRevisionRef.current += 1; setLiveBusy(null); setLiveSessionOverride(null); }
    });
  }, [sessionId, workspace.events]);

  const msgQuery = useQuery({ ...workspace.queries.getChatMessagesQuery(sessionId), enabled: Boolean(sessionId) });
  const transcriptStatus = msgQuery.error && "status" in msgQuery.error ? msgQuery.error.status : null;
  const transcriptError = sessionId && msgQuery.isError
    ? transcriptStatus === 401 ? "登录已失效，请重新登录后读取对话。" : transcriptStatus === 403 ? "当前登录没有权限读取此对话。" : transcriptStatus === 404 ? "服务器找不到此对话。" : "暂时无法读取对话，请重试。"
    : null;
  const { refetch: refetchTranscript } = msgQuery;

  const messages = useMemo(() => activePath(msgQuery.data?.messages ?? [], msgQuery.data?.activeLeafId ?? null), [msgQuery.data?.messages, msgQuery.data?.activeLeafId]);
  const visibleMessages = useMemo(() => (messages.length > visibleCount ? messages.slice(-visibleCount) : messages), [messages, visibleCount]);
  const hiddenCount = Math.max(0, messages.length - visibleMessages.length);
  const latestAssistantMd = useMemo(() => extractLatestAssistantMarkdown(messages), [messages]);
  if (latestMarkdownRef) latestMarkdownRef.current = latestAssistantMd;
  const hasLatestAssistantMd = Boolean(latestAssistantMd);
  const latestMdRef = useRef<string | null>(latestAssistantMd);
  latestMdRef.current = latestAssistantMd;

  useEffect(() => {
    onMetaChange?.({ messageCount: messages.length, latestAssistantMd: latestMdRef.current, busy: isBusy });
  }, [hasLatestAssistantMd, isBusy, messages.length, onMetaChange]);

  const snapElementToBottom = useCallback((el: HTMLDivElement) => {
    const sel = window.getSelection();
    if (selectingWithPointerRef.current || (sel && !sel.isCollapsed && el.contains(sel.anchorNode))) return;
    programmaticScrollRef.current = true;
    const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
    el.scrollTop = maxScroll;
    lastScrollTopRef.current = el.scrollTop;
    if (typeof window !== "undefined") window.requestAnimationFrame(() => { programmaticScrollRef.current = false; });
    else programmaticScrollRef.current = false;
  }, []);

  const scrollToBottom = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    stickBottomRef.current = true; snapElementToBottom(el); setAtBottom(true);
  }, [snapElementToBottom]);

  // Restore saved fullscreen enter/exit reading anchor BEFORE auto-stick-to-bottom runs.
  useLayoutEffect(() => {
    const pending = scrollAnchorRef?.current;
    const scrollEl = scrollRef.current;
    if (!pending || !scrollEl) return undefined;
    stickBottomRef.current = pending.wasAtBottom;
    setAtBottom(pending.wasAtBottom);
    const apply = () => {
      const targetEl = scrollRef.current;
      if (!targetEl) return;
      programmaticScrollRef.current = true;
      const restored = restoreChatScrollAnchor(targetEl, pending);
      if (restored !== null) lastScrollTopRef.current = restored;
    };
    apply();
    if (messages.length === 0 && msgQuery.isLoading) {
      programmaticScrollRef.current = false;
      return undefined;
    }
    let raf1: number | null = null;
    let raf2: number | null = null;
    let raf3: number | null = null;
    if (typeof window !== "undefined" && typeof window.requestAnimationFrame === "function") {
      raf1 = window.requestAnimationFrame(() => {
        apply();
        raf2 = window.requestAnimationFrame(() => {
          apply();
          if (scrollAnchorRef.current === pending) scrollAnchorRef.current = null;
          raf3 = window.requestAnimationFrame(() => {
            programmaticScrollRef.current = false;
          });
        });
      });
    } else {
      if (scrollAnchorRef.current === pending) scrollAnchorRef.current = null;
      programmaticScrollRef.current = false;
    }
    return () => {
      if (raf1 !== null) window.cancelAnimationFrame(raf1);
      if (raf2 !== null) window.cancelAnimationFrame(raf2);
      if (raf3 !== null) window.cancelAnimationFrame(raf3);
      programmaticScrollRef.current = false;
    };
  }, [messages.length, msgQuery.isLoading, scrollAnchorRef, scrollRestoreTrigger, sessionId]);

  useLayoutEffect(() => {
    if (!stickBottomRef.current || !scrollRef.current) return;
    snapElementToBottom(scrollRef.current);
  }, [sessionId, visibleMessages.length, isBusy, msgQuery.dataUpdatedAt, msgQuery.isSuccess, snapElementToBottom]);

  useEffect(() => {
    const contentEl = contentListRef.current;
    const scrollEl = scrollRef.current;
    if (!contentEl || !scrollEl || typeof ResizeObserver === "undefined") return undefined;
    let rafId: number | null = null;
    const ro = new ResizeObserver(() => {
      if (!stickBottomRef.current || rafId !== null) return;
      rafId = window.requestAnimationFrame(() => { rafId = null; if (stickBottomRef.current) snapElementToBottom(scrollEl); });
    });
    ro.observe(contentEl);
    return () => { ro.disconnect(); if (rafId !== null) window.cancelAnimationFrame(rafId); };
  }, [sessionId, msgQuery.isSuccess, snapElementToBottom]);

  useEffect(() => {
    if (!editable) { setSelectionPopover(null); return undefined; }
    let rafId: number | null = null;
    const onSelectionChange = () => {
      if (selectingWithPointerRef.current) return;
      const root = scrollRef.current;
      const sel = window.getSelection();
      if (!root || !sel || sel.isCollapsed || !sel.anchorNode || !root.contains(sel.anchorNode)) { setSelectionPopover(null); return; }
      setSelectionPopover(readEmbedTranscriptSelection(root));
    };
    const onPointerDown = (e: PointerEvent) => {
      const root = scrollRef.current;
      const { target } = e;
      if (target instanceof Element && (target.closest(".orx-chat-selection-action") || target.closest(".orx-codex-comment-dialog"))) return;
      if (!e.isPrimary || e.button !== 0 || !root || !(target instanceof Node) || !root.contains(target)) { setSelectionPopover(null); return; }
      selectingWithPointerRef.current = true; setSelectionPopover(null);
    };
    const onPointerEnd = (e: PointerEvent) => {
      if (!e.isPrimary || !selectingWithPointerRef.current) return;
      selectingWithPointerRef.current = false;
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(onSelectionChange);
    };
    document.addEventListener("selectionchange", onSelectionChange);
    document.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("pointerup", onPointerEnd, true);
    window.addEventListener("pointercancel", onPointerEnd, true);
    return () => {
      document.removeEventListener("selectionchange", onSelectionChange);
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("pointerup", onPointerEnd, true);
      window.removeEventListener("pointercancel", onPointerEnd, true);
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      selectingWithPointerRef.current = false;
    };
  }, [editable]);

  const hasSelection = Boolean(selectionPopover);
  useEffect(() => {
    if (!hasSelection) return undefined;
    let frame: number | null = null;
    const reposition = () => {
      if (frame !== null) return;
      frame = window.requestAnimationFrame(() => { frame = null; if (scrollRef.current && !selectingWithPointerRef.current) setSelectionPopover(readEmbedTranscriptSelection(scrollRef.current)); });
    };
    window.addEventListener("scroll", reposition, true);
    window.addEventListener("resize", reposition);
    return () => { window.removeEventListener("scroll", reposition, true); window.removeEventListener("resize", reposition); if (frame !== null) window.cancelAnimationFrame(frame); };
  }, [hasSelection]);

  const handleQuickPrompt = useCallback(async (promptText: string) => {
    if (sendingQuick || (!sessionId && !onEnsureSession)) return;
    setSendingQuick(true);
    const markTurnAccepted = prepareTurn();
    try {
      let targetSid = sessionId;
      let contextPreamble: string | undefined;
      if (!targetSid && onEnsureSession) { const ensured = await onEnsureSession(); targetSid = ensured.sessionId; contextPreamble = ensured.contextPreamble; }
      if (!targetSid) return;
      const wireList: Array<{ text: string }> = [];
      if (contextPreamble?.trim()) wireList.push({ text: contextPreamble.trim() });
      wireList.push(...(await onBuildTurnAnnotations?.() ?? []));
      if (quotedExcerpt?.trim()) wireList.push({ text: quotedExcerpt.trim() });
      wireList.push(...pendingAnnotations.map(({ text }) => ({ text })));
      const sent = await workspace.api.sendChatMessage(targetSid, promptText, `ct_${crypto.randomUUID()}`, {}, undefined, wireList.length > 0 ? wireList : undefined);
      if (!sent.ok) throw new Error("未能发送对话消息");
      onClearQuotedExcerpt?.(); setPendingAnnotations([]); stickBottomRef.current = true; setAtBottom(true);
      if ("turn" in sent && sent.turn.turnId && !sent.turn.queued && !sent.turn.existing) markTurnAccepted();
      void workspace.queries.refreshChatMessages(targetSid).catch(() => {});
    } catch (err) {
      onTurnSendError?.(); showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally { setSendingQuick(false); }
  }, [onBuildTurnAnnotations, onClearQuotedExcerpt, onEnsureSession, onTurnSendError, pendingAnnotations, prepareTurn, quotedExcerpt, sendingQuick, sessionId, workspace.api, workspace.queries]);

  const openCommentDialog = useCallback((mode: "comment" | "branch") => {
    if (!selectionPopover) return;
    setCommentDialog({ mode, text: selectionPopover.text, range: selectionPopover.range, x: selectionPopover.x, top: selectionPopover.bottom + 8 });
    setSelectionPopover(null); window.getSelection()?.removeAllRanges();
  }, [selectionPopover]);
  const handleExtractSelection = useCallback(() => {
    if (!selectionPopover) return;
    const md = selectionPopover.text;
    setSelectionPopover(null); window.getSelection()?.removeAllRanges(); onExtractMarkdown(md);
  }, [onExtractMarkdown, selectionPopover]);
  const handleSendInlineComment = useCallback(async (commentText: string) => {
    if (!commentDialog || !sessionId) return;
    const markTurnAccepted = prepareTurn();
    try {
      const sent = await workspace.api.sendChatMessage(sessionId, commentText || m.chat_asked_about_selection(), `ct_${crypto.randomUUID()}`, {}, undefined, [...(await onBuildTurnAnnotations?.() ?? []), { text: commentDialog.text }]);
      if (!sent.ok) throw new Error("未能发送对话消息");
      setCommentDialog(null); stickBottomRef.current = true;
      if ("turn" in sent && sent.turn.turnId && !sent.turn.queued && !sent.turn.existing) markTurnAccepted();
      void workspace.queries.refreshChatMessages(sessionId).catch(() => {});
    } catch (err) { onTurnSendError?.(); showAlert(err instanceof Error ? err.message : String(err), "error"); }
  }, [commentDialog, onBuildTurnAnnotations, onTurnSendError, prepareTurn, sessionId, workspace.api, workspace.queries]);
  const handleStageBatchFromDialog = useCallback((commentText: string) => {
    if (!commentDialog) return;
    setPendingAnnotations((c) => [...c, { id: `ann_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`, text: commentText ? `${commentDialog.text}\n\n（批注：${commentText}）` : commentDialog.text, range: commentDialog.range }]);
    setCommentDialog(null); window.requestAnimationFrame(() => composerRef.current?.focus());
  }, [commentDialog, composerRef]);
  const handleBranchFromDialog = useCallback(async (commentText: string) => {
    if (!commentDialog || !onStartSideBranch) return;
    const excerpt = commentDialog.text; setCommentDialog(null);
    await onStartSideBranch(sessionId, excerpt, commentText || undefined);
  }, [commentDialog, onStartSideBranch, sessionId]);
  const handleRemoveAnnotation = useCallback((id: string) => setPendingAnnotations((c) => c.filter((a) => a.id !== id)), []);
  const handleClearAnnotations = useCallback(() => setPendingAnnotations([]), []);
  const handleComposerSent = useCallback(() => { stickBottomRef.current = true; setAtBottom(true); }, []);
  const handleInterruptVoid = useCallback(() => {
    if (!sessionId) return;
    void interruptChat(workspace, sessionId).then(() => setLiveBusy(false)).catch((err) => showAlert(err instanceof Error ? err.message : String(err), "error"));
  }, [sessionId, workspace]);

  return (
    <div className={`relative flex min-w-0 flex-1 flex-col ${fillHeight ? "h-full min-h-0" : ""}`}>
      <div className={`relative flex min-w-0 flex-1 flex-col ${fillHeight ? "min-h-0" : ""}`}>
        <div
          ref={scrollRef}
          onWheel={(e) => { if (e.deltaY < 0) { stickBottomRef.current = false; setAtBottom(false); } }}
          onTouchStart={(e) => { lastTouchYRef.current = e.touches.length > 0 ? e.touches[0].clientY : null; }}
          onTouchMove={(e) => {
            const curY = e.touches.length > 0 ? e.touches[0].clientY : undefined;
            if (curY !== undefined && lastTouchYRef.current !== null && curY - lastTouchYRef.current > 4) { stickBottomRef.current = false; setAtBottom(false); }
            if (curY !== undefined) lastTouchYRef.current = curY;
          }}
          onKeyDown={(e) => { if (e.key === "ArrowUp" || e.key === "PageUp" || e.key === "Home") stickBottomRef.current = false; }}
          onScroll={(e) => {
            const el = e.currentTarget;
            const curTop = el.scrollTop;
            const prevTop = lastScrollTopRef.current;
            lastScrollTopRef.current = curTop;
            const dist = el.scrollHeight - curTop - el.clientHeight;
            if (!programmaticScrollRef.current && curTop < prevTop - 1) { stickBottomRef.current = false; if (dist > 12) setAtBottom(false); }
            else if (dist <= 16) { stickBottomRef.current = true; setAtBottom(true); }
            else if (!stickBottomRef.current || (!programmaticScrollRef.current && dist > 48)) { stickBottomRef.current = false; setAtBottom(false); }
          }}
          style={fillHeight ? undefined : { height: `${heightPx}px` }}
          className={`orx-chat-embed-transcript select-text overflow-y-auto py-1.5 pe-2 [scrollbar-width:thin] ${fillHeight ? "min-h-0 flex-1" : ""}`}
        >
          <div ref={contentListRef} className="flex min-w-0 flex-col gap-2.5">
            {transcriptError && (
              <div role="status" className="flex flex-wrap items-center justify-center gap-2 rounded-md border border-border bg-surface px-2.5 py-2 text-xs text-subtext">
                <span>{transcriptError}</span>
                <button type="button" disabled={msgQuery.isFetching} onClick={() => void refetchTranscript()} className="cursor-pointer rounded-md px-2 py-1 text-text hover:bg-panel disabled:opacity-50">重试读取</button>
                {transcriptStatus === 404 && editable && onRebind && <button type="button" onClick={onRebind} className="cursor-pointer rounded-md px-2 py-1 text-text hover:bg-panel">重新选择对话</button>}
              </div>
            )}
            {sessionId && msgQuery.isLoading ? (
              <div className="flex items-center justify-center gap-2 py-8 text-xs text-muted"><Loader2 size={14} className="motion-safe:animate-spin" /><span>加载对话记录...</span></div>
            ) : transcriptError && messages.length === 0 ? null : messages.length === 0 ? (
              <div className="flex flex-col items-center justify-center gap-2.5 py-6 text-center">
                <span className="text-xs text-muted">{emptyHint || "空对话 · 直接在下方输入问题，或点选快捷指令开启对话"}</span>
                {editable && quickPrompts && quickPrompts.length > 0 && (
                  <div className="flex max-w-xl flex-wrap justify-center gap-1.5">
                    {quickPrompts.map((qp) => (
                      <button key={qp} type="button" disabled={sendingQuick} onClick={() => void handleQuickPrompt(qp)} className="inline-flex cursor-pointer items-center gap-1 rounded-full border border-border-variant bg-surface/55 px-3 py-1 text-xs text-subtext hover:border-border hover:bg-surface hover:text-text disabled:opacity-50">
                        <Sparkles size={10.5} className="shrink-0 text-muted" /><span>{qp}</span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <>
                {hiddenCount > 0 && (
                  <div className="flex flex-wrap items-center justify-center gap-2 pb-1">
                    <button type="button" onClick={() => { stickBottomRef.current = false; setVisibleCount((c) => c + 12); }} className="cursor-pointer rounded-full border border-border-variant bg-surface px-2.5 py-0.5 text-2xs text-subtext hover:border-border hover:text-text">
                      加载更早 {Math.min(12, hiddenCount)} 条（剩余 {hiddenCount} 条）
                    </button>
                    {onOpenInMainPane && <button type="button" onClick={onOpenInMainPane} className="cursor-pointer rounded-full px-2 py-0.5 text-2xs text-muted hover:bg-surface hover:text-text">主栏看完整记录</button>}
                  </div>
                )}
                {visibleMessages.map((msg, idx) => (
                  <EmbeddedMessageRow key={msg.id} message={msg} projectId={effectiveProjectId} sessionId={sessionId} streaming={isBusy && idx === visibleMessages.length - 1} editable={editable} onExtract={onExtractMarkdown} onSaveOutput={onSaveOutput} />
                ))}
                {isBusy && <div className="flex items-center gap-1.5 px-1 text-2xs text-muted"><Loader2 size={11} className="motion-safe:animate-spin text-accent-green" /><span>OpenResearch 正在回复...</span></div>}
              </>
            )}
          </div>
        </div>
        {!atBottom && messages.length > 0 && (
          <button type="button" onClick={scrollToBottom} aria-label="滚动到最新消息" className="absolute end-3 bottom-2 z-20 inline-flex cursor-pointer items-center gap-1 rounded-full border border-border bg-background/95 px-2.5 py-1 text-2xs text-subtext shadow-md hover:bg-surface hover:text-text">
            <ArrowDown size={11} /><span>回到底部</span>
          </button>
        )}
      </div>

      {selectionPopover && createPortal(
        <EscapeScope enabled onEscape={() => setSelectionPopover(null)}>
          <div
            role="group" aria-label={m.chat_panel_selected_chat_text()}
            className="orx-chat-selection-action fixed z-[90] flex w-max max-w-[calc(100vw-1rem)] items-center gap-0.5 whitespace-nowrap rounded-lg border border-border bg-background p-1 shadow-lg"
            style={{ left: selectionPopover.x, top: selectionPopover.top, transform: "translateX(-50%)" }}
            onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
          >
            <button type="button" title="发送评论或暂存多条引用" onClick={() => openCommentDialog("comment")} className="inline-flex h-6.5 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-xs font-medium text-text hover:bg-surface"><MessageSquareQuote size={12} className="shrink-0 text-accent-amber" /><span>发送评论</span></button>
            {onStartSideBranch && (
              <>
                <span className="h-3.5 w-px shrink-0 bg-border-variant" />
                <button type="button" onClick={() => openCommentDialog("branch")} className="inline-flex h-6.5 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-xs text-subtext hover:bg-surface hover:text-text"><GitBranch size={12} className="shrink-0 text-accent-blue" /><span>分支追问</span></button>
              </>
            )}
            <span className="h-3.5 w-px shrink-0 bg-border-variant" />
            <button type="button" onClick={handleExtractSelection} className="inline-flex h-6.5 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-xs text-subtext hover:bg-surface hover:text-text"><ArrowDownToLine size={12} className="shrink-0" /><span>摘录</span></button>
          </div>
        </EscapeScope>,
        portalContainer ?? document.body,
      )}

      {commentDialog && createPortal(
        <CodexCommentDialog dialog={commentDialog} canBranch={Boolean(onStartSideBranch)} onClose={() => setCommentDialog(null)} onSendComment={handleSendInlineComment} onStageBatch={handleStageBatchFromDialog} onBranchFromComment={handleBranchFromDialog} />,
        portalContainer ?? document.body,
      )}

      {editable && (
        <EmbeddedFollowUpComposer
          sessionId={sessionId} session={effectiveSession} onEnsureSession={onEnsureSession} isBusy={isBusy}
          inputRef={composerRef} annotations={pendingAnnotations} quotedExcerpt={quotedExcerpt} onClearQuotedExcerpt={onClearQuotedExcerpt}
          composerPlaceholder={composerPlaceholder} composerDensity={composerDensity} externalDraftPatch={externalDraftPatch}
          onExternalDraftApplied={onExternalDraftApplied} onBuildTurnAnnotations={onBuildTurnAnnotations} onTurnSendError={onTurnSendError}
          onRemoveAnnotation={handleRemoveAnnotation} onClearAnnotations={handleClearAnnotations} onSent={handleComposerSent}
          onTurnStart={prepareTurn} onInterrupt={handleInterruptVoid}
        />
      )}
    </div>
  );
});

/** Exact Notion-matched solid toggle triangle sharing 17px geometry with `.bn-toggle-button > svg`. */
function ChatToggleTriangle({ expanded }: { expanded: boolean }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 -960 960 960"
      width={17}
      height={17}
      fill="currentColor"
      className={`size-[17px] shrink-0 motion-safe:transition-transform duration-150 ${expanded ? "rotate-90" : ""}`}
    >
      <path d="M320-200v-560l440 280-440 280Z" />
    </svg>
  );
}

/** Frameless native toggle header + single clean card border (zero double-box chrome). */
function ChatCapsuleShell({
  cardRef, sessionId, fullscreen, escapeEnabled, onCloseFullscreen, widthPx, dragWidthPx, dragHeightPx,
  sizeLabel, resizable, onResizeStart, onResetSize, chatTheme, header, subHeader, body, footer,
}: {
  cardRef: React.RefObject<HTMLDivElement | null>; sessionId: string; fullscreen: boolean; escapeEnabled: boolean;
  onCloseFullscreen: () => void; widthPx: number; dragWidthPx: number | null; dragHeightPx: number | null;
  sizeLabel: string; resizable: boolean;
  onResizeStart: (axis: "left" | "right" | "height", e: ReactPointerEvent<HTMLDivElement>) => void;
  onResetSize: () => void; chatTheme: ChatAppearance["chatTheme"];
  header: ReactNode; subHeader?: ReactNode; body?: ReactNode; footer?: ReactNode;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const effectiveWidthPx = dragWidthPx ?? widthPx;
  const containerBounds = useResizableContainerBounds(cardRef, !fullscreen && effectiveWidthPx > 0);
  const hasCardContent = Boolean(subHeader || body || footer);

  if (fullscreen) {
    return createPortal(
      <EscapeScope enabled={escapeEnabled} onEscape={onCloseFullscreen}>
        <div className="fixed inset-0 z-[80] flex bg-background/85 p-3 backdrop-blur-xs">
          <div
            ref={cardRef}
            data-chat-embed-session={sessionId || undefined}
            data-chat-theme={chatTheme}
            data-chat-fullscreen="true"
            contentEditable={false}
            className="group/capsule orx-chat-embed @container/chatembed relative flex h-full w-full min-w-0 flex-col overflow-hidden rounded-xl border border-border bg-background p-3.5 shadow-modal outline-none"
          >
            {header}
            <div className="mt-2 flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden border-t border-border-variant pt-2">
              {subHeader}
              {body}
              {footer}
            </div>
          </div>
        </div>
      </EscapeScope>,
      portalContainer ?? document.body,
    );
  }

  return (
    <div
      ref={cardRef}
      data-chat-embed-session={sessionId || undefined}
      data-chat-theme={chatTheme}
      contentEditable={false}
      style={centeredResizableWidthStyle(effectiveWidthPx, containerBounds)}
      className={`group/capsule orx-chat-embed @container/chatembed relative min-w-0 bg-transparent outline-none ${
        hasCardContent ? "my-1.5" : "my-0.5"
      } ${effectiveWidthPx > 0 ? "" : "w-full"}`}
    >
      {header}
      {hasCardContent && (
        <div
          data-chat-card-frame
          className="relative mt-1 flex min-w-0 flex-col rounded-xl border border-border-variant/85 bg-background/95 px-2.5 py-2 shadow-2xs"
        >
          {subHeader}
          {body}
          {footer}
        </div>
      )}
      {resizable && (
        <ResizableEdgeHandles
          variant="capsule"
          dragWidthPx={dragWidthPx}
          dragHeightPx={dragHeightPx}
          sizeLabel={sizeLabel}
          leftAriaLabel="左侧拖拽调节对话宽度"
          rightAriaLabel="拖拽调节对话宽度"
          bottomAriaLabel="拖拽调节对话高度"
          hoverVisibilityClass="opacity-0 group-hover/capsule:opacity-100"
          onResizeStart={onResizeStart}
          onResetSize={onResetSize}
        />
      )}
    </div>
  );
}

const NEW_CHAT_HEADER_BUTTON_PROMPT = [
  "请为 Noted 的 Chat 组件新增顶部按钮。",
  "按钮名称：[填写名称]。点击行为：[填写预期操作]。",
  "在 ui/src/notes/plugins/chat/NotesChatEmbed.tsx 的 headerActions 接入。复用 CapsuleIconButton（24×24 px）和 13 px Lucide 图标，用 Paraglide 提供可访问名称与提示，切换型按钮提供 aria-pressed。",
  "为按钮添加稳定的显示属性和兼容旧笔记的默认值，登记到 CHAT_HEADER_BUTTONS，让「更多」中的开关按 Chat 块保存。保留「更多」入口。",
  "用隔离笔记验证按钮点击、隐藏与恢复、刷新后记住设置，再运行 UI 类型检查。记录已验证和未验证项。",
].join("\n");

const CHAT_HEADER_BUTTONS = [
  ["showSideMapButton", "侧边对话导图"],
  ["showOpenBlockTabButton", "在独立标签页打开"],
  ["showFloatButton", "置为悬浮组件"],
  ["showFullscreenButton", "全屏展开"],
  ["showPinButton", "固定工具栏"],
] as const;

const CHAT_QUICK_COMMAND_PROMPTS = {
  summarize: "请用 3–5 条要点总结本对话的核心结论、关键数据与遗留问题。",
  todos: "请从本对话提炼一份按优先级排序的可执行待办清单，每项写明具体动作与验收标准。",
} as const;

const CHAT_EMBED_BLOCK_CONFIG = {
  type: "chatEmbed",
  propSchema: {
    sessionId: { default: "" }, projectId: { default: "" }, title: { default: "" }, customTitle: { default: "" },
    collapsed: { default: false }, sideMapOpen: { default: false },
    showSideMapButton: { default: true }, showOpenBlockTabButton: { default: true }, showFloatButton: { default: true },
    showFullscreenButton: { default: true }, showPinButton: { default: true },
    widthPx: { default: 0 }, heightPx: { default: 420 }, mainPanePct: { default: 0 }, mapPanePct: { default: 0 },
    assistantX: { default: 0.985 }, assistantY: { default: 0.78 }, assistantNotes: { default: "" }, assistantOutputs: { default: "" },
    assistantSessionId: { default: "" }, assistantWide: { default: false }, assistantQueue: { default: "" }, assistantAutoDispatch: { default: false },
    composerDensity: { default: "standard" as const, values: CHAT_COMPOSER_DENSITIES },
    chatTheme: { default: "inherit" as const, values: CHAT_THEMES },
    heightMode: { default: "normal" as const, values: ["compact", "normal", "tall"] as const },
  },
  content: "none",
} as const;

export type ChatEmbedBlockRenderProps = ReactCustomBlockRenderProps<typeof CHAT_EMBED_BLOCK_CONFIG>;

export interface ChatEmbedBlockViewProps {
  block: {
    id: string;
    type: "chatEmbed";
    props: ChatEmbedBlockRenderProps["block"]["props"];
  };
  editor: {
    readonly isEditable: boolean;
    getBlock: (id: string) => { id: string; type: string; props?: Record<string, unknown> } | undefined;
    updateBlock: (
      block: { id: string },
      patch: { props?: Record<string, unknown> },
    ) => void;
    insertBlocks: (
      blocks: readonly Record<string, unknown>[],
      referenceBlock: { id: string },
      placement?: "before" | "after",
    ) => void;
    removeBlocks: (blocks: readonly { id: string }[]) => void;
    tryParseMarkdownToBlocks: (markdown: string) => unknown[];
  };
}

export function ChatEmbedBlockView(props: ChatEmbedBlockViewProps) {
  const workspace = useWorkspace();
  const queryClient = useQueryClient();
  const host = useContext(NotesHostContext);
  const blockMenuActions = useContext(BlockMenuActionsContext);

  const appearance = resolveChatAppearance(props.block.props);
  const sessionId = props.block.props.sessionId.trim();
  const assistantSessionId = props.block.props.assistantSessionId.trim();
  const storedProjectId = props.block.props.projectId.trim();
  const storedTitle = props.block.props.title.trim();
  const customTitle = props.block.props.customTitle.trim();
  const { heightMode } = props.block.props;
  const storedHeightPx = props.block.props.heightPx > 0 ? props.block.props.heightPx : LEGACY_HEIGHT_PX[heightMode];
  const storedWidthPx = props.block.props.widthPx;
  const editable = props.editor.isEditable;

  const [localCollapsed, setLocalCollapsed] = useState(props.block.props.collapsed);
  const [localSideMapOpen, setLocalSideMapOpen] = useState(props.block.props.sideMapOpen);
  const [selectedSideId, setSelectedSideId] = useState<string | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [fullscreenTransitionSeq, setFullscreenTransitionSeq] = useState(0);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement>(null);
  const moreMenuId = useId();
  const [iterateOpen, setIterateOpen] = useState(false);
  const [iteratePrompt, setIteratePrompt] = useState("");
  const [sendingIterate, setSendingIterate] = useState(false);
  const [assistantOpen, setAssistantOpen] = useState(false);
  const [assistantTab, setAssistantTab] = useState<"scratchpad" | "outputs">("scratchpad");
  const [runningQuickCmd, setRunningQuickCmd] = useState(false);
  const [mainDraftPatch, setMainDraftPatch] = useState<DraftPatch | null>(null);
  const draftPatchSeqRef = useRef(0);
  const assistantRef = useRef<HTMLDivElement>(null);
  const assistantTriggerRef = useRef<HTMLButtonElement>(null);
  const assistantPanelId = useId();
  const [pinActions, togglePinActions] = useLocalPinActions();
  const [picking, setPicking] = useState(!sessionId);
  const [searchText, setSearchText] = useState("");
  const [creating, setCreating] = useState(false);
  const [creatingBranch, setCreatingBranch] = useState(false);
  const [branchStatusText, setBranchStatusText] = useState<string | null>(null);
  const [liveTitleOverride, setLiveTitleOverride] = useState<string | null>(null);
  const [dragWidthPx, setDragWidthPx] = useState<number | null>(null);
  const [dragHeightPx, setDragHeightPx] = useState<number | null>(null);
  const [paneMeta, setPaneMeta] = useState<EmbeddedPaneMeta>(EMPTY_PANE_META);
  const [renamingTitle, setRenamingTitle] = useState(false);
  const [paneAreaWidth, setPaneAreaWidth] = useState(0);
  const [paneDragLayout, setPaneDragLayout] = useState<{ main: number; map: number } | null>(null);
  const [mainBusySignal, setMainBusySignal] = useState<{ id: string; busy: boolean } | null>(null);

  const latestMainAssistantMdRef = useRef<string | null>(null);
  const mainVisibleCountRef = useRef(8);
  const mainScrollAnchorRef = useRef<ChatScrollAnchor | null>(null);
  const mainScrollControllerRef = useRef<EmbeddedChatScrollController | null>(null);
  const sideScrollAnchorRef = useRef<ChatScrollAnchor | null>(null);
  const sideScrollControllerRef = useRef<EmbeddedChatScrollController | null>(null);
  const unmountedRef = useRef(false);
  const branchAbortRef = useRef<AbortController | null>(null);
  const creatingBranchRef = useRef(false);
  const mainBusyRevisionRef = useRef(0);
  const embedCardRef = useRef<HTMLDivElement>(null);
  const titleClickTimerRef = useRef<number | null>(null);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const paneObserverRef = useRef<ResizeObserver | null>(null);
  const paneDragRef = useRef<{ divider: "main" | "map"; pointerId: number; startX: number; base: { main: number; map: number } } | null>(null);
  const panePendingRef = useRef<{ main: number; map: number } | null>(null);

  // Persistent scratchpad (`assistantNotes`) with immediate flush on visibilitychange, pagehide & unmount.
  const [assistantNotes, setAssistantNotes] = useState(props.block.props.assistantNotes || "");
  const assistantNotesRef = useRef(assistantNotes);
  assistantNotesRef.current = assistantNotes;
  const lastSavedNotesRef = useRef(props.block.props.assistantNotes || "");
  const notesTimerRef = useRef<number | null>(null);
  const flushAssistantNotes = useCallback((value?: string) => {
    if (!editable) return;
    const next = value ?? assistantNotesRef.current;
    if (next === lastSavedNotesRef.current) return;
    const liveBlock = props.editor.getBlock(props.block.id);
    if (liveBlock?.type !== "chatEmbed") return;
    lastSavedNotesRef.current = next;
    props.editor.updateBlock(liveBlock, { props: { assistantNotes: next } });
  }, [editable, props.block.id, props.editor]);
  const flushNotesRef = useRef(flushAssistantNotes);
  flushNotesRef.current = flushAssistantNotes;
  const updateAssistantNotes = useCallback((value: string) => {
    setAssistantNotes(value);
    assistantNotesRef.current = value;
    if (notesTimerRef.current !== null) window.clearTimeout(notesTimerRef.current);
    notesTimerRef.current = window.setTimeout(() => { notesTimerRef.current = null; flushNotesRef.current(value); }, 450);
  }, []);
  useEffect(() => {
    const next = props.block.props.assistantNotes || "";
    if (next === lastSavedNotesRef.current || notesTimerRef.current !== null) return;
    lastSavedNotesRef.current = next; assistantNotesRef.current = next; setAssistantNotes(next);
  }, [props.block.props.assistantNotes]);
  useEffect(() => {
    const flushNow = () => {
      if (notesTimerRef.current !== null) { window.clearTimeout(notesTimerRef.current); notesTimerRef.current = null; }
      flushNotesRef.current();
    };
    const onVis = () => { if (document.visibilityState === "hidden") flushNow(); };
    if (typeof window !== "undefined") window.addEventListener("pagehide", flushNow);
    if (typeof document !== "undefined") document.addEventListener("visibilitychange", onVis);
    return () => {
      if (typeof window !== "undefined") window.removeEventListener("pagehide", flushNow);
      if (typeof document !== "undefined") document.removeEventListener("visibilitychange", onVis);
      flushNow();
    };
  }, []);

  // Saved outputs (`assistantOutputs`): reverse-chronological, up to 20 items, persisted on the chat block.
  const [assistantOutputsRaw, setAssistantOutputsRaw] = useState(props.block.props.assistantOutputs || "");
  useEffect(() => {
    setAssistantOutputsRaw(props.block.props.assistantOutputs || "");
  }, [props.block.props.assistantOutputs]);
  const assistantOutputs = useMemo(
    () => parseChatAssistantOutputs(assistantOutputsRaw),
    [assistantOutputsRaw],
  );
  const saveAssistantOutputText = useCallback((text: string) => {
    if (!editable) return;
    const clean = text.trim();
    if (!clean) {
      showAlert("还没有可收藏的回复", "info");
      return;
    }
    const liveBlock = props.editor.getBlock(props.block.id);
    const currentRaw =
      liveBlock?.type === "chatEmbed" && typeof liveBlock.props?.assistantOutputs === "string"
        ? liveBlock.props.assistantOutputs
        : assistantOutputsRaw;
    const next = appendChatAssistantOutput(currentRaw, clean);
    if (next === currentRaw) {
      showAlert("这条回复已经收藏过了", "info");
      return;
    }
    setAssistantOutputsRaw(next);
    if (liveBlock?.type === "chatEmbed") props.editor.updateBlock(liveBlock, { props: { assistantOutputs: next } });
    else props.editor.updateBlock(props.block, { props: { assistantOutputs: next } });
    showAlert("已收藏到组件输出", "success");
  }, [assistantOutputsRaw, editable, props.block, props.editor]);

  const saveLatestAssistantOutput = useCallback(() => {
    const latest = (latestMainAssistantMdRef.current ?? paneMeta.latestAssistantMd)?.trim() ?? "";
    saveAssistantOutputText(latest);
  }, [paneMeta.latestAssistantMd, saveAssistantOutputText]);

  const deleteAssistantOutput = useCallback((id: string) => {
    if (!editable) return;
    const liveBlock = props.editor.getBlock(props.block.id);
    const currentRaw =
      liveBlock?.type === "chatEmbed" && typeof liveBlock.props?.assistantOutputs === "string"
        ? liveBlock.props.assistantOutputs
        : assistantOutputsRaw;
    const next = removeChatAssistantOutput(currentRaw, id);
    setAssistantOutputsRaw(next);
    if (liveBlock?.type === "chatEmbed") props.editor.updateBlock(liveBlock, { props: { assistantOutputs: next } });
    else props.editor.updateBlock(props.block, { props: { assistantOutputs: next } });
  }, [assistantOutputsRaw, editable, props.block, props.editor]);

  const appendLatestToScratchpad = useCallback(() => {
    if (!editable) return;
    const latest = (latestMainAssistantMdRef.current ?? paneMeta.latestAssistantMd)?.trim();
    if (!latest) {
      showAlert("还没有可存入的回复", "info");
      return;
    }
    const stamp = new Date().toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
    const prefix = assistantNotesRef.current.trim() ? "\n\n" : "";
    const next = `${assistantNotesRef.current.trimEnd()}${prefix}[${stamp}]\n${latest}`;
    updateAssistantNotes(next);
    flushAssistantNotes(next);
    showAlert("已存入组件速记", "success");
  }, [editable, flushAssistantNotes, paneMeta.latestAssistantMd, updateAssistantNotes]);

  useEffect(() => () => {
    unmountedRef.current = true; branchAbortRef.current?.abort(); branchAbortRef.current = null;
    if (titleClickTimerRef.current !== null) window.clearTimeout(titleClickTimerRef.current);
  }, []);

  useEffect(() => {
    if (!moreMenuOpen || !moreMenuRef.current) return undefined;
    const menu = moreMenuRef.current;
    const owner = menu.ownerDocument;
    const onDown = (ev: PointerEvent) => { if (ev.target instanceof Node && !menu.contains(ev.target)) setMoreMenuOpen(false); };
    owner.addEventListener("pointerdown", onDown, true);
    return () => owner.removeEventListener("pointerdown", onDown, true);
  }, [moreMenuOpen]);

  useEffect(() => {
    if (!assistantOpen || !assistantRef.current) return undefined;
    const hostEl = assistantRef.current;
    const owner = hostEl.ownerDocument;
    const onDown = (ev: PointerEvent) => { if (ev.target instanceof Node && !hostEl.contains(ev.target)) setAssistantOpen(false); };
    owner.addEventListener("pointerdown", onDown, true);
    return () => owner.removeEventListener("pointerdown", onDown, true);
  }, [assistantOpen]);

  const closeAssistant = useCallback(() => {
    setAssistantOpen(false);
    assistantTriggerRef.current?.focus({ preventScroll: true });
  }, []);

  const observePaneArea = useCallback((el: HTMLDivElement | null) => {
    paneObserverRef.current?.disconnect(); paneObserverRef.current = null;
    if (!el || typeof ResizeObserver === "undefined") return;
    const measure = () => setPaneAreaWidth(el.getBoundingClientRect().width);
    measure();
    const ro = new ResizeObserver(measure); ro.observe(el); paneObserverRef.current = ro;
  }, []);

  const pickerOpen = picking || !sessionId;
  const isExpanded = !localCollapsed && Boolean(sessionId) && !pickerOpen;
  const effectiveHeightPx = Math.min(MAX_EMBED_HEIGHT, Math.max(MIN_EMBED_HEIGHT, dragHeightPx ?? storedHeightPx));
  const effectiveWidthPx = dragWidthPx ?? storedWidthPx;

  const allSessionsQuery = useQuery({ ...workspace.queries.listAllChatSessionsQuery(), enabled: pickerOpen || Boolean(sessionId && !storedTitle), staleTime: 20_000 });
  const projectsQuery = useQuery({ ...workspace.queries.listProjectsQuery(), enabled: pickerOpen || Boolean(sessionId), staleTime: 60_000 });
  const harnessesQuery = useQuery({ ...workspace.queries.getHarnessesQuery(), enabled: pickerOpen, staleTime: 30_000 });

  const projectNameById = useMemo(() => new Map((projectsQuery.data ?? []).map((p) => [p.id, p.name || "No project"])), [projectsQuery.data]);
  const liveSessionFromAll = useMemo(() => (sessionId ? (allSessionsQuery.data ?? []).find((s) => s.id === sessionId) : undefined), [allSessionsQuery.data, sessionId]);
  const currentHostSession = useMemo(() => (host.currentSessionId ? (allSessionsQuery.data ?? []).find((s) => s.id === host.currentSessionId) : undefined), [allSessionsQuery.data, host.currentSessionId]);
  const effectiveProjectId = liveSessionFromAll?.projectId || storedProjectId || host.currentProjectId || "";
  const projectSessionsQuery = useQuery({ ...workspace.queries.listChatSessionsQuery(effectiveProjectId), enabled: Boolean(sessionId && effectiveProjectId), staleTime: 20_000 });
  const liveSession = useMemo(() => (projectSessionsQuery.data ?? []).find((s) => s.id === sessionId) ?? liveSessionFromAll, [liveSessionFromAll, projectSessionsQuery.data, sessionId]);

  const [branchParentOverrides, setBranchParentOverrides] = useState<Record<string, string>>(() =>
    sessionId && typeof window !== "undefined" ? parseStringRecord(window.localStorage.getItem(`orx:chat-branch-parents:${sessionId}`)) : {},
  );
  useEffect(() => {
    setBranchParentOverrides(sessionId && typeof window !== "undefined" ? parseStringRecord(window.localStorage.getItem(`orx:chat-branch-parents:${sessionId}`)) : {});
  }, [sessionId]);
  const handleReparentBranch = useCallback((sourceId: string, targetParentId: string) => {
    if (!sessionId || !sourceId || !targetParentId || sourceId === targetParentId) return;
    setBranchParentOverrides((prev) => {
      const next = { ...prev, [sourceId]: targetParentId };
      try { window.localStorage.setItem(`orx:chat-branch-parents:${sessionId}`, JSON.stringify(next)); } catch { /* ignore */ }
      return next;
    });
  }, [sessionId]);

  const prevSideTreeRootsRef = useRef<SideChatTreeNode<ChatSession>[] | null>(null);
  const sideTree = useMemo(() => {
    const built = buildSideChatTree(
      filterOutAssistantSessions(projectSessionsQuery.data ?? [], assistantSessionId)
        .filter((r) => !r.title?.startsWith(COPILOT_PREFIX))
        .map((r) => (branchParentOverrides[r.id] ? { ...r, sideParentSessionId: branchParentOverrides[r.id] } : r)),
      sessionId,
    );
    const shared = shareSideChatTree(prevSideTreeRootsRef.current, built.roots);
    prevSideTreeRootsRef.current = shared;
    return { roots: shared, totalCount: built.totalCount };
  }, [assistantSessionId, branchParentOverrides, projectSessionsQuery.data, sessionId]);

  const selectedSideSession = useMemo(
    () => (selectedSideId ? (projectSessionsQuery.data ?? []).find((s) => s.id === selectedSideId) ?? (allSessionsQuery.data ?? []).find((s) => s.id === selectedSideId) : undefined),
    [allSessionsQuery.data, projectSessionsQuery.data, selectedSideId],
  );
  const visibleSideSessionId = localSideMapOpen && selectedSideSession ? selectedSideSession.id : "";
  const visibleSideProjectId = selectedSideSession?.projectId || effectiveProjectId;
  const visibleSideTitle = selectedSideSession?.title?.trim() || "分支对话";
  const { currentNoteId, publishEmbeddedBranch } = host;
  useEffect(() => {
    if (!currentNoteId || !visibleSideSessionId || !publishEmbeddedBranch) return undefined;
    return publishEmbeddedBranch(currentNoteId, { sessionId: visibleSideSessionId, projectId: visibleSideProjectId, title: visibleSideTitle });
  }, [currentNoteId, publishEmbeddedBranch, visibleSideProjectId, visibleSideSessionId, visibleSideTitle]);

  useEffect(() => {
    if (!sessionId) return undefined;
    setLiveTitleOverride(null);
    return subscribeChatEvents(workspace.events, (event) => {
      if (event.type === "reconnected") { mainBusyRevisionRef.current += 1; setMainBusySignal(null); }
      else if (event.type === "busy" && event.sessionId === sessionId) { mainBusyRevisionRef.current += 1; setMainBusySignal({ id: sessionId, busy: event.busy }); }
      else if (event.type === "session" && event.session.id === sessionId) {
        mainBusyRevisionRef.current += 1; setMainBusySignal({ id: sessionId, busy: event.session.busy });
        if (event.session.title?.trim()) setLiveTitleOverride(event.session.title.trim());
      }
    });
  }, [sessionId, workspace.events]);

  useEffect(() => {
    if (!editable || !sessionId || !liveSession) return;
    const nextTitle = liveSession.title?.trim() || "";
    const nextPid = liveSession.projectId || "";
    if ((nextTitle && nextTitle !== storedTitle) || (nextPid && nextPid !== storedProjectId)) {
      props.editor.updateBlock(props.block, { props: { title: nextTitle || storedTitle, projectId: nextPid || storedProjectId } });
    }
  }, [editable, liveSession, props.block, props.editor, sessionId, storedProjectId, storedTitle]);

  const underlyingTitle = liveTitleOverride || liveSession?.title?.trim() || storedTitle || (sessionId ? `对话 ${sessionId.slice(0, 12)}` : "嵌入 OpenResearch 对话");
  const displayTitle = customTitle || underlyingTitle;
  const mainSessionBusy = mainBusySignal?.id === sessionId ? mainBusySignal.busy : Boolean(liveSession?.busy);
  const isBusy = paneMeta.busy || mainSessionBusy;

  const storedPaneLayout = useMemo(() => normalizeChatPaneLayout(props.block.props.mainPanePct, props.block.props.mapPanePct), [props.block.props.mainPanePct, props.block.props.mapPanePct]);
  const activePaneLayout = paneDragLayout ?? storedPaneLayout;
  const paneHasMap = localSideMapOpen;
  const paneHasSide = localSideMapOpen && Boolean(selectedSideSession);
  const branchLayoutMode = resolveChatBranchLayoutMode(paneAreaWidth, paneHasMap);
  const isNarrowDrawer = branchLayoutMode === "drawer";
  const paneDragEnabled = branchLayoutMode === "split" && paneAreaWidth >= NARROW_BRANCH_DRAWER_BREAKPOINT;
  const paneWidths = useMemo(() => (paneDragEnabled ? resolveChatPaneWidths(activePaneLayout, paneAreaWidth, paneHasMap, paneHasSide) : null), [activePaneLayout, paneAreaWidth, paneDragEnabled, paneHasMap, paneHasSide]);
  const mindMapCompact = isNarrowDrawer || (paneWidths !== null && paneWidths.mapPx < 360);

  const persistPaneLayout = useCallback((next: { main: number; map: number }) => {
    setPaneDragLayout(null);
    if (!editable) return;
    const liveBlock = props.editor.getBlock(props.block.id);
    if (liveBlock?.type !== "chatEmbed") return;
    props.editor.updateBlock(liveBlock, { props: { mainPanePct: Number(next.main.toFixed(4)), mapPanePct: Number(next.map.toFixed(4)) } });
  }, [editable, props.block.id, props.editor]);

  const computePaneNext = useCallback((divider: "main" | "map", dx: number, base: { main: number; map: number }) => {
    const total = Math.max(1, paneAreaWidth);
    const basePx = resolveChatPaneWidths(base, total, paneHasMap, paneHasSide);
    const { minMainPx, minMapPx, minSidePx } = CHAT_PANE_LIMITS;
    const avail = Math.max(0, total - basePx.handlesPx);
    if (divider === "main") return { main: Math.min(Math.max(basePx.mainPx + dx, minMainPx), avail - minMapPx - (paneHasSide ? minSidePx : 0)) / total, map: base.map };
    return { main: base.main, map: Math.min(Math.max(basePx.mapPx + dx, minMapPx), avail - basePx.mainPx - minSidePx) / total };
  }, [paneAreaWidth, paneHasMap, paneHasSide]);

  const beginPaneResize = (divider: "main" | "map") => (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!paneDragEnabled || !e.isPrimary || e.button !== 0) return;
    e.preventDefault();
    try { e.currentTarget.setPointerCapture(e.pointerId); } catch { /* ignore */ }
    paneDragRef.current = { divider, pointerId: e.pointerId, startX: e.clientX, base: activePaneLayout };
    panePendingRef.current = activePaneLayout;
  };
  const movePaneResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    const drag = paneDragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    const next = computePaneNext(drag.divider, e.clientX - drag.startX, drag.base);
    panePendingRef.current = next; setPaneDragLayout(next);
  };
  const endPaneResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    const drag = paneDragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    paneDragRef.current = null;
    try { if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId); } catch { /* ignore */ }
    const finalLayout = panePendingRef.current; panePendingRef.current = null;
    if (e.type === "pointercancel" || !finalLayout) setPaneDragLayout(null); else persistPaneLayout(finalLayout);
  };
  const nudgePaneResize = (divider: "main" | "map") => (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault(); persistPaneLayout(computePaneNext(divider, e.key === "ArrowRight" ? 24 : -24, activePaneLayout));
  };

  // Capture reading anchors right before entering or exiting fullscreen so scroll never jumps.
  const captureReadingAnchors = useCallback(() => {
    if (mainScrollControllerRef.current) {
      mainScrollAnchorRef.current = mainScrollControllerRef.current.captureAnchor();
    }
    if (sideScrollControllerRef.current) {
      sideScrollAnchorRef.current = sideScrollControllerRef.current.captureAnchor();
    }
  }, []);

  const handleToggleFullscreen = useCallback(() => {
    captureReadingAnchors();
    if (!fullscreen && localCollapsed) {
      setLocalCollapsed(false);
      setPicking(false);
    }
    setFullscreenTransitionSeq((seq) => seq + 1);
    setFullscreen((v) => !v);
  }, [captureReadingAnchors, fullscreen, localCollapsed]);

  const handleCloseFullscreen = useCallback(() => {
    if (!fullscreen) return;
    captureReadingAnchors();
    setFullscreenTransitionSeq((seq) => seq + 1);
    setFullscreen(false);
  }, [captureReadingAnchors, fullscreen]);

  const handleMainVisibleCountChange = useCallback((count: number) => {
    mainVisibleCountRef.current = count;
  }, []);

  const buildChatIterateInstruction = useCallback((prompt: string) =>
    ["请持续修改 OpenResearch Notes 的内嵌 Chat 组件（ui/src/notes/plugins/chat/NotesChatEmbed.tsx）：", prompt.trim() || "请优化该内嵌 Chat 组件的交互与细节体验。"].join("\n"), []);
  const handleSendIterateToAi = useCallback(async () => {
    const text = buildChatIterateInstruction(iteratePrompt);
    if (host.currentSessionId) {
      setSendingIterate(true);
      try {
        await workspace.api.sendChatMessage(host.currentSessionId, text, `ct_${crypto.randomUUID()}`, {});
        void workspace.queries.refreshChatMessages(host.currentSessionId).catch(() => {});
        showAlert("已发给当前对话执行持续修改", "success"); setIteratePrompt(""); setIterateOpen(false);
      } catch (err) { showAlert(err instanceof Error ? err.message : String(err), "error"); }
      finally { setSendingIterate(false); }
    } else if (await copyToClipboard(text, "已复制持续修改指令")) setIterateOpen(false);
  }, [buildChatIterateInstruction, host.currentSessionId, iteratePrompt, workspace.api, workspace.queries]);

  const toggleCollapsed = useCallback(() => {
    if (!sessionId) { setPicking((v) => !v); return; }
    const next = !localCollapsed;
    setLocalCollapsed(next);
    if (!next) setPicking(false);
    if (editable) props.editor.updateBlock(props.block, { props: { collapsed: next } });
  }, [editable, localCollapsed, props.block, props.editor, sessionId]);

  const toggleSideMap = useCallback(() => {
    const next = !localSideMapOpen;
    setLocalSideMapOpen(next);
    if (next && localCollapsed) { setLocalCollapsed(false); setPicking(false); }
    if (editable) props.editor.updateBlock(props.block, { props: { sideMapOpen: next, ...(next && localCollapsed ? { collapsed: false } : {}) } });
  }, [editable, localCollapsed, localSideMapOpen, props.block, props.editor]);

  const commitRenameTitle = useCallback((draftVal: string) => {
    setRenamingTitle(false);
    if (!editable) return;
    const nextCustom = draftVal.trim() === underlyingTitle ? "" : draftVal.trim();
    if (nextCustom !== customTitle) props.editor.updateBlock(props.block, { props: { customTitle: nextCustom } });
  }, [customTitle, editable, props.block, props.editor, underlyingTitle]);

  const bindSession = useCallback((target: { sessionId: string; projectId?: string | null; title?: string | null }) => {
    if (target.sessionId === assistantSessionId) { showAlert("独立副驾不能绑定为主对话", "info"); return; }
    mainVisibleCountRef.current = 8;
    mainScrollAnchorRef.current = null;
    setLocalCollapsed(false); setPicking(false); setSearchText(""); setSelectedSideId(null);
    props.editor.updateBlock(props.block, { props: { sessionId: target.sessionId, projectId: target.projectId ?? "", title: target.title?.trim() || "", customTitle: "", collapsed: false } });
  }, [assistantSessionId, props.block, props.editor]);

  const handleCreateNewChat = useCallback(async () => {
    const targetProjectId = host.currentProjectId || projectsQuery.data?.[0]?.id;
    if (!targetProjectId) { showAlert("请先在 OpenResearch 中选择一个项目", "info"); return; }
    const harnesses = harnessesQuery.data ?? [];
    const chosen = (host.preferredHarness ? harnesses.find((h) => h.id === host.preferredHarness && h.agentReady) : undefined) ?? harnesses.find((h) => h.agentReady) ?? harnesses.find((h) => h.installed) ?? harnesses.at(0);
    const harnessId: HarnessId = chosen?.id ?? host.preferredHarness ?? "codex";
    setCreating(true);
    try {
      const created = await createChatSession(workspace, targetProjectId, harnessId, { model: host.preferredModel ?? undefined });
      bindSession({ sessionId: created.id, projectId: created.projectId, title: created.title || "新建 OpenResearch 对话" });
      window.requestAnimationFrame(() => composerRef.current?.focus());
    } catch (err) { showAlert(err instanceof Error ? err.message : String(err), "error"); }
    finally { setCreating(false); }
  }, [bindSession, harnessesQuery.data, host.currentProjectId, host.preferredHarness, host.preferredModel, projectsQuery.data, workspace]);

  const handleStartSideBranch = useCallback(async (parentSid: string, excerpt?: string, question?: string) => {
    if (!parentSid || creatingBranchRef.current) return false;
    creatingBranchRef.current = true; setCreatingBranch(true);
    branchAbortRef.current?.abort();
    const controller = new AbortController(); branchAbortRef.current = controller;
    const isAborted = () => unmountedRef.current || controller.signal.aborted;
    const parentRow = parentSid === sessionId ? liveSession : (projectSessionsQuery.data ?? []).find((s) => s.id === parentSid) ?? (allSessionsQuery.data ?? []).find((s) => s.id === parentSid);
    const parentIsBusy = parentSid === sessionId ? isBusy : Boolean(parentRow?.busy);
    try {
      const { session: created, stoppedParent, reparentedUnder } = await stopAndForkSideChat({
        parentSessionId: parentSid, rootSessionId: sessionId || undefined, isInitiallyBusy: parentIsBusy,
        interruptChat: (sid) => interruptChat(workspace, sid), getChatSession: (sid) => getChatSession(workspace, sid),
        subscribeChatEvents: (l) => subscribeChatEvents(workspace.events, l), openSideChat: (sid) => openSideChat(workspace, sid),
        onStatusChange: (st) => { if (!isAborted()) setBranchStatusText(st); },
        onSlowStop: () => { if (!isAborted()) showAlert("当前对话停止较慢（>5s），正在等待本轮收尾后自动创建分支…", "info"); },
        signal: controller.signal,
      });
      if (isAborted()) return false;
      if (stoppedParent) {
        if (parentSid === sessionId) { mainBusyRevisionRef.current += 1; setMainBusySignal({ id: sessionId, busy: false }); }
        void workspace.queries.refreshChatMessages(parentSid).catch(() => {});
      }
      if (reparentedUnder) handleReparentBranch(created.id, reparentedUnder);
      if (effectiveProjectId) void queryClient.invalidateQueries({ queryKey: workspace.queries.listChatSessionsQuery(effectiveProjectId).queryKey });
      setLocalSideMapOpen(true); setSelectedSideId(created.id);
      if (editable && !localSideMapOpen) {
        const liveBlock = props.editor.getBlock(props.block.id);
        if (liveBlock?.type === "chatEmbed") props.editor.updateBlock(liveBlock, { props: { sideMapOpen: true } });
      }
      let parentCtx: string | undefined;
      if (reparentedUnder) {
        const cached = queryClient.getQueryData(workspace.queries.getChatMessagesQuery(reparentedUnder).queryKey);
        const latest = extractLatestAssistantMarkdown(activePath(cached?.messages ?? [], cached?.activeLeafId ?? null));
        if (latest) parentCtx = `[上级分支上下文 · ${parentRow?.title?.trim() || `分支 ${reparentedUnder.slice(0, 8)}`}]\n${latest.slice(0, 1600)}`;
      }
      if (excerpt || question?.trim() || parentCtx) {
        const wireList: Array<{ text: string }> = [];
        if (parentCtx) wireList.push({ text: parentCtx });
        if (excerpt) wireList.push({ text: excerpt });
        await workspace.api.sendChatMessage(created.id, question?.trim() || (excerpt ? m.chat_asked_about_selection() : "请基于上级分支的结论继续推进。"), `ct_${crypto.randomUUID()}`, {}, undefined, wireList.length > 0 ? wireList : undefined);
        void workspace.queries.refreshChatMessages(created.id).catch(() => {});
      }
      return true;
    } catch (err) {
      if (!(err instanceof Error && err.name === "AbortError")) showAlert(err instanceof Error ? err.message : String(err), "error");
      return false;
    } finally {
      creatingBranchRef.current = false;
      if (!unmountedRef.current) { setCreatingBranch(false); setBranchStatusText(null); }
    }
  }, [allSessionsQuery.data, editable, effectiveProjectId, handleReparentBranch, isBusy, liveSession, localSideMapOpen, projectSessionsQuery.data, props.block.id, props.editor, queryClient, sessionId, workspace]);

  const handleExtractMarkdown = useCallback(async (markdown: string) => {
    if (!editable || !markdown.trim()) return;
    try {
      const parsed = await Promise.resolve(props.editor.tryParseMarkdownToBlocks(markdown));
      if (parsed.length === 0) return;
      props.editor.insertBlocks(parsed.filter((item): item is Record<string, unknown> => typeof item === "object" && item !== null), props.block, "after");
      showAlert("已摘录到下方笔记正文", "success");
    } catch (err) { showAlert(err instanceof Error ? err.message : String(err), "error"); }
  }, [editable, props.block, props.editor]);

  const handleQuickPromptCommand = useCallback(async (kind: keyof typeof CHAT_QUICK_COMMAND_PROMPTS, label: string) => {
    if (!sessionId || runningQuickCmd) return;
    const prompt = CHAT_QUICK_COMMAND_PROMPTS[kind];
    if (isBusy) {
      draftPatchSeqRef.current += 1;
      setMainDraftPatch({ seq: draftPatchSeqRef.current, text: prompt, mode: "replace" });
      setAssistantOpen(false);
      showAlert(`当前对话运行中，已将「${label}」填入输入框`, "info");
      return;
    }
    setRunningQuickCmd(true);
    try {
      const sent = await workspace.api.sendChatMessage(sessionId, prompt, `ct_${crypto.randomUUID()}`, {});
      if (!sent.ok) throw new Error("未能发送快捷指令");
      void workspace.queries.refreshChatMessages(sessionId).catch(() => {});
      setAssistantOpen(false);
      showAlert(`已发送「${label}」`, "success");
    } catch (err) {
      showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setRunningQuickCmd(false);
    }
  }, [isBusy, runningQuickCmd, sessionId, workspace.api, workspace.queries]);

  const handleExtractLatestConclusion = useCallback(async () => {
    const latest = (latestMainAssistantMdRef.current ?? paneMeta.latestAssistantMd)?.trim();
    if (!latest) {
      showAlert("还没有可摘录的最新结论", "info");
      return;
    }
    await handleExtractMarkdown(latest);
    setAssistantOpen(false);
  }, [handleExtractMarkdown, paneMeta.latestAssistantMd]);

  const handleOpenMindMapBranchFromAssistant = useCallback(() => {
    setAssistantOpen(false);
    if (!localSideMapOpen) {
      setLocalSideMapOpen(true);
      if (editable) {
        const liveBlock = props.editor.getBlock(props.block.id);
        if (liveBlock?.type === "chatEmbed") props.editor.updateBlock(liveBlock, { props: { sideMapOpen: true } });
      }
    }
    if (editable && sessionId && !creatingBranchRef.current) {
      void handleStartSideBranch(sessionId);
    }
  }, [editable, handleStartSideBranch, localSideMapOpen, props.block.id, props.editor, sessionId]);

  const handleExtractMarkdownVoid = useCallback((md: string) => { void handleExtractMarkdown(md); }, [handleExtractMarkdown]);
  const handleOpenSessionInMain = useCallback((sid: string) => host.onOpenSession?.(sid, effectiveProjectId), [effectiveProjectId, host]);
  const handleOpenMainInMainPane = useCallback(() => handleOpenSessionInMain(sessionId), [handleOpenSessionInMain, sessionId]);
  const handleRebind = useCallback(() => setPicking(true), []);
  const handleMindMapCreateBranch = useCallback(async (parentSid: string, excerpt?: string, q?: string) => { await handleStartSideBranch(parentSid, excerpt, q); }, [handleStartSideBranch]);
  const selectedSideSessionId = selectedSideSession?.id ?? "";
  const handleOpenSideInMainPane = useCallback(() => { if (selectedSideSessionId) handleOpenSessionInMain(selectedSideSessionId); }, [handleOpenSessionInMain, selectedSideSessionId]);
  const handleRemoveBlock = useCallback(() => props.editor.removeBlocks([props.block]), [props.block, props.editor]);

  const handleResizeStart = useCallback((axis: "left" | "right" | "height", event: ReactPointerEvent<HTMLDivElement>) => {
    if (!editable || fullscreen) return;
    startSymmetricalResize({
      event, boxEl: embedCardRef.current, axis, initialHeight: effectiveHeightPx,
      minWidth: MIN_EMBED_WIDTH, minHeight: MIN_EMBED_HEIGHT, maxHeight: MAX_EMBED_HEIGHT,
      onWidthPreview: (w) => setDragWidthPx(w),
      onHeightPreview: (h) => setDragHeightPx(h),
      onCommit: ({ widthPx, heightPx, maxWidthPx }) => {
        setDragWidthPx(null); setDragHeightPx(null);
        const patch: Partial<{ widthPx: number; heightPx: number }> = {};
        if (widthPx !== undefined) patch.widthPx = Math.abs(widthPx - maxWidthPx) < 10 ? 0 : widthPx;
        if (heightPx !== undefined) patch.heightPx = heightPx;
        if (Object.keys(patch).length > 0) props.editor.updateBlock(props.block, { props: patch });
      },
    });
  }, [editable, effectiveHeightPx, fullscreen, props.block, props.editor]);

  const handleResetSize = useCallback(() => {
    if (!editable) return;
    props.editor.updateBlock(props.block, { props: { widthPx: 0, heightPx: 420, heightMode: "normal" } });
  }, [editable, props.block, props.editor]);

  const parsedUrlRef = useMemo(() => extractOpenResearchChatRef(searchText), [searchText]);
  const filteredSessions = useMemo(() => {
    const all = filterOutAssistantSessions(allSessionsQuery.data ?? [], assistantSessionId).filter((s) => !s.archived && !s.sideParentSessionId && !s.title?.startsWith(COPILOT_PREFIX));
    const q = searchText.trim().toLowerCase();
    return (q ? all.filter((s) => `${s.title || ""} ${projectNameById.get(s.projectId) || ""} ${s.id}`.toLowerCase().includes(q)) : all).slice(0, q ? 25 : 20);
  }, [allSessionsQuery.data, assistantSessionId, projectNameById, searchText]);

  const paneRenderHeight = fullscreen ? (typeof window !== "undefined" ? Math.max(360, window.innerHeight - 168) : 640) : effectiveHeightPx;
  const actionsVisible = pinActions || fullscreen || picking || localSideMapOpen || moreMenuOpen || iterateOpen || assistantOpen;
  const sizeLabel = `${dragWidthPx !== null ? `${dragWidthPx}` : effectiveWidthPx > 0 ? `${effectiveWidthPx}` : "Auto"} × ${effectiveHeightPx}px`;
  const chatLinkText = buildChatSessionLink(sessionId, effectiveProjectId);

  const sideBranchHeader = selectedSideSession ? (
    <div className="flex h-7 shrink-0 items-center justify-between gap-1 border-b border-border-variant/60 pb-1 text-2xs">
      {isNarrowDrawer && (
        <button
          type="button"
          onClick={() => setSelectedSideId(null)}
          aria-label="返回分支导图"
          className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs text-subtext hover:bg-surface hover:text-text"
        >
          <ArrowLeft size={11} />
          <span>分支</span>
        </button>
      )}
      <span className="min-w-0 flex-1 truncate font-medium text-text" title={selectedSideSession.title ?? undefined}>{selectedSideSession.title?.trim() || "分支对话"}</span>
      {editable && (
        <Tooltip interactive content={m.chat_panel_rename()}>
          <IconButton
            size="small" aria-label={m.chat_panel_rename()}
            onClick={() => workspace.dialogs.showTextDialog({
              title: m.chat_panel_rename(), description: null, initialValue: selectedSideSession.title ?? "", confirmLabel: m.common_save(),
              validateInput: (v) => Boolean(v.trim()), onCancel: "close",
              onConfirm: async (v) => { const title = v.trim(); if (title !== selectedSideSession.title?.trim()) await mutPatchChatSession.runAsHeadlessPromise(workspace, selectedSideSession, { title }, {}); },
            })}
          ><Pencil size={13} /></IconButton>
        </Tooltip>
      )}
      <button type="button" onClick={() => setSelectedSideId(null)} title="关闭分支对话面板" aria-label="关闭分支对话面板" className="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-subtext hover:bg-surface hover:text-text"><X size={11.5} /></button>
    </div>
  ) : null;

  return (
    <ChatCapsuleShell
      cardRef={embedCardRef}
      sessionId={sessionId}
      fullscreen={fullscreen}
      escapeEnabled={fullscreen && !assistantOpen}
      onCloseFullscreen={handleCloseFullscreen}
      widthPx={storedWidthPx}
      dragWidthPx={dragWidthPx}
      dragHeightPx={dragHeightPx}
      sizeLabel={sizeLabel}
      resizable={editable && isExpanded}
      onResizeStart={handleResizeStart}
      onResetSize={handleResetSize}
      chatTheme={appearance.chatTheme}
      header={
        <div className="group/caphead flex min-h-[26px] min-w-0 shrink-0 flex-wrap items-center justify-between gap-1.5 py-0 select-none">
          <div className="flex min-w-[7.5rem] flex-1 items-center overflow-hidden">
            {!fullscreen && (
              <button
                type="button"
                onClick={toggleCollapsed}
                aria-expanded={isExpanded || pickerOpen}
                aria-label={isExpanded ? "收起嵌入对话" : "展开嵌入对话"}
                className="orx-folio-toggle-btn shrink-0 cursor-pointer items-center justify-center rounded outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <ChatToggleTriangle expanded={isExpanded || pickerOpen} />
              </button>
            )}
            {renamingTitle ? (
              <InlineRenameInput initialValue={customTitle || underlyingTitle} ariaLabel="编辑嵌入对话标题" placeholder={underlyingTitle} onCommit={commitRenameTitle} onCancel={() => setRenamingTitle(false)} className="orx-ghost-input orx-capsule-title-btn min-w-0 flex-1 border-b border-border text-text select-text" />
            ) : (
              <button
                type="button"
                onClick={() => {
                  if (fullscreen) return;
                  if (titleClickTimerRef.current !== null) window.clearTimeout(titleClickTimerRef.current);
                  titleClickTimerRef.current = window.setTimeout(() => { titleClickTimerRef.current = null; toggleCollapsed(); }, 180);
                }}
                onDoubleClick={(e) => {
                  e.stopPropagation();
                  if (titleClickTimerRef.current !== null) { window.clearTimeout(titleClickTimerRef.current); titleClickTimerRef.current = null; }
                  if (editable) setRenamingTitle(true);
                }}
                title={customTitle ? `双击重命名（原会话：${underlyingTitle}）` : "单击展开/收起，双击重命名"}
                className="orx-capsule-title-btn flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 overflow-hidden text-start text-text"
              >
                <span className="min-w-0 truncate">{displayTitle}</span>
                <MessageSquare size={11.5} strokeWidth={1.5} className="hidden shrink-0 text-subtext/75 @[380px]/chatembed:inline-block" />
                {sessionId && isBusy && <span className="h-1.5 w-1.5 shrink-0 motion-safe:animate-pulse rounded-full bg-accent-green" title="正在运行" />}
              </button>
            )}
          </div>
          {!(renamingTitle && !fullscreen) && (
            <div onMouseDown={(e) => e.stopPropagation()} className={`ms-auto flex shrink-0 items-center gap-0.5 transition-opacity ${actionsVisible ? "opacity-100" : "opacity-0 group-hover/capsule:opacity-100 focus-within:opacity-100"}`}>
              {sessionId && props.block.props.showSideMapButton && (
                <CapsuleIconButton className="shrink-0" active={localSideMapOpen} ariaPressed={localSideMapOpen} title="侧边对话导图" onClick={(e) => { e.stopPropagation(); toggleSideMap(); }}><GitBranch size={13} /></CapsuleIconButton>
              )}
              {sessionId && editable && (
                <CapsuleIconButton className="shrink-0" active={iterateOpen} ariaPressed={iterateOpen} title="持续修改此 Chat 组件" ariaLabel="持续修改" onClick={(e) => { e.stopPropagation(); setIterateOpen((v) => !v); }}><Wand2 size={13} /></CapsuleIconButton>
              )}
              {sessionId && !fullscreen && blockMenuActions?.onOpenBlockTab && props.block.props.showOpenBlockTabButton && (
                <CapsuleIconButton className="shrink-0" title="在独立标签页打开" ariaLabel="在独立标签页打开" onClick={(e) => { e.stopPropagation(); blockMenuActions.onOpenBlockTab?.(props.block.id); }}><ExternalLink size={13} /></CapsuleIconButton>
              )}
              {(fullscreen || (Boolean(sessionId) && props.block.props.showFullscreenButton)) && (
                <CapsuleIconButton className="shrink-0" active={fullscreen} ariaPressed={fullscreen} title={fullscreen ? "退出全屏 (Esc)" : "全屏展开"} ariaLabel={fullscreen ? "退出全屏" : "全屏展开"} onClick={(e) => { e.stopPropagation(); handleToggleFullscreen(); }}>
                  {fullscreen ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
                </CapsuleIconButton>
              )}
              {sessionId && !fullscreen && props.block.props.showPinButton && (
                <CapsuleIconButton className="shrink-0" active={pinActions} ariaPressed={pinActions} ariaLabel={pinActions ? "切换为悬停显示工具栏" : "常驻显示工具栏"} title={pinActions ? "当前：常驻显示" : "当前：滑到上面显示"} onClick={(e) => { e.stopPropagation(); togglePinActions(); }}>
                  <Pin size={13} className={pinActions ? "" : "rotate-45 opacity-75"} />
                </CapsuleIconButton>
              )}
              {sessionId ? (
                <div ref={moreMenuRef} className="relative shrink-0" onKeyDown={(e) => { if (e.key === "Tab") e.stopPropagation(); if (e.key === "Escape" && moreMenuOpen) { e.stopPropagation(); setMoreMenuOpen(false); moreMenuRef.current?.querySelector("button")?.focus(); } }}>
                  <CapsuleIconButton className="shrink-0" active={moreMenuOpen} ariaExpanded={moreMenuOpen} ariaControls={moreMenuOpen ? moreMenuId : undefined} onClick={(e) => { e.stopPropagation(); setMoreMenuOpen((v) => !v); }} title="对话操作菜单" ariaLabel="更多对话操作">
                    <MoreHorizontal size={13} />
                  </CapsuleIconButton>
                  {moreMenuOpen && (
                    <div id={moreMenuId} onClick={(e) => e.stopPropagation()} className="absolute end-0 top-7 z-40 w-max min-w-44 max-w-[min(17rem,calc(100vw-1.5rem))] rounded-lg border border-border bg-background p-1 text-xs text-text shadow-xl">
                      {editable && (
                        <>
                          <div role="group" aria-label="顶部按钮">
                            {CHAT_HEADER_BUTTONS.map(([key, label]) => (
                              <label key={key} className="flex min-h-7 cursor-pointer items-center gap-2 rounded px-2 hover:bg-surface">
                                <input type="checkbox" checked={props.block.props[key]} onChange={(ev) => props.editor.updateBlock(props.block, { props: { [key]: ev.currentTarget.checked } })} />
                                <span className="min-w-0 truncate">{label}</span>
                              </label>
                            ))}
                          </div>
                          <button
                            type="button"
                            onClick={() => void copyToClipboard(NEW_CHAT_HEADER_BUTTON_PROMPT).then((ok) => {
                              if (ok) {
                                setMoreMenuOpen(false);
                                moreMenuRef.current?.querySelector("button")?.focus();
                              }
                            })}
                            className="flex min-h-7 w-full cursor-pointer items-center gap-2 rounded px-2 text-start hover:bg-surface"
                          >
                            <Plus size={13} className="shrink-0 text-subtext" /><span className="min-w-0 truncate">{m.notes_chat_copy_new_toolbar_button_prompt()}</span>
                          </button>
                          <div className="my-1 border-t border-border-variant" />
                          <button type="button" onClick={() => { setMoreMenuOpen(false); setRenamingTitle(true); }} className="flex h-7 w-full cursor-pointer items-center gap-2 rounded px-2 hover:bg-surface"><Pencil size={11.5} className="shrink-0 text-subtext" /><span>重命名标题</span></button>
                          {(latestMainAssistantMdRef.current || paneMeta.latestAssistantMd) && (
                            <button type="button" onClick={() => { setMoreMenuOpen(false); const md = latestMainAssistantMdRef.current ?? paneMeta.latestAssistantMd; if (md) void handleExtractMarkdown(md); }} className="flex h-7 w-full cursor-pointer items-center gap-2 rounded px-2 hover:bg-surface"><ArrowDownToLine size={11.5} className="shrink-0 text-subtext" /><span>摘录最新回复</span></button>
                          )}
                          <button type="button" onClick={() => { setMoreMenuOpen(false); setPicking((v) => !v); if (localCollapsed) setLocalCollapsed(false); }} className="flex h-7 w-full cursor-pointer items-center gap-2 rounded px-2 hover:bg-surface"><ArrowLeftRight size={11.5} className="shrink-0 text-subtext" /><span>切换绑定对话</span></button>
                        </>
                      )}
                      {chatLinkText && (
                        <button
                          type="button"
                          onClick={() => void copyToClipboard(chatLinkText, "已复制链接").then((ok) => { if (ok) setMoreMenuOpen(false); })}
                          className="flex h-7 w-full cursor-pointer items-center gap-2 rounded px-2 hover:bg-surface"
                        >
                          <Link2 size={11.5} className="shrink-0 text-subtext" /><span>复制链接</span>
                        </button>
                      )}
                      <button type="button" onClick={() => { setMoreMenuOpen(false); handleOpenSessionInMain(sessionId); }} className="flex h-7 w-full cursor-pointer items-center gap-2 rounded px-2 hover:bg-surface"><ExternalLink size={11.5} className="shrink-0 text-subtext" /><span>在主栏打开</span></button>
                      {editable && (
                        <>
                          <div className="my-1 border-t border-border-variant" />
                          <button type="button" onClick={() => { setMoreMenuOpen(false); handleRemoveBlock(); }} className="flex h-7 w-full cursor-pointer items-center gap-2 rounded px-2 text-ink-red hover:bg-surface"><Trash2 size={11.5} className="shrink-0" /><span>移除此块</span></button>
                        </>
                      )}
                    </div>
                  )}
                </div>
              ) : editable && (
                <CapsuleIconButton className="shrink-0" onClick={(e) => { e.stopPropagation(); handleRemoveBlock(); }} title="移除空块" ariaLabel="移除对话块"><X size={13} /></CapsuleIconButton>
              )}
            </div>
          )}
        </div>
      }
      subHeader={
        pickerOpen ? (
          <div className="min-w-0 max-w-full overflow-hidden p-0.5" onKeyDown={(e) => e.stopPropagation()}>
            <div className="mb-2 flex min-w-0 flex-wrap items-center gap-1.5">
              {host.currentSessionId && host.currentSessionId !== sessionId && (
                <button type="button" onClick={() => { if (host.currentSessionId) bindSession({ sessionId: host.currentSessionId, projectId: currentHostSession?.projectId ?? host.currentProjectId, title: currentHostSession?.title || "当前 OpenResearch 对话" }); }} className="flex min-w-0 max-w-full cursor-pointer items-center gap-1.5 rounded-md border border-border bg-surface px-2.5 py-1 text-xs font-medium text-text hover:bg-panel">
                  <Sparkles size={12} className="shrink-0 text-accent-amber" /><span className="shrink-0">嵌入当前左侧对话</span>
                  {currentHostSession?.title && <span className="min-w-0 flex-1 truncate font-normal text-subtext">· {currentHostSession.title}</span>}
                </button>
              )}
              {editable && (
                <button type="button" disabled={creating} onClick={() => void handleCreateNewChat()} className="inline-flex cursor-pointer items-center gap-1 rounded-md bg-text px-2.5 py-1 text-xs font-medium text-background hover:opacity-90 disabled:opacity-50">
                  {creating ? <Loader2 size={12} className="motion-safe:animate-spin" /> : <Plus size={12} />}<span>新建对话</span>
                </button>
              )}
              {sessionId && <button type="button" onClick={() => setPicking(false)} className="ms-auto cursor-pointer text-xs text-muted hover:text-text">取消</button>}
            </div>
            <div className="mb-2 flex items-center gap-1.5 rounded-md border border-border-variant bg-background px-2 py-1">
              <Search size={12} className="shrink-0 text-muted" />
              <input
                value={searchText} onChange={(e) => setSearchText(e.target.value)}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (e.key === "Enter" && parsedUrlRef) {
                    const match = (allSessionsQuery.data ?? []).find((s) => s.id === parsedUrlRef.sessionId);
                    bindSession({ sessionId: parsedUrlRef.sessionId, projectId: parsedUrlRef.projectId ?? match?.projectId, title: match?.title });
                  }
                }}
                placeholder="搜索历史对话，或粘贴 /projects/.../tasks/chat_... 链接" className="orx-ghost-input min-w-0 flex-1 text-xs text-text placeholder:text-muted"
              />
              {parsedUrlRef && (
                <button type="button" onClick={() => { const match = (allSessionsQuery.data ?? []).find((s) => s.id === parsedUrlRef.sessionId); bindSession({ sessionId: parsedUrlRef.sessionId, projectId: parsedUrlRef.projectId ?? match?.projectId, title: match?.title }); }} className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded bg-text px-2 py-0.5 text-2xs font-medium text-background">
                  <Link2 size={10} /><span>绑定</span>
                </button>
              )}
            </div>
            <div className="max-h-52 overflow-y-auto [scrollbar-width:thin]">
              {filteredSessions.length === 0 ? <div className="py-3 text-center text-xs text-muted">没有匹配的对话</div> : filteredSessions.map((s) => (
                <button key={s.id} type="button" onClick={() => bindSession({ sessionId: s.id, projectId: s.projectId, title: s.title })} className={`flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-start text-xs hover:bg-surface ${s.id === sessionId ? "bg-surface font-medium" : ""}`}>
                  <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${s.busy ? "motion-safe:animate-pulse bg-accent-green" : "bg-border"}`} />
                  <span className="min-w-0 flex-1 truncate text-text">{s.title?.trim() || `未命名对话 (${s.id.slice(0, 10)})`}</span>
                  {projectNameById.get(s.projectId) && <span className="hidden max-w-24 shrink-0 truncate rounded bg-surface px-1.5 py-0.5 text-2xs text-muted sm:inline">{projectNameById.get(s.projectId)}</span>}
                  <span className="shrink-0 font-mono text-2xs text-muted">{shortHarness(s.harness)}</span>
                  <span className="shrink-0 text-2xs text-muted">{formatCompactChatTime(s.updatedAt)}</span>
                </button>
              ))}
            </div>
          </div>
        ) : undefined
      }
      body={
        isExpanded ? (
          <div
            ref={observePaneArea}
            className="relative flex min-h-0 min-w-0 flex-1 flex-col items-stretch overflow-hidden @[760px]/chatembed:flex-row"
            style={fullscreen ? undefined : { height: `${paneRenderHeight + (editable ? 92 : 24)}px` }}
            data-chat-panes={isNarrowDrawer ? "1" : paneHasMap ? (paneHasSide ? "3" : "2") : "1"}
            data-chat-branch-layout={branchLayoutMode}
          >
            {branchStatusText && !localSideMapOpen && (
              <div role="status" aria-live="polite" data-branch-status-banner className="pointer-events-none absolute inset-x-2 top-1.5 z-20 flex items-center gap-1.5 rounded-md border border-border bg-background/95 px-2.5 py-1 text-2xs text-subtext shadow-xs">
                <Loader2 size={11} className="shrink-0 motion-safe:animate-spin text-accent-blue" /><span className="truncate">{branchStatusText}</span>
              </div>
            )}
            <div
              className={`flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden ${!isNarrowDrawer && paneHasMap ? "@[760px]/chatembed:min-w-[280px]" : ""}`}
              data-chat-pane="main"
              style={paneWidths ? { flex: `0 0 ${paneWidths.mainPx}px` } : undefined}
            >
              <EmbeddedChatPane
                key={sessionId}
                sessionId={sessionId}
                session={liveSession}
                projectId={effectiveProjectId}
                heightPx={paneRenderHeight}
                fillHeight
                editable={editable}
                initialBusy={mainSessionBusy}
                composerRef={composerRef}
                composerDensity={appearance.composerDensity}
                externalDraftPatch={mainDraftPatch}
                initialVisibleCount={mainVisibleCountRef.current}
                onVisibleCountChange={handleMainVisibleCountChange}
                scrollAnchorRef={mainScrollAnchorRef}
                scrollControllerRef={mainScrollControllerRef}
                scrollRestoreTrigger={fullscreenTransitionSeq}
                onExtractMarkdown={handleExtractMarkdownVoid}
                onSaveOutput={editable ? saveAssistantOutputText : undefined}
                onOpenInMainPane={handleOpenMainInMainPane}
                onStartSideBranch={handleStartSideBranch}
                onRebind={handleRebind}
                onMetaChange={setPaneMeta}
                latestMarkdownRef={latestMainAssistantMdRef}
              />
            </div>

            {/* Wide container (>=760px): user-resizable split panes with min-width protection */}
            {!isNarrowDrawer && paneDragEnabled && (
              <div role="separator" aria-orientation="vertical" aria-label="调整主对话宽度" title="拖动调整宽度，双击恢复默认" tabIndex={0} data-chat-pane-divider="main" onPointerDown={beginPaneResize("main")} onPointerMove={movePaneResize} onPointerUp={endPaneResize} onPointerCancel={endPaneResize} onDoubleClick={() => persistPaneLayout({ main: 0.45, map: 0.3 })} onKeyDown={nudgePaneResize("main")} className="orx-chatembed-divider w-[5px] shrink-0 cursor-col-resize touch-none" />
            )}
            {!isNarrowDrawer && localSideMapOpen && (
              <div className="orx-chatembed-map flex w-full min-h-0 min-w-0 shrink-0 flex-col overflow-hidden border-t border-border-variant @[760px]/chatembed:w-auto @[760px]/chatembed:min-w-[220px] @[760px]/chatembed:flex-1 @[760px]/chatembed:border-s @[760px]/chatembed:border-t-0" data-chat-pane="map" style={paneWidths ? { flex: `0 0 ${paneWidths.mapPx}px`, minWidth: 0 } : undefined}>
                <Suspense fallback={null}>
                  <LazyNotesChatMindMap rootSessionId={sessionId} rootTitle={displayTitle} rootBusy={isBusy} treeRoots={sideTree.roots} totalCount={sideTree.totalCount} selectedSideId={selectedSideId} heightPx={paneRenderHeight + (editable ? 34 : 0)} editable={editable} creatingBranch={creatingBranch} branchStatusText={branchStatusText} compact={mindMapCompact} onSelectSide={setSelectedSideId} onCreateBranch={handleMindMapCreateBranch} onReparentBranch={handleReparentBranch} onClose={toggleSideMap} onOpenSession={handleOpenSessionInMain} />
                </Suspense>
              </div>
            )}
            {!isNarrowDrawer && paneDragEnabled && paneHasSide && (
              <div role="separator" aria-orientation="vertical" aria-label="调整分支管理宽度" title="拖动调整宽度，双击恢复默认" tabIndex={0} data-chat-pane-divider="map" onPointerDown={beginPaneResize("map")} onPointerMove={movePaneResize} onPointerUp={endPaneResize} onPointerCancel={endPaneResize} onDoubleClick={() => persistPaneLayout({ main: 0.45, map: 0.3 })} onKeyDown={nudgePaneResize("map")} className="orx-chatembed-divider w-[5px] shrink-0 cursor-col-resize touch-none" />
            )}
            {!isNarrowDrawer && localSideMapOpen && selectedSideSession && (
              <div className="flex w-full min-w-0 shrink-0 flex-col overflow-hidden border-t border-border-variant pt-2 @[760px]/chatembed:w-auto @[760px]/chatembed:min-w-[240px] @[760px]/chatembed:flex-1 @[760px]/chatembed:shrink @[760px]/chatembed:border-s @[760px]/chatembed:border-t-0 @[760px]/chatembed:ps-3 @[760px]/chatembed:pt-0" data-chat-pane="side" style={paneWidths ? { flex: `0 0 ${paneWidths.sidePx}px`, minWidth: 0 } : undefined}>
                {sideBranchHeader}
                <EmbeddedChatPane
                  key={selectedSideSession.id}
                  sessionId={selectedSideSession.id}
                  session={selectedSideSession}
                  projectId={selectedSideSession.projectId || effectiveProjectId}
                  heightPx={Math.max(168, paneRenderHeight - 28)}
                  fillHeight
                  editable={editable}
                  initialBusy={selectedSideSession.busy}
                  composerDensity={appearance.composerDensity}
                  scrollAnchorRef={sideScrollAnchorRef}
                  scrollControllerRef={sideScrollControllerRef}
                  scrollRestoreTrigger={fullscreenTransitionSeq}
                  onExtractMarkdown={handleExtractMarkdownVoid}
                  onSaveOutput={editable ? saveAssistantOutputText : undefined}
                  onOpenInMainPane={handleOpenSideInMainPane}
                  onStartSideBranch={handleStartSideBranch}
                />
              </div>
            )}

            {/* Narrow container (<760px): overlay drawer so main chat & code blocks stay full-width */}
            {isNarrowDrawer && localSideMapOpen && (
              <>
                <div
                  data-chat-branch-scrim
                  onClick={toggleSideMap}
                  className="absolute inset-0 z-20 bg-background/45"
                />
                <div
                  role="region"
                  aria-label="侧边对话导图抽屉"
                  data-chat-branch-drawer="overlay"
                  className="absolute inset-y-0 end-0 z-30 flex w-[min(92%,460px)] max-w-full min-h-0 flex-col overflow-hidden border-s border-border bg-background shadow-xl"
                >
                  {selectedSideSession ? (
                    <div className="flex min-h-0 flex-1 flex-col p-2" data-chat-pane="side">
                      {sideBranchHeader}
                      <EmbeddedChatPane
                        key={selectedSideSession.id}
                        sessionId={selectedSideSession.id}
                        session={selectedSideSession}
                        projectId={selectedSideSession.projectId || effectiveProjectId}
                        heightPx={Math.max(168, paneRenderHeight - 28)}
                        fillHeight
                        editable={editable}
                        initialBusy={selectedSideSession.busy}
                        composerDensity={appearance.composerDensity}
                        scrollAnchorRef={sideScrollAnchorRef}
                        scrollControllerRef={sideScrollControllerRef}
                        scrollRestoreTrigger={fullscreenTransitionSeq}
                        onExtractMarkdown={handleExtractMarkdownVoid}
                        onSaveOutput={editable ? saveAssistantOutputText : undefined}
                        onOpenInMainPane={handleOpenSideInMainPane}
                        onStartSideBranch={handleStartSideBranch}
                      />
                    </div>
                  ) : (
                    <div className="orx-chatembed-map flex min-h-0 flex-1 flex-col overflow-hidden" data-chat-pane="map">
                      <Suspense fallback={null}>
                        <LazyNotesChatMindMap rootSessionId={sessionId} rootTitle={displayTitle} rootBusy={isBusy} treeRoots={sideTree.roots} totalCount={sideTree.totalCount} selectedSideId={selectedSideId} heightPx={paneRenderHeight + (editable ? 34 : 0)} editable={editable} creatingBranch={creatingBranch} branchStatusText={branchStatusText} compact onSelectSide={setSelectedSideId} onCreateBranch={handleMindMapCreateBranch} onReparentBranch={handleReparentBranch} onClose={toggleSideMap} onOpenSession={handleOpenSessionInMain} />
                      </Suspense>
                    </div>
                  )}
                </div>
              </>
            )}
          </div>
        ) : undefined
      }
      footer={
        (isExpanded && sessionId) || (iterateOpen && editable) ? (
          <div className="mt-1.5 flex min-w-0 flex-col gap-1.5" onKeyDown={(e) => e.stopPropagation()}>
            {iterateOpen && editable && (
              <div className="flex items-center gap-1.5 rounded-md border border-border bg-surface/75 px-2.5 py-1.5 text-xs">
                <Wand2 size={13} className="shrink-0 text-subtext" />
                <input autoFocus value={iteratePrompt} onChange={(e) => setIteratePrompt(e.target.value)} onKeyDown={(e) => { e.stopPropagation(); if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); void handleSendIterateToAi(); } else if (e.key === "Escape") setIterateOpen(false); }} placeholder={`输入 Chat 组件迭代需求，${host.currentSessionId ? "回车直发当前 AI 对话" : "回车复制迭代指令"}…`} className="orx-ghost-input min-w-0 flex-1 text-xs text-text placeholder:text-muted" />
                <button type="button" onClick={() => void copyToClipboard(buildChatIterateInstruction(iteratePrompt), "已复制持续修改指令")} title="复制持续修改指令" className="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-subtext hover:bg-panel hover:text-text"><Copy size={12} /></button>
                <button type="button" disabled={sendingIterate} onClick={() => void handleSendIterateToAi()} title={host.currentSessionId ? "发送到当前 OpenResearch 对话" : "复制迭代指令"} className="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded bg-text text-background hover:opacity-90 disabled:opacity-45"><CornerDownLeft size={12} /></button>
                <button type="button" onClick={() => setIterateOpen(false)} title="关闭" className="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:bg-panel hover:text-text"><X size={12} /></button>
              </div>
            )}

            {/* Component-bottom-right Sparkles Quick-Capture Assistant (never viewport-fixed) */}
            {isExpanded && sessionId && (
              <div ref={assistantRef} data-chat-bottom-assistant className="relative flex items-center justify-end pt-0.5">
                {assistantOpen && (
                  <EscapeScope enabled onEscape={closeAssistant}>
                    <div
                      id={assistantPanelId}
                      role="dialog"
                      aria-label="Chat 组件快捷助手"
                      data-folio-assistant-panel
                      onClick={(e) => e.stopPropagation()}
                      className="absolute end-0 bottom-full z-40 mb-1.5 flex max-h-[min(26rem,72vh)] w-[min(22rem,calc(100%-0.25rem))] max-w-full flex-col overflow-hidden rounded-xl border border-border bg-background p-2.5 text-xs text-text shadow-xl"
                    >
                      <div className="mb-2 flex shrink-0 items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <Sparkles size={12.5} className="shrink-0 text-accent-amber" />
                          <span className="truncate font-medium text-text">组件助手</span>
                          {assistantOutputs.length > 0 && (
                            <span className="rounded bg-surface px-1.5 py-0.5 font-mono text-2xs text-subtext">{assistantOutputs.length}/20</span>
                          )}
                        </div>
                        <button type="button" onClick={closeAssistant} aria-label="关闭组件助手" className="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-text">
                          <X size={12} />
                        </button>
                      </div>

                      {/* Quick Commands */}
                      <div role="group" aria-label="快捷指令" className="mb-2 flex shrink-0 flex-wrap gap-1">
                        <button type="button" disabled={runningQuickCmd} data-assistant-action="summarize" onClick={() => void handleQuickPromptCommand("summarize", "总结对话")} className="inline-flex h-6 cursor-pointer items-center rounded-full border border-border-variant bg-surface/65 px-2.5 text-2xs text-subtext hover:border-border hover:bg-surface hover:text-text disabled:opacity-45">
                          总结对话
                        </button>
                        <button type="button" disabled={runningQuickCmd} data-assistant-action="todos" onClick={() => void handleQuickPromptCommand("todos", "提炼待办")} className="inline-flex h-6 cursor-pointer items-center rounded-full border border-border-variant bg-surface/65 px-2.5 text-2xs text-subtext hover:border-border hover:bg-surface hover:text-text disabled:opacity-45">
                          提炼待办
                        </button>
                        {editable && (
                          <button type="button" data-assistant-action="extract-latest" onClick={() => void handleExtractLatestConclusion()} className="inline-flex h-6 cursor-pointer items-center rounded-full border border-border-variant bg-surface/65 px-2.5 text-2xs text-subtext hover:border-border hover:bg-surface hover:text-text">
                            摘录最新结论
                          </button>
                        )}
                        <button type="button" data-assistant-action="open-mindmap-branch" onClick={handleOpenMindMapBranchFromAssistant} className="inline-flex h-6 cursor-pointer items-center rounded-full border border-border-variant bg-surface/65 px-2.5 text-2xs text-subtext hover:border-border hover:bg-surface hover:text-text">
                          开思维导图分叉
                        </button>
                      </div>

                      {/* Tabs: 速记 / 收藏输出 */}
                      <div role="tablist" aria-label="助手功能" className="mb-2 flex w-fit shrink-0 items-center gap-0.5 rounded-lg border border-border-variant bg-surface p-0.5">
                        <button
                          type="button"
                          role="tab"
                          aria-selected={assistantTab === "scratchpad"}
                          data-assistant-tab="scratchpad"
                          onClick={() => setAssistantTab("scratchpad")}
                          className={`inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs whitespace-nowrap transition-colors ${
                            assistantTab === "scratchpad" ? "bg-background font-medium text-text shadow-2xs" : "text-subtext hover:text-text"
                          }`}
                        >
                          <StickyNote size={11} />
                          <span>速记</span>
                        </button>
                        <button
                          type="button"
                          role="tab"
                          aria-selected={assistantTab === "outputs"}
                          data-assistant-tab="outputs"
                          onClick={() => setAssistantTab("outputs")}
                          className={`inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs whitespace-nowrap transition-colors ${
                            assistantTab === "outputs" ? "bg-background font-medium text-text shadow-2xs" : "text-subtext hover:text-text"
                          }`}
                        >
                          <Bookmark size={11} />
                          <span>收藏{assistantOutputs.length > 0 ? ` (${assistantOutputs.length})` : ""}</span>
                        </button>
                      </div>

                      {assistantTab === "scratchpad" ? (
                        <div className="flex min-h-0 flex-1 flex-col">
                          <textarea
                            rows={4}
                            spellCheck={false}
                            aria-label="组件速记"
                            readOnly={!editable}
                            value={assistantNotes}
                            onChange={(e) => updateAssistantNotes(e.target.value)}
                            onBlur={() => flushAssistantNotes()}
                            placeholder="随手记下本对话的结论、待办或下一句想问的话…"
                            className="w-full resize-y rounded-lg border border-border-variant bg-surface/35 px-2 py-1.5 text-xs leading-relaxed text-text placeholder:text-muted outline-none focus:border-border"
                          />
                          {editable && (
                            <div className="mt-1.5 flex items-center justify-between gap-1.5">
                              <button type="button" onClick={appendLatestToScratchpad} className="inline-flex h-6 cursor-pointer items-center rounded-md px-2 text-2xs text-subtext hover:bg-surface hover:text-text">
                                存入最新回复
                              </button>
                              <button
                                type="button"
                                disabled={!assistantNotes.trim()}
                                onClick={() => {
                                  if (!assistantNotes.trim()) return;
                                  void handleExtractMarkdown(assistantNotes);
                                  setAssistantOpen(false);
                                }}
                                className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-text px-2 text-2xs font-medium text-background hover:opacity-90 disabled:cursor-default disabled:bg-surface disabled:text-muted"
                              >
                                <Plus size={10.5} />
                                <span>插入笔记</span>
                              </button>
                            </div>
                          )}
                        </div>
                      ) : (
                        <div className="flex min-h-0 flex-1 flex-col">
                          <div className="mb-1.5 flex items-center justify-between gap-2">
                            <span className="text-2xs text-muted">按时间倒序 · 最多 20 条</span>
                            {editable && (
                              <button type="button" onClick={saveLatestAssistantOutput} className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border-variant bg-surface/55 px-2 text-2xs text-subtext hover:border-border hover:text-text">
                                <Plus size={10.5} />
                                <span>收藏最新回复</span>
                              </button>
                            )}
                          </div>
                          {assistantOutputs.length === 0 ? (
                            <p className="rounded-lg border border-dashed border-border-variant px-2.5 py-4 text-center text-2xs text-muted">
                              还没有收藏。点上方按钮或回复下方「收藏」，保存重要结论。
                            </p>
                          ) : (
                            <div className="flex max-h-44 flex-col gap-1.5 overflow-y-auto pe-0.5 [scrollbar-width:thin]">
                              {assistantOutputs.map((item) => (
                                <div key={item.id} data-assistant-output-item={item.id} className="rounded-lg border border-border-variant/75 bg-surface/35 px-2 py-1.5">
                                  <p className="line-clamp-3 text-2xs leading-relaxed whitespace-pre-wrap wrap-anywhere text-text">{item.text}</p>
                                  <div className="mt-1 flex items-center justify-between gap-1">
                                    <span className="truncate font-mono text-2xs text-muted">
                                      {item.createdAt ? new Date(item.createdAt).toLocaleString(undefined, { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" }) : ""}
                                    </span>
                                    <span className="flex shrink-0 items-center gap-0.5">
                                      <button type="button" aria-label="复制这条收藏" title="复制" onClick={() => void copyToClipboard(item.text)} className="flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-text">
                                        <Copy size={11} />
                                      </button>
                                      {editable && (
                                        <button type="button" aria-label="插入这条收藏到笔记" title="插入笔记" onClick={() => { void handleExtractMarkdown(item.text); setAssistantOpen(false); }} className="flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-text">
                                          <ArrowDownToLine size={11} />
                                        </button>
                                      )}
                                      {editable && (
                                        <button type="button" aria-label="删除这条收藏" title="删除" onClick={() => deleteAssistantOutput(item.id)} className="flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-ink-red">
                                          <Trash2 size={11} />
                                        </button>
                                      )}
                                    </span>
                                  </div>
                                </div>
                              ))}
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  </EscapeScope>
                )}

                <button
                  ref={assistantTriggerRef}
                  type="button"
                  data-folio-assistant-trigger
                  aria-expanded={assistantOpen}
                  aria-haspopup="dialog"
                  aria-controls={assistantOpen ? assistantPanelId : undefined}
                  aria-label="打开组件快捷助手"
                  title={`组件助手${assistantOutputs.length > 0 ? ` · 已收藏 ${assistantOutputs.length} 条输出` : "（速记 · 收藏输出 · 快捷指令）"}`}
                  onClick={(e) => { e.stopPropagation(); setAssistantOpen((v) => !v); }}
                  className={`relative inline-flex h-6.5 w-6.5 shrink-0 cursor-pointer items-center justify-center rounded-full border transition-colors ${
                    assistantOpen
                      ? "border-border bg-text text-background shadow-xs"
                      : "border-border-variant bg-surface/80 text-subtext hover:border-border hover:bg-surface hover:text-text"
                  }`}
                >
                  <Sparkles size={13} />
                  {assistantOutputs.length > 0 && (
                    <span
                      data-assistant-output-badge
                      className="absolute -end-1 -top-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-text px-1 font-mono text-2xs leading-none font-medium text-background"
                    >
                      {assistantOutputs.length}
                    </span>
                  )}
                </button>
              </div>
            )}
          </div>
        ) : undefined
      }
    />
  );
}

export const createChatEmbedBlock = createReactBlockSpec(CHAT_EMBED_BLOCK_CONFIG, {
  render: (props) => (
    <ChatEmbedBlockView
      block={props.block}
      editor={{
        isEditable: props.editor.isEditable,
        getBlock: (id) => props.editor.getBlock(id),
        updateBlock: (target, patch) => props.editor.updateBlock(target, patch),
        insertBlocks: (blocks, ref, placement) => props.editor.insertBlocks(toBlockNoteInsertBlocks(blocks), ref, placement),
        removeBlocks: (blocks) => props.editor.removeBlocks([...blocks]),
        tryParseMarkdownToBlocks: (markdown) => props.editor.tryParseMarkdownToBlocks(markdown),
      }}
    />
  ),
  toExternalHTML: (props) => {
    const title = props.block.props.customTitle || props.block.props.title || props.block.props.sessionId || "OpenResearch 对话";
    const sid = props.block.props.sessionId;
    const pid = props.block.props.projectId;
    const href = pid && sid ? `/projects/${pid}/tasks/${sid}` : undefined;
    return <p data-chat-embed={sid}>{href ? <a href={href}>{`💬 OpenResearch 对话：${title}`}</a> : `💬 OpenResearch 对话：${title}`}</p>;
  },
});

export function ChatEmbedPluginView(props: import("../../pluginTypes").NoteBlockPluginRenderProps) {
  const raw = props.block.props;
  const s = (k: string, fb = "") => (typeof raw[k] === "string" ? raw[k] : fb);
  const b = (k: string, fb = false) => (typeof raw[k] === "boolean" ? raw[k] : fb);
  const n = (k: string, fb = 0) => (typeof raw[k] === "number" ? raw[k] : fb);
  const appearance = resolveChatAppearance(raw);
  const hmRaw = s("heightMode", "normal");
  const heightMode: "compact" | "normal" | "tall" = hmRaw === "compact" || hmRaw === "tall" ? hmRaw : "normal";
  const block: ChatEmbedBlockViewProps["block"] = {
    id: props.block.id,
    type: "chatEmbed",
    props: {
      sessionId: s("sessionId"), projectId: s("projectId"), title: s("title"), customTitle: s("customTitle"),
      collapsed: b("collapsed", false), sideMapOpen: b("sideMapOpen", false),
      showSideMapButton: b("showSideMapButton", true), showOpenBlockTabButton: b("showOpenBlockTabButton", true),
      showFloatButton: b("showFloatButton", true), showFullscreenButton: b("showFullscreenButton", true),
      showPinButton: b("showPinButton", true), widthPx: n("widthPx", 0), heightPx: n("heightPx", 420),
      mainPanePct: n("mainPanePct", 0), mapPanePct: n("mapPanePct", 0),
      assistantX: n("assistantX", 0.985), assistantY: n("assistantY", 0.78),
      assistantNotes: s("assistantNotes"), assistantOutputs: s("assistantOutputs"),
      assistantSessionId: s("assistantSessionId"), assistantWide: b("assistantWide", false),
      assistantQueue: s("assistantQueue"), assistantAutoDispatch: b("assistantAutoDispatch", false),
      composerDensity: appearance.composerDensity, chatTheme: appearance.chatTheme, heightMode,
    },
  };
  const editor: ChatEmbedBlockViewProps["editor"] = {
    isEditable: props.editor.isEditable,
    getBlock: (id) => props.editor.getBlock?.(id),
    updateBlock: (target, patch) => props.editor.updateBlock(target, patch),
    insertBlocks: (blocks, ref, placement) => props.editor.insertBlocks(blocks, ref, placement),
    removeBlocks: (blocks) => props.editor.removeBlocks(blocks),
    tryParseMarkdownToBlocks: (markdown) => props.editor.tryParseMarkdownToBlocks?.(markdown) ?? [],
  };
  return <ChatEmbedBlockView block={block} editor={editor} />;
}
