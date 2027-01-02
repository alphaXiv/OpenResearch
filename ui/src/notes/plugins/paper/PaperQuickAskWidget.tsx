import { useCallback, useContext, useEffect, useId, useMemo, useRef, useState } from "react";
import { Check, Copy, CornerDownLeft, ExternalLink, Loader2, Sparkles, X } from "lucide-react";
import { createChatSession, showAlert, useWorkspace, type ChatSession, type HarnessId, type Workspace } from "../../host";
import { copyToClipboard } from "../../notesClipboard";
import { NotesHostContext } from "../../NotesContext";
import {
  PAPER_QUICK_ASK_PRESETS,
  formatPaperQuickAskPrompt,
  formatPdfPageTag,
  paperOverviewExcerpt,
  type PaperPdfSelection,
  type PaperQuickAskPayload,
} from "./paperListModel";

export interface PaperQuickAskDeliveryResult {
  status: "sent" | "copied" | "error";
  message: string;
  prompt: string;
  sessionId?: string;
  projectId?: string;
}

export type PaperQuickAskSessionRef = Pick<ChatSession, "id" | "projectId">;

export interface DispatchPaperQuickAskOptions {
  payload: PaperQuickAskPayload;
  sessionId?: string | null;
  projectId?: string | null;
  preferredHarness?: HarnessId | null;
  preferredModel?: string | null;
  timeoutMs?: number;
  createSession?: (projectId: string, harness?: HarnessId | null, model?: string | null) => Promise<PaperQuickAskSessionRef>;
  sendChatMessage?: (sessionId: string, prompt: string, clientToken: string) => Promise<unknown>;
  refreshMessages?: (sessionId: string) => Promise<unknown>;
  onSessionCreated?: (session: PaperQuickAskSessionRef) => void;
  copyFallback?: (text: string) => Promise<boolean>;
}

const DEFAULT_ASK_TIMEOUT_MS = 8000;

function raceWithTimeout<T>(promise: Promise<T>, timeoutMs: number, label: string): Promise<T> {
  if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) return promise;
  return new Promise<T>((resolve, reject) => {
    const timer = globalThis.setTimeout(() => {
      reject(new Error(`${label}超时`));
    }, timeoutMs);
    promise.then(
      (value) => {
        globalThis.clearTimeout(timer);
        resolve(value);
      },
      (err: unknown) => {
        globalThis.clearTimeout(timer);
        reject(err instanceof Error ? err : new Error(String(err)));
      },
    );
  });
}

function makeClientToken(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `ct_${crypto.randomUUID()}`;
  }
  return `ct_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

/**
 * Reliably dispatch a structured Paper quick-ask payload via `chats.create` + `sendChatMessage`
 * with a strict timeout guard, falling back immediately to formatted clipboard copy when no
 * session/project is bound (never hanging silently).
 */
export async function dispatchPaperQuickAsk(
  options: DispatchPaperQuickAskOptions,
): Promise<PaperQuickAskDeliveryResult> {
  const prompt = formatPaperQuickAskPrompt(options.payload);
  const timeoutMs = options.timeoutMs ?? DEFAULT_ASK_TIMEOUT_MS;
  const fallbackCopy = options.copyFallback ?? ((text: string) => copyToClipboard(text, "已复制提问提示词"));

  let targetSessionId = (options.sessionId ?? "").trim();
  let targetProjectId = (options.projectId ?? "").trim();

  if (!targetSessionId && targetProjectId && options.createSession) {
    try {
      const created = await raceWithTimeout(
        options.createSession(targetProjectId, options.preferredHarness, options.preferredModel),
        timeoutMs,
        "创建对话",
      );
      targetSessionId = created.id;
      targetProjectId = created.projectId || targetProjectId;
      options.onSessionCreated?.(created);
    } catch (err) {
      const copied = await fallbackCopy(prompt);
      const reason = err instanceof Error ? err.message : String(err);
      return {
        status: copied ? "copied" : "error",
        message: copied ? `会话创建失败（${reason}），已复制提问提示词` : `会话创建失败：${reason}`,
        prompt,
      };
    }
  }

  if (targetSessionId && options.sendChatMessage) {
    try {
      await raceWithTimeout(
        options.sendChatMessage(targetSessionId, prompt, makeClientToken()),
        timeoutMs,
        "发送提问",
      );
      if (options.refreshMessages) {
        void options.refreshMessages(targetSessionId).catch(() => {});
      }
      return {
        status: "sent",
        message: "已发送到 OpenResearch 对话",
        prompt,
        sessionId: targetSessionId,
        projectId: targetProjectId || undefined,
      };
    } catch (err) {
      const copied = await fallbackCopy(prompt);
      const reason = err instanceof Error ? err.message : String(err);
      return {
        status: copied ? "copied" : "error",
        message: copied ? `发送失败（${reason}），已自动复制提问提示词` : `发送失败：${reason}`,
        prompt,
      };
    }
  }

  const copied = await fallbackCopy(prompt);
  return {
    status: copied ? "copied" : "error",
    message: copied
      ? "当前未绑定对话，已复制带文献上下文的提问提示词"
      : "当前未绑定对话，且剪贴板不可用，请手动复制提示词",
    prompt,
  };
}

export interface PaperQuickAskWidgetProps {
  paperTitle: string;
  arxivId?: string;
  currentPage?: number;
  selectedExcerpt?: PaperPdfSelection | null;
  overviewMarkdown?: string;
  sessionId?: string | null;
  projectId?: string | null;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onClearSelection?: () => void;
  onSessionCreated?: (session: PaperQuickAskSessionRef) => void;
  onDispatchOverride?: (payload: PaperQuickAskPayload) => Promise<PaperQuickAskDeliveryResult>;
  workspaceOverride?: Pick<Workspace, "call" | "api" | "queries">;
}

export function PaperQuickAskWidget({
  paperTitle,
  arxivId = "",
  currentPage,
  selectedExcerpt = null,
  overviewMarkdown = "",
  sessionId,
  projectId,
  open: controlledOpen,
  onOpenChange,
  onClearSelection,
  onSessionCreated,
  onDispatchOverride,
  workspaceOverride,
}: PaperQuickAskWidgetProps) {
  const workspace = useWorkspace();
  const activeWorkspace = workspaceOverride ?? workspace;
  const host = useContext(NotesHostContext);
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const isOpen = controlledOpen ?? uncontrolledOpen;
  const setOpen = useCallback(
    (next: boolean) => {
      if (controlledOpen === undefined) setUncontrolledOpen(next);
      onOpenChange?.(next);
    },
    [controlledOpen, onOpenChange],
  );

  const [question, setQuestion] = useState("");
  const [sending, setSending] = useState(false);
  const [delivery, setDelivery] = useState<PaperQuickAskDeliveryResult | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const popoverId = useId();

  useEffect(() => {
    if (!isOpen) return undefined;
    const raf = window.requestAnimationFrame(() => inputRef.current?.focus());
    return () => window.cancelAnimationFrame(raf);
  }, [isOpen]);

  const embeddedBranch = useMemo(
    () => (host.currentNoteId ? host.getEmbeddedBranch?.(host.currentNoteId) : undefined),
    [host],
  );

  const resolvedSessionId = (sessionId ?? "").trim() || embeddedBranch?.sessionId || host.currentSessionId || "";
  const resolvedProjectId = (projectId ?? "").trim() || embeddedBranch?.projectId || host.currentProjectId || "";
  const overviewSnippet = useMemo(() => paperOverviewExcerpt(overviewMarkdown, 180), [overviewMarkdown]);

  const submitQuestion = useCallback(
    async (rawQuestion: string) => {
      const cleaned = rawQuestion.trim();
      if (!cleaned || sending) return;
      const payload: PaperQuickAskPayload = {
        paperTitle: paperTitle.trim() || (arxivId ? `arXiv:${arxivId}` : "当前文献"),
        arxivId: arxivId.trim() || undefined,
        currentPage: selectedExcerpt?.page ?? currentPage,
        endPage: selectedExcerpt?.endPage,
        selectedExcerpt: selectedExcerpt?.text,
        overviewSnippet: overviewSnippet || undefined,
        question: cleaned,
      };
      setSending(true);
      setDelivery(null);
      try {
        const result = onDispatchOverride
          ? await onDispatchOverride(payload)
          : await dispatchPaperQuickAsk({
              payload,
              sessionId: resolvedSessionId || null,
              projectId: resolvedProjectId || null,
              preferredHarness: host.preferredHarness,
              preferredModel: host.preferredModel,
              createSession: (pid, harness, model) =>
                createChatSession(activeWorkspace, pid, harness, { model: model ?? undefined }),
              sendChatMessage: (sid, text, token) => activeWorkspace.api.sendChatMessage(sid, text, token, {}),
              refreshMessages: (sid) => activeWorkspace.queries.refreshChatMessages(sid),
              onSessionCreated,
              copyFallback: (text) => copyToClipboard(text, "已复制带文献上下文的提问提示词"),
            });
        setDelivery(result);
        if (result.status === "sent") {
          setQuestion("");
          onClearSelection?.();
          showAlert(result.message, "success");
        } else if (result.status === "copied") {
          setQuestion("");
          showAlert(result.message, "info");
        } else {
          showAlert(result.message, "error");
        }
      } finally {
        setSending(false);
      }
    },
    [
      activeWorkspace,
      arxivId,
      currentPage,
      host.preferredHarness,
      host.preferredModel,
      onClearSelection,
      onDispatchOverride,
      onSessionCreated,
      overviewSnippet,
      paperTitle,
      resolvedProjectId,
      resolvedSessionId,
      selectedExcerpt,
      sending,
    ],
  );

  const pageBadge = selectedExcerpt
    ? formatPdfPageTag(selectedExcerpt.page, selectedExcerpt.endPage)
    : currentPage !== undefined && currentPage >= 1
      ? formatPdfPageTag(currentPage)
      : "";

  return (
    <div
      data-paper-quick-ask
      onMouseDown={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key === "Escape" && isOpen) {
          e.preventDefault();
          e.stopPropagation();
          setOpen(false);
        } else if (isOpen) {
          e.stopPropagation();
        }
      }}
      className="pointer-events-none absolute end-3 bottom-3 z-40 flex flex-col items-end gap-2"
    >
      {isOpen && (
        <div
          id={popoverId}
          role="dialog"
          aria-label="问 OpenResearch"
          data-paper-quick-ask-popover
          className="pointer-events-auto flex w-[min(360px,calc(100vw-2rem))] max-w-full flex-col gap-2 rounded-xl border border-border bg-background/98 p-3 text-xs text-text shadow-popover backdrop-blur-xs"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-1.5">
              <span className="grid size-5 shrink-0 place-items-center rounded-md bg-accent-blue-subtle text-accent-blue-strong">
                <Sparkles size={11.5} />
              </span>
              <span className="shrink-0 font-semibold text-text">问 OpenResearch</span>
              {pageBadge && (
                <span className="shrink-0 rounded bg-surface px-1.5 py-0.5 font-mono text-2xs text-subtext">
                  {pageBadge}
                </span>
              )}
            </div>
            <button
              type="button"
              aria-label="关闭快速提问"
              onClick={() => setOpen(false)}
              className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-muted hover:bg-surface hover:text-text"
            >
              <X size={12} />
            </button>
          </div>

          <div className="flex items-center gap-1.5 truncate text-2xs text-muted">
            <span className="truncate font-medium text-subtext" title={paperTitle}>{paperTitle}</span>
            {arxivId && <span className="shrink-0 font-mono">arXiv:{arxivId}</span>}
          </div>

          {selectedExcerpt && (
            <div
              data-paper-quick-ask-excerpt
              className="flex items-start justify-between gap-1.5 rounded-lg border border-accent-blue-border bg-accent-blue-subtle/60 px-2 py-1.5 text-2xs text-text"
            >
              <div className="min-w-0 flex-1">
                <span className="me-1 font-mono font-semibold text-accent-blue-strong">
                  {formatPdfPageTag(selectedExcerpt.page, selectedExcerpt.endPage)}
                </span>
                <span className="line-clamp-2 leading-relaxed">{selectedExcerpt.text}</span>
              </div>
              {onClearSelection && (
                <button
                  type="button"
                  aria-label="清除选中摘录"
                  onClick={onClearSelection}
                  className="grid size-4 shrink-0 cursor-pointer place-items-center rounded text-muted hover:bg-background hover:text-text"
                >
                  <X size={10} />
                </button>
              )}
            </div>
          )}

          <div className="flex flex-wrap gap-1.5" role="group" aria-label="研究预设问题">
            {PAPER_QUICK_ASK_PRESETS.map((preset) => (
              <button
                key={preset.id}
                type="button"
                disabled={sending}
                data-paper-quick-ask-chip={preset.id}
                onClick={() => { void submitQuestion(preset.prompt); }}
                className="cursor-pointer rounded-full border border-border-variant bg-surface/70 px-2.5 py-1 text-2xs font-medium text-subtext transition-colors hover:border-border hover:bg-surface hover:text-text disabled:opacity-50"
              >
                {preset.label}
              </button>
            ))}
          </div>

          <form
            onSubmit={(e) => {
              e.preventDefault();
              void submitQuestion(question);
            }}
            className="flex items-center gap-1.5 rounded-lg border border-border-variant bg-surface/45 px-2.5 py-1.5 focus-within:border-border focus-within:bg-background"
          >
            <input
              ref={inputRef}
              value={question}
              disabled={sending}
              aria-label="输入关于本文的问题"
              onChange={(e) => setQuestion(e.currentTarget.value)}
              placeholder={
                selectedExcerpt
                  ? `针对 ${formatPdfPageTag(selectedExcerpt.page, selectedExcerpt.endPage)} 选区提问…`
                  : "输入自定义问题，回车发送给 OpenResearch…"
              }
              className="orx-ghost-input min-w-0 flex-1 text-xs text-text placeholder:text-muted"
            />
            <button
              type="submit"
              disabled={sending || !question.trim()}
              aria-label="发送给 OpenResearch"
              data-paper-quick-ask-send
              className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md bg-text px-2 text-2xs font-medium text-background hover:opacity-90 disabled:opacity-40"
            >
              {sending ? <Loader2 size={11} className="motion-safe:animate-spin" /> : <CornerDownLeft size={10.5} />}
              <span>发送</span>
            </button>
          </form>

          {delivery && (
            <div
              role="status"
              aria-live="polite"
              data-paper-quick-ask-status={delivery.status}
              className={`flex items-center justify-between gap-2 rounded-lg border px-2 py-1.5 text-2xs ${
                delivery.status === "sent"
                  ? "border-accent-green-border bg-accent-green-subtle/60 text-ink-green"
                  : delivery.status === "copied"
                    ? "border-accent-blue-border bg-accent-blue-subtle/60 text-accent-blue-strong"
                    : "border-accent-red-border bg-accent-red-subtle/60 text-ink-red"
              }`}
            >
              <span className="inline-flex min-w-0 items-center gap-1">
                {delivery.status === "sent" ? <Check size={11} className="shrink-0" /> : <Copy size={11} className="shrink-0" />}
                <span className="truncate">{delivery.message}</span>
              </span>
              {delivery.status === "sent" && delivery.sessionId && host.onOpenSession && (
                <button
                  type="button"
                  onClick={() => host.onOpenSession?.(delivery.sessionId ?? "", delivery.projectId)}
                  className="inline-flex shrink-0 cursor-pointer items-center gap-0.5 font-medium underline-offset-2 hover:underline"
                >
                  <span>查看</span>
                  <ExternalLink size={10} />
                </button>
              )}
            </div>
          )}
        </div>
      )}

      <button
        type="button"
        data-paper-quick-ask-trigger
        aria-expanded={isOpen}
        aria-haspopup="dialog"
        aria-controls={isOpen ? popoverId : undefined}
        onClick={() => setOpen(!isOpen)}
        className={`pointer-events-auto inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-full border px-3 text-xs font-medium shadow-popover transition-colors ${
          isOpen
            ? "border-border-strong bg-text text-background"
            : "border-border bg-background/95 text-text hover:border-border-strong hover:bg-surface"
        }`}
      >
        <Sparkles size={13} className={isOpen ? "text-background" : "text-accent-blue-strong"} />
        <span>问 OpenResearch</span>
        {selectedExcerpt && (
          <span
            aria-label="已附带选区"
            className={`size-1.5 rounded-full ${isOpen ? "bg-background" : "bg-accent-blue"}`}
          />
        )}
      </button>
    </div>
  );
}
