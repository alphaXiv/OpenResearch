import { memo, useEffect, useState, useSyncExternalStore } from "react";
import { useWorkspace } from "../../workspace";
import { AgentMessageCards } from "../AgentMessageCard";
import { LOCAL_PREFIX, SHELL_TOOL } from "../../queries/chatState";
import { m } from "../../paraglide/messages.js";
import { copyToClipboard } from "../../clipboard";
import { fmtBytes } from "../../i18n";
import { useLocale } from "../../locale";
import { ArrowRightLeft, ChevronLeft, ChevronRight, Copy, Link, Pencil, SquareTerminal } from "lucide-react";
import { fmtNumber, modelLabel, type ChatMessage, type ChatPart, type SkillInfo } from "../../api";
import type { OrxSource, RespondReq } from "../../api.gen";
import {
  splitResponseParts,
  splitResponseTurn,
  partIsVisible,
  type QuestionReplies,
  responseText,
} from "../../chatRendering";
import {
  withoutAttachmentTokens,
  type ComposerAnnotation,
} from "../../composerStash";
import { inputString } from "../../worklog/activity";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "../../worklog/ActivityLabel";
import { messageRef } from "../../agentMessages";
import { MessageWithChips } from "../SkillChips";
import { useModelName } from "../pickerAgents";
import { canonicalSkillName } from "../../composerCommands";
import type { TabOpenIntent } from "../../tabPreview";
import type { DelegateRow } from "../../delegates";
import { Button, IconButton, Tooltip } from "../ui";
import { AnnotationsPopover } from "./Annotations";
import { hoverStamp, useTodayMs } from "../../chatDates";
import {
  TOOL_OUTPUT_CLASS_NAME,
  cleanToolError,
  TurnStatusRow,
  type OpenSubagent,
  type FailureActions,
} from "./ToolRows";
import { PROMPT_ACTIONS_CLASS_NAME } from "./PromptCard";
import { USER_MESSAGE_BUBBLE_CLASS_NAME, AssistantTurn } from "./AssistantTurn";
import { AttachmentGallery, attachmentPartView } from "./MessageAttachments";

export function messageHasVisibleContent(m: ChatMessage, activePermissionId?: string | null): boolean {
  if (m.role === "user") return true;
  return m.parts.some((part) => partIsVisible(part, activePermissionId));
}

function PendingSendStatus({ message }: { message: ChatMessage }) {
  const { uploads } = useWorkspace().composers;
  useSyncExternalStore(uploads.subscribe, uploads.version, uploads.version);
  const [showSending, setShowSending] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setShowSending(true), message.createdAt + 1_000 - Date.now());
    return () => window.clearTimeout(timer);
  }, [message.createdAt]);

  const status = uploads.summary(message.uploadIds ?? []);
  if (!status.uploading) {
    return <div role="status" className="h-7 pe-1 pt-1 text-xs text-subtext">{showSending && m.chat_sending()}</div>;
  }
  const progressText = status.finishing
    ? m.chat_upload_finishing()
    : status.count > 1
      ? m.chat_upload_progress_files({
          count: fmtNumber(status.count),
          percent: fmtNumber(status.percent),
          loaded: fmtBytes(status.loaded),
          total: fmtBytes(status.total),
        })
      : m.chat_upload_progress({
          percent: fmtNumber(status.percent),
          loaded: fmtBytes(status.loaded),
          total: fmtBytes(status.total),
        });
  return (
    <div className="flex h-7 items-start justify-end pt-1 pe-1">
      <Tooltip interactive content={progressText}>
        <div
          role="progressbar"
          tabIndex={0}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={status.percent}
          aria-label={progressText}
          data-upload-progress-bar=""
          className="flex min-h-6 cursor-default items-center rounded-sm px-0.5 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
        >
          <div className="h-1.5 w-18 overflow-hidden rounded-full bg-border">
            <div
              className="h-full rounded-full bg-accent-blue motion-safe:transition-[width] motion-safe:duration-120 motion-safe:ease-standard"
              style={{ width: `${Math.max(8, status.percent)}%` }}
            />
          </div>
        </div>
      </Tooltip>
    </div>
  );
}

function SwitchNotice({ part }: { part: ChatPart }) {
  const modelName = useModelName();
  const input = part.state?.input ?? {};
  const harness = inputString(input, "harness") ?? "";
  const name = inputString(input, "name") ?? harness;
  const model = inputString(input, "model");
  const label = model && (modelName({ harness, profile: inputString(input, "profile"), model }) ?? modelLabel(model));
  return (
    <div role="status" data-provider-switch className="flex items-center gap-2 py-2 text-sm text-subtext">
      <ArrowRightLeft size={16} className="shrink-0" aria-hidden="true" />
      <span className="min-w-0 wrap-anywhere">{label ? m.chat_switched_agent({ agent: name, model: label }) : m.chat_switched_agent_only({ agent: name })}</span>
    </div>
  );
}

function AssistantCopyRow({
  copyText,
  answerRef,
  replyStamp,
}: {
  copyText: string;
  answerRef?: string;
  replyStamp?: number;
}) {
  const now = useTodayMs();
  const repliedAt = replyStamp ? new Date(replyStamp) : null;
  const validReplyTime = repliedAt && !Number.isNaN(repliedAt.getTime()) ? repliedAt : null;
  return (
    <div className="mt-2 flex items-center justify-end opacity-0 transition-opacity duration-80 ease-standard group-hover/turn:opacity-100 group-focus-within/turn:opacity-100">
      {validReplyTime && (
        <time dateTime={validReplyTime.toISOString()} className="text-xs text-subtext tabular-nums me-2 first-letter:uppercase">
          {hoverStamp(validReplyTime.getTime(), now)}
        </time>
      )}
      <Tooltip interactive content={m.chat_copy_response()}>
        <IconButton
          size="small"
          aria-label={m.chat_copy_response()}
          onClick={() => void copyToClipboard(copyText)}
        >
          <Copy size={14} />
        </IconButton>
      </Tooltip>
      {answerRef && (
        <Tooltip interactive content={m.chat_copy_message_link()}>
          <IconButton
            size="small"
            aria-label={m.chat_copy_message_link()}
            onClick={() => void copyToClipboard(answerRef)}
          >
            <Link size={14} />
          </IconButton>
        </Tooltip>
      )}
    </div>
  );
}

function ForkControls({
  text,
  createdAt,
  count,
  index,
  prevId,
  nextId,
  onSelect,
  pagerDisabled,
  onEdit,
  editDisabled,
  citeRef,
}: {
  text: string;
  createdAt: number;
  count: number;
  index: number;
  prevId?: string;
  nextId?: string;
  onSelect: (leafId: string) => void;
  pagerDisabled: boolean;
  onEdit: () => void;
  editDisabled: boolean;
  citeRef?: string;
}) {
  const many = count > 1;
  const sentAt = new Date(createdAt);
  const now = useTodayMs();
  const copy = () => { void copyToClipboard(text); };
  return (
    <div
      className={`fork-controls flex items-center gap-0.5 transition-opacity duration-80 ease-standard ${
        many ? "opacity-100" : "opacity-0 group-hover/turn:opacity-100 group-focus-within/turn:opacity-100"
        }`}
    >
      {many && (
        <>
          <Tooltip interactive content={m.chat_panel_previous_version()}>
            <IconButton size="small"
              aria-label={m.chat_panel_previous_version()}
              disabled={pagerDisabled || !prevId}
              onClick={() => prevId && onSelect(prevId)}
            >
              <ChevronLeft size={14} />
            </IconButton>
          </Tooltip>
          <span className="fork-count text-xs text-subtext tabular-nums select-none">
            {index + 1}/{count}
          </span>
          <Tooltip interactive content={m.chat_panel_next_version()}>
            <IconButton size="small"
              aria-label={m.chat_panel_next_version()}
              disabled={pagerDisabled || !nextId}
              onClick={() => nextId && onSelect(nextId)}
            >
              <ChevronRight size={14} />
            </IconButton>
          </Tooltip>
        </>
      )}
      <div className="flex items-center gap-0.5 opacity-0 group-hover/turn:opacity-100 group-focus-within/turn:opacity-100 transition-opacity duration-80 ease-standard">
        <time dateTime={sentAt.toISOString()} className="text-xs text-subtext tabular-nums me-2 first-letter:uppercase">
          {hoverStamp(sentAt.getTime(), now)}
        </time>
        <IconButton size="small" aria-label={m.md_copy()} disabled={!text} onClick={copy}>
          <Copy size={14} />
        </IconButton>
        {citeRef && (
          <Tooltip interactive content={m.chat_copy_message_link()}>
            <IconButton size="small" aria-label={m.chat_copy_message_link()} onClick={() => void copyToClipboard(citeRef)}>
              <Link size={14} />
            </IconButton>
          </Tooltip>
        )}
      </div>
      <Tooltip interactive content={m.chat_panel_edit_and_re_send()}>
        <IconButton size="small"
          aria-label={m.chat_panel_edit_and_re_send()}
          disabled={editDisabled}
          onClick={onEdit}
        >
          <Pencil size={14} />
        </IconButton>
      </Tooltip>
    </div>
  );
}

export const Message = memo(({
  message,
  responseMessages,
  replies,
  activePermissionId,
  pendingTailToolId,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
  onRespond,
  onOpenPlan,
  onOpenSubagent,
  delegatesAt,
  reviewer,
  reviewing,
  onOpenDelegate,
  busy = false,
  recoveringTurnId,
  onRecover,
  failure,
  skills,
  predictTextTail = false,
  forkCount,
  forkIndex = 0,
  forkPrevId,
  forkNextId,
  forkDisabled,
  branchDisabled,
  onFork,
  onSelectFork,
  expansionState,
  revealNonce,
  revealPartId,
  checkinAt,
  latestCheckin,
}: {
  message: ChatMessage;
  responseMessages?: ChatMessage[];
  replies?: QuestionReplies;
  activePermissionId: string | null;
  pendingTailToolId?: string | null;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onRespond?: (answer: RespondReq) => Promise<boolean>;
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
  onOpenSubagent?: OpenSubagent;
  delegatesAt?: ReadonlyMap<string, DelegateRow[]>;
  reviewer?: DelegateRow;
  reviewing?: boolean;
  onOpenDelegate?: (sessionId: string) => void;
  busy?: boolean;
  recoveringTurnId?: string | null;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
  skills?: SkillInfo[];
  predictTextTail?: boolean;
  forkCount?: number;
  forkIndex?: number;
  forkPrevId?: string;
  forkNextId?: string;
  forkDisabled: boolean;
  branchDisabled: boolean;
  onFork: (messageId: string, text: string) => void;
  onSelectFork: (leafId: string) => void;
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  revealPartId?: string;
  checkinAt?: number;
  latestCheckin?: boolean;
}) => {
  const { chatAttachmentUrl } = useWorkspace().api;
  useLocale();
  const [editDraft, setEditDraft] = useState<string | null>(null);
  const shell = shellExchangePart(message);
  if (shell) return <ShellExchangeCard part={shell} chatAttachmentUrl={chatAttachmentUrl} />;
  const providerSwitch = message.parts.find((part) => part.tool === "provider_switch");
  if (providerSwitch) return <SwitchNotice part={providerSwitch} />;
  if (message.role === "user") {
    const sent = message.parts.filter((part): part is ChatPart & { orx: OrxSource } => Boolean(part.orx));
    if (sent.length > 0) {
      return (
        <div className="msg-agent-group flex flex-col items-start gap-2">
          <AgentMessageCards
            parts={sent}
            messageCreatedAt={message.createdAt}
            runExperimentName={runExperimentName}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
            reviewer={reviewer}
            reviewing={reviewing}
            onOpenDelegate={onOpenDelegate}
          />
        </div>
      );
    }
    const text = replies?.textById.get(message.id) ?? message.parts
      .filter((p) => p.type === "text")
      .map((p) => p.text ?? "")
      .join("\n");
    const isCommand = (name: string) => !!skills?.some((s) => s.name === canonicalSkillName(name));
    const attachments = message.parts
      .filter((p) => p.type === "image" && p.text)
      .map((part) => attachmentPartView(part, chatAttachmentUrl));
    const shownText = attachments.length > 0 ? withoutAttachmentTokens(text) : text;
    const annotations: ComposerAnnotation[] = message.parts
      .filter((part) => part.type === "annotation" && part.text)
      .map((part) => ({
        id: part.id,
        text: part.text ?? "",
      }));
    if (editDraft !== null) {
      const submit = () => {
        const next = editDraft.trim();
        if (!next || forkDisabled) return;
        setEditDraft(null);
        onFork(message.id, next);
      };
      return (
        <div className="msg-user-group ms-auto self-end flex w-full max-w-[88%] flex-col items-end gap-1.5">
          <div className="msg-user-edit w-full flex flex-col rounded-lg border border-border bg-background shadow-control-subtle focus-within:border-focus-border">
            <textarea
              dir="auto"
              {...{ writingsuggestions: "false" }}
              className="w-full border-0 rounded-none bg-transparent pt-2.5 px-3 pb-1 text-base text-text resize-none outline-none field-sizing-content min-h-16 max-h-60"
              aria-label={m.chat_panel_edit_message()}
              value={editDraft}
              autoFocus
              onChange={(e) => setEditDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) {
                  e.stopPropagation();
                  return;
                }
                if (e.key === "Escape") {
                  e.stopPropagation();
                  e.preventDefault();
                  setEditDraft(null);
                } else if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  submit();
                }
              }}
            />
            <div className={`${PROMPT_ACTIONS_CLASS_NAME} justify-end pt-1.5 px-2 pb-2`}>
              <Button size="small" variant="ghost" onClick={() => setEditDraft(null)}>
                {m.chat_panel_cancel()}
              </Button>
              <Button
                size="small"
                variant="primary"
                onClick={submit}
                disabled={forkDisabled || !editDraft.trim()}
              >
                {m.chat_panel_send()}
              </Button>
            </div>
          </div>
        </div>
      );
    }
    return (
      <div className="msg-user-group group/turn ms-auto self-end flex max-w-[88%] flex-col items-end gap-1.5">
        {annotations.length > 0 && (
          <AnnotationsPopover annotations={annotations} variant="sent" />
        )}
        <div dir="auto" className={`msg-user max-w-full ${USER_MESSAGE_BUBBLE_CLASS_NAME} [&_.skill-chip]:align-baseline [&_.context-pill]:border-border [&_.context-pill]:bg-highlight [&_.context-pill:hover]:bg-border`}>
          {replies?.questionById.has(message.id) && <div className="mb-1 truncate text-subtext">{replies.questionById.get(message.id)}</div>}
          {shownText && <MessageWithChips text={shownText} isCommand={isCommand} />}
          <AttachmentGallery attachments={attachments} />
        </div>
        {forkCount === undefined ? message.id.startsWith(LOCAL_PREFIX) && (
          message.completedAt ? <div aria-hidden="true" className="h-7" /> : <PendingSendStatus message={message} />
        ) : (
          <ForkControls
            text={text}
            createdAt={message.createdAt}
            count={forkCount}
            index={forkIndex}
            prevId={forkPrevId}
            nextId={forkNextId}
            onSelect={onSelectFork}
            pagerDisabled={branchDisabled}
            onEdit={() => setEditDraft(text)}
            editDisabled={forkDisabled}
            citeRef={messageRef(message.id)}
          />
        )}
      </div>
    );
  }
  const responses = responseMessages ?? [message];
  const localErrors = responses.filter((turn) => turn.id.startsWith(`${LOCAL_PREFIX}senderr-`));
  const sent = responses.filter((turn) => !turn.id.startsWith(`${LOCAL_PREFIX}senderr-`));
  const responseTurns = sent.map(splitResponseTurn);
  const turns = responseTurns.map((turn) => turn.message);
  const response = splitResponseParts(turns, predictTextTail, replies);
  const asking = response.answer.some((part) => part.type === "prompt" && !part.prompt?.resolved);
  const steered = turns.some((turn) => turn.parts.some((part) => part.type === "steer" && !part.orx));
  const foldAnswer = checkinAt !== undefined && !asking && !steered && response.answer.some((part) => partIsVisible(part, activePermissionId));
  const predictingAnswer = predictTextTail && response.answerMessageId === message.id;
  const copyText = predictingAnswer && !message.completedAt ? "" : responseText({ ...message, parts: response.answer });
  const answerRef = messageRef(response.answerMessageId ?? message.id);
  const answerMessage = sent.find((turn) => turn.id === response.answerMessageId) ?? sent.at(-1) ?? message;
  const replyStamp = answerMessage.completedAt ?? answerMessage.createdAt;
  const copyRow = copyText && (
    <AssistantCopyRow copyText={copyText} answerRef={answerRef} replyStamp={replyStamp} />
  );

  return (
    <div className="msg-assistant group/turn text-base leading-relaxed text-text min-w-0">
      {turns.length > 0 && <AssistantTurn messages={turns} response={response} checkinAt={checkinAt} latestCheckin={latestCheckin} foldAnswer={foldAnswer} footer={foldAnswer ? copyRow : null} options={{
        replies,
        expansionState,
        revealNonce,
        revealPartId,
        activePermissionId,
        pendingTailToolId,
        onOpenFile,
        onOpenRun,
        onOpenSpawnedSession,
        runExperimentName,
        onOpenExperiment,
        experimentName,
        onRespond,
        onOpenPlan,
        onOpenSubagent,
        delegatesAt,
        onOpenDelegate,
        predictTextTail,
      }} />}
      {responseTurns.map(({ message: turn, turnStatus, usageLimit, temporaryApiError }) => turnStatus && (
        <TurnStatusRow
          key={turn.id}
          part={turnStatus}
          usageLimited={Boolean(usageLimit)}
          temporaryApiError={temporaryApiError}
          busy={busy}
          recovering={recoveringTurnId === turnStatus.state?.input?.turnId}
          onRecover={onRecover}
          failure={failure}
        />
      ))}
      {localErrors.map((turn) => (
        <div key={turn.id} role="alert" className="mt-4 whitespace-pre-wrap text-base text-accent-red">
          {cleanToolError(turn.parts[0]?.state?.error ?? "")}
        </div>
      ))}
      {!foldAnswer && copyRow}
    </div>
  );
});

const TURN_MARKER_TOOLS = new Set(["provider_switch", "compacted"]);

export function latestTurnIndex(messages: ChatMessage[]) {
  let index = messages.length - 1;
  while (index > 0 && !startsTurn(messages[index])) index--;
  return index;
}

export function startsTurn(message: ChatMessage) {
  if (message.id.startsWith(LOCAL_PREFIX)) return false;
  if (message.role === "user") return !shellExchangePart(message);
  return !message.parts.every((part) => (part.tool && TURN_MARKER_TOOLS.has(part.tool))
    || (part.type === "prompt" && part.prompt?.kind === "permission"));
}

export function shellExchangePart(message: ChatMessage): ChatPart | null {
  const part = message.parts.length === 1 ? message.parts[0] : undefined;
  return message.role === "user" && part?.type === "tool" && part.tool === SHELL_TOOL ? part : null;
}

function ShellExchangeCard({ part, chatAttachmentUrl }: { part: ChatPart; chatAttachmentUrl: (name: string) => string }) {
  const { state } = part;
  const command = inputString(state?.input ?? {}, "command") ?? "";
  const savedOutput = (state?.input?.outputFiles ?? [])
    .map((name) => attachmentPartView({ id: name, type: "image", text: name }, chatAttachmentUrl));
  const running = state?.status === "running";
  const failed = state?.status === "error";
  const exitCode = typeof state?.input?.exitCode === "number" ? state.input.exitCode : null;
  const output = [state?.output, state?.error].filter(Boolean).join("\n");
  const footer = running
    ? m.activity_running()
    : failed && exitCode !== null
      ? m.chat_bash_exit_code({ code: fmtNumber(exitCode) })
      : null;
  return (
    <div className="msg-shell ms-auto self-end flex w-full max-w-[88%] flex-col items-stretch gap-1.5">
      <div dir="ltr" className="max-w-full bg-panel rounded-2xl py-2.5 px-4 text-base">
        <div className="flex items-start gap-2 font-mono text-sm text-text whitespace-pre-wrap wrap-anywhere">
          <span className="sr-only">{m.chat_panel_bash()} </span>
          <SquareTerminal
            size={16}
            strokeWidth={1.5}
            className={`mt-0.5 shrink-0 ${failed ? "text-accent-red" : "text-muted"}`}
            aria-hidden="true"
          />
          <span>{command}</span>
        </div>
        {output && (
          <div className={`${TOOL_OUTPUT_CLASS_NAME} mt-2`}>
            {output}
          </div>
        )}
        <AttachmentGallery attachments={savedOutput} />
        {footer && (
          <div className={`mt-1.5 text-xs ${failed ? "text-accent-red" : "text-muted"}`}>{footer}</div>
        )}
      </div>
    </div>
  );
}
