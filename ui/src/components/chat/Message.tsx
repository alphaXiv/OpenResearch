import { memo, useState, useSyncExternalStore } from "react";
import { useWorkspace } from "../../workspace";
import { AgentMessageCards } from "../AgentMessageCard";
import { LOCAL_PREFIX, SHELL_TOOL } from "../../queries/chatState";
import { m } from "../../paraglide/messages.js";
import { copyToClipboard } from "../../clipboard";
import { fmtBytes, ltr } from "../../i18n";
import { useLocale } from "../../locale";
import { ArrowRightLeft, ChevronLeft, ChevronRight, Copy, GitBranch, Link, Pencil, Play, SquareTerminal } from "lucide-react";
import { fmtNumber, modelLabel, type ChatMessage, type ChatPart, type HarnessId, type SkillInfo } from "../../api";
import type { OrxSource, RespondReq } from "../../api.gen";
import { getLocale } from "../../paraglide/runtime.js";
import {
  splitResponseParts,
  splitResponseTurn,
  partIsVisible,
  type QuestionReplies,
  responseText,
} from "../../chatRendering";
import {
  AUDIO_FILE,
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  PDF_FILE,
  PICTURE_FILE,
  VIDEO_FILE,
  withoutAttachmentTokens,
  type ComposerAnnotation,
} from "../../composerStash";
import { AttachmentModal } from "../AttachmentModal";
import type { MediaPreviewKind } from "../MediaPreview";
import { mediaUnavailable } from "../MediaUnavailable";
import { inputString } from "../../worklog/activity";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "../../worklog/ActivityLabel";
import { FILE_CARD_CLASS, FileCardContent } from "../FileTypeIcon";
import { ImageMenu } from "../ImageMenu";
import { messageRef } from "../../agentMessages";
import { MessageWithChips } from "../SkillChips";
import { useModelName } from "../pickerAgents";
import { canonicalSkillName } from "../../composerCommands";
import type { TabOpenIntent } from "../../tabPreview";
import { Button, IconButton, Tooltip } from "../ui";
import { AnnotationsPopover } from "./Annotations";
import {
  TOOL_OUTPUT_CLASS_NAME,
  cleanToolError,
  TurnStatusRow,
  type OpenSubagent,
  type FailureActions,
} from "./ToolRows";
import { PROMPT_ACTIONS_CLASS_NAME } from "./PromptCard";
import { USER_MESSAGE_BUBBLE_CLASS_NAME, AssistantTurn } from "./AssistantTurn";

export function messageHasVisibleContent(m: ChatMessage, activePermissionId?: string | null): boolean {
  if (m.role === "user") return true;
  return m.parts.some((part) => partIsVisible(part, activePermissionId));
}

type SentAttachmentView = {
  src: string;
  kind: MediaPreviewKind | "file";
  name: string;
};

function attachmentPartView(p: ChatPart, chatAttachmentUrl: (name: string) => string): SentAttachmentView {
  const raw = p.text ?? "";
  const isInline = raw.startsWith("data:") || raw.startsWith("blob:");
  const src = isInline ? raw : chatAttachmentUrl(raw);
  const leaf = raw.slice(raw.lastIndexOf("/") + 1);
  const derived = isInline
    ? ""
    : raw.includes("/") || !leaf.includes("__")
      ? leaf
      : leaf.slice(leaf.indexOf("__") + 2);
  const name = p.name || derived || "attachment";
  const mime = p.mediaType
    ?? (raw.startsWith("data:") ? raw.slice("data:".length, raw.indexOf(";")) : "");
  const kind: MediaPreviewKind | "file" =
    (mime ? isPictureType(mime) : false) || PICTURE_FILE.test(name) || (!isInline && PICTURE_FILE.test(raw))
      ? "image"
      : isVideoType(mime, name) || (!isInline && VIDEO_FILE.test(raw))
        ? "video"
        : isAudioType(mime, name) || (!isInline && AUDIO_FILE.test(raw))
          ? "audio"
          : isPdfType(mime, name) || (!isInline && PDF_FILE.test(raw))
            ? "pdf"
            : "file";
  return { src, kind, name };
}

function PendingUploadBar({ uploadIds }: { uploadIds: number[] }) {
  const { uploads } = useWorkspace().composers;
  useSyncExternalStore(uploads.subscribe, uploads.version, uploads.version);
  const status = uploads.summary(uploadIds);
  if (!status.uploading) return <div aria-hidden="true" className="h-7" />;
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
  const label = model && (modelName({ harness: harness as HarnessId, profile: inputString(input, "profile"), model }) ?? modelLabel(model));
  return (
    <div role="status" data-provider-switch className="flex items-center gap-2 py-2 text-sm text-subtext">
      <ArrowRightLeft size={16} className="shrink-0" aria-hidden="true" />
      <span className="min-w-0 wrap-anywhere">{label ? m.chat_switched_agent({ agent: name, model: label }) : m.chat_switched_agent_only({ agent: name })}</span>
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
        <time dateTime={sentAt.toISOString()} className="text-xs text-subtext tabular-nums me-2">
          {sentAt.toLocaleTimeString(getLocale(), { hour: "numeric", minute: "2-digit" })}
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
  onResearchBranch,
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
  onResearchBranch?: (messageId: string) => void;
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
  const [previewingAttachment, setPreviewingAttachment] = useState<{
    src: string;
    name: string;
    kind: MediaPreviewKind;
  } | null>(null);
  const shell = shellExchangePart(message);
  if (shell) return <ShellExchangeCard part={shell} />;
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
    const inlineVideo = !mediaUnavailable();
    const images = attachments.filter((a) => a.kind === "image");
    const videos = inlineVideo ? attachments.filter((a) => a.kind === "video") : [];
    const files = attachments.filter((a) => a.kind !== "image" && (!inlineVideo || a.kind !== "video"));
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
          {images.length > 0 && (
            <div className="msg-images flex flex-wrap gap-1.5 mt-2 first:mt-0 [&_img]:max-w-55 [&_img]:max-h-40 [&_img]:border [&_img]:border-border-variant [&_img]:rounded-xs [&_img]:block">
              {images.map((a, i) => (
                <ImageMenu key={i} src={a.src} name={a.name}>
                  <a href={a.src} target="_blank" rel="noreferrer">
                    <img src={a.src} alt={a.name} />
                  </a>
                </ImageMenu>
              ))}
            </div>
          )}
          {videos.length > 0 && (
            <div className="msg-videos flex flex-wrap gap-1.5 mt-2 first:mt-0">
              {videos.map((a, i) => (
                <button
                  key={i}
                  type="button"
                  aria-label={m.run_media_open({ name: ltr(a.name) })}
                  onClick={() => setPreviewingAttachment({ src: a.src, name: a.name, kind: "video" })}
                  className="group relative block max-w-72 cursor-pointer overflow-hidden rounded-xs border border-border-variant bg-canvas p-0 text-start focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
                >
                  <video
                    src={a.src}
                    preload="metadata"
                    muted
                    playsInline
                    className="block max-h-48 max-w-72 object-contain"
                  />
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-0 flex items-center justify-center bg-modal-backdrop-light opacity-90 motion-safe:transition-opacity motion-safe:duration-120 motion-safe:ease-standard group-hover:opacity-100"
                  >
                    <span className="flex size-9 items-center justify-center rounded-full bg-background/90 text-text shadow-control">
                      <Play size={16} className="ms-0.5 fill-current" />
                    </span>
                  </span>
                </button>
              ))}
            </div>
          )}
          {files.length > 0 && (
            <div className="msg-files flex flex-wrap gap-1.5 mt-2 first:mt-0">
              {files.map((a, i) => {
                const { kind } = a;
                return kind === "file" ? (
                  <a
                    key={i}
                    href={a.src}
                    target="_blank"
                    rel="noreferrer"
                    className={`msg-file text-inherit no-underline [&:hover]:border-border-hover-strong ${FILE_CARD_CLASS}`}
                    title={a.name}
                  >
                    <FileCardContent name={a.name} />
                  </a>
                ) : (
                  <button
                    key={i}
                    type="button"
                    className={`msg-file cursor-pointer text-start [&:hover]:border-border-hover-strong focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2 ${FILE_CARD_CLASS}`}
                    title={a.name}
                    aria-label={m.run_media_open({ name: ltr(a.name) })}
                    onClick={() => setPreviewingAttachment({ src: a.src, name: a.name, kind })}
                  >
                    <FileCardContent name={a.name} />
                  </button>
                );
              })}
            </div>
          )}
        </div>
        {previewingAttachment && (
          <AttachmentModal
            sent={{
              url: previewingAttachment.src,
              name: previewingAttachment.name,
              mediaKind: previewingAttachment.kind,
            }}
            onClose={() => setPreviewingAttachment(null)}
          />
        )}
        {forkCount === undefined ? message.id.startsWith(LOCAL_PREFIX) && (
          message.uploadIds?.length
            ? <PendingUploadBar uploadIds={message.uploadIds} />
            : <div aria-hidden="true" className="h-7" />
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
  const latestResponse = latestTurnIndex(sent);
  const turns = responseTurns.map((turn) => turn.message);
  const response = splitResponseParts(turns, predictTextTail, replies);
  const asking = response.answer.some((part) => part.type === "prompt" && !part.prompt?.resolved);
  const steered = turns.some((turn) => turn.parts.some((part) => part.type === "steer" && !part.orx));
  const foldAnswer = checkinAt !== undefined && !asking && !steered && response.answer.some((part) => partIsVisible(part, activePermissionId));
  const predictingAnswer = predictTextTail && response.answerMessageId === message.id;
  const copyText = predictingAnswer && !message.completedAt ? "" : responseText({ ...message, parts: response.answer });
  const answerRef = messageRef(response.answerMessageId ?? message.id);
  const copyRow = copyText && (
    <div className="mt-2 flex justify-end opacity-0 transition-opacity duration-80 ease-standard group-hover/turn:opacity-100 group-focus-within/turn:opacity-100">
      {onResearchBranch && sent.some((turn) => turn.id === (response.answerMessageId ?? message.id) && turn.completedAt) && (
        <Tooltip interactive content={m.research_create()}>
          <IconButton size="small" aria-label={m.research_create()} onClick={() => onResearchBranch(response.answerMessageId ?? message.id)}>
            <GitBranch size={14} />
          </IconButton>
        </Tooltip>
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
        predictTextTail,
      }} />}
      {responseTurns.map(({ message: turn, turnStatus, usageLimit, temporaryApiError }, index) => turnStatus && (
        <TurnStatusRow
          key={turn.id}
          part={turnStatus}
          usageLimited={Boolean(usageLimit)}
          temporaryApiError={temporaryApiError}
          busy={busy}
          recovering={recoveringTurnId === turnStatus.state?.input?.turnId}
          onRecover={index === latestResponse ? onRecover : undefined}
          failure={index === latestResponse ? failure : undefined}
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

function ShellExchangeCard({ part }: { part: ChatPart }) {
  const { state } = part;
  const command = inputString(state?.input ?? {}, "command") ?? "";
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
            {output.slice(0, 20000)}
          </div>
        )}
        {footer && (
          <div className={`mt-1.5 text-xs ${failed ? "text-accent-red" : "text-muted"}`}>{footer}</div>
        )}
      </div>
    </div>
  );
}
