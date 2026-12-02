import { memo, useState } from "react";
import { useWorkspace } from "../../workspace";
import { AgentMessageCard } from "../AgentMessageCard";
import { LOCAL_PREFIX, SHELL_TOOL } from "../../queries/chatState";
import { m } from "../../paraglide/messages.js";
import { copyToClipboard } from "../../clipboard";
import { useLocale } from "../../locale";
import { ArrowRightLeft, ChevronLeft, ChevronRight, Copy, Link, Pencil, SquareTerminal } from "lucide-react";
import {
  fmtNumber,
  modelLabel,
  type ChatMessage,
  type ChatPart,
  type OrxSource,
  type HarnessId,
  type PromptAnswer,
  type SkillInfo,
} from "../../api";
import { getLocale } from "../../paraglide/runtime.js";
import {
  splitResponseParts,
  splitResponseTurn,
  partIsVisible,
  responseText,
  type QuestionReplies,
} from "../../chatRendering";
import { isPictureType, PICTURE_FILE, withoutAttachmentTokens, type ComposerAnnotation } from "../../composerStash";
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

/** Whether a message renders anything once resolved-permission cards vanish —
 * a bridge permission card rides its own message, so resolving it leaves the
 * message empty and it must drop out of the transcript entirely. */
export function messageHasVisibleContent(m: ChatMessage, activePermissionId?: string | null): boolean {
  if (m.role === "user") return true;
  return m.parts.some((part) => partIsVisible(part, activePermissionId));
}

/** Memoized: streaming re-broadcasts the whole updated message up to ~13x/sec, and
 * `upsertMessage` preserves object identity for every untouched message — so
 * only the message actually being streamed re-renders (and re-parses its
 * markdown/KaTeX), not the entire transcript. Callback props must stay
 * referentially stable for this to hold (see the useCallback/useMemo wiring
 * in ChatPanel). `Transcript` adds a second boundary for the other hot
 * path — composer keystrokes re-render ChatPanel itself, and the transcript
 * memo stops those from touching the rows at all. */
/** Resolve an `image` (attachment) part into what the transcript renders: a
 * source URL, whether it's an image (inline image vs file chip), and a name. */
function attachmentPartView(p: ChatPart, chatAttachmentUrl: (name: string) => string): { src: string; isImage: boolean; name: string } {
  const raw = p.text ?? "";
  const src = raw.startsWith("data:") ? raw : chatAttachmentUrl(raw);
  // Server file names are `<id>/<name>`, or `att-<uuid>__<name>` from earlier
  // versions; optimistic parts carry the real name on the part instead (no server file yet).
  const leaf = raw.slice(raw.lastIndexOf("/") + 1);
  const derived = raw.startsWith("data:")
    ? ""
    : raw.includes("/") || !leaf.includes("__")
      ? leaf
      : leaf.slice(leaf.indexOf("__") + 2);
  const name = p.name || derived || "attachment";
  const isImage = raw.startsWith("data:")
    ? isPictureType(raw.slice("data:".length, raw.indexOf(";")))
    : PICTURE_FILE.test(raw);
  return { src, isImage, name };
}

/** Where a chat moved to another agent, its model named as the picker names it. */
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

/** The pager stays visible once a prompt has more than one version — hiding it
 * would leave no sign that the other versions exist. */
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
  /** The ref Copy link puts on the clipboard, once the message is saved. */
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
  onFork,
  onSelectFork,
  expansionState,
  revealNonce,
  revealPartId,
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
  onRespond?: (answer: PromptAnswer) => Promise<boolean>;
  /** Open a plan's full markdown in the right pane (plan cards/strip). */
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
  /** Open a sub-agent's transcript in the right pane (spawn-row "view"). */
  onOpenSubagent?: OpenSubagent;
  busy?: boolean;
  recoveringTurnId?: string | null;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
  /** Known slash-skills, for rendering a `/name` token as a command chip. */
  skills?: SkillInfo[];
  predictTextTail?: boolean;
  /** Set only on a user message, the one bearer of the fork controls. */
  forkCount?: number;
  forkIndex?: number;
  forkPrevId?: string;
  forkNextId?: string;
  forkDisabled: boolean;
  /** Paging between forks is a read-only pointer move, so it stays available
   * when editing does not (an unavailable harness still has branches to read). */
  branchDisabled: boolean;
  onFork: (messageId: string, text: string) => void;
  onSelectFork: (leafId: string) => void;
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  /** Only the tool group and error detail holding this part open on reveal. */
  revealPartId?: string;
}) => {
  const { chatAttachmentUrl } = useWorkspace().api;
  useLocale();
  // Editing re-asks as a new fork rather than rewriting history, so the original
  // stays reachable through the pager.
  const [editDraft, setEditDraft] = useState<string | null>(null);
  const shell = shellExchangePart(message);
  if (shell) return <ShellExchangeCard part={shell} />;
  const providerSwitch = message.parts.find((part) => part.tool === "provider_switch");
  if (providerSwitch) return <SwitchNotice part={providerSwitch} />;
  if (message.role === "user") {
    const sent = message.parts.filter((part): part is ChatPart & { orx: OrxSource } => Boolean(part.orx));
    if (sent.length > 0) {
      return (
        <div className="msg-agent-group flex flex-col items-start gap-2">
          {sent.map((part) => (
            <AgentMessageCard
              key={part.id}
              part={part}
              runExperimentName={runExperimentName}
              onOpenFile={onOpenFile}
              onOpenRun={onOpenRun}
            />
          ))}
        </div>
      );
    }
    const text = replies?.textById.get(message.id) ?? message.parts
      .filter((p) => p.type === "text")
      .map((p) => p.text ?? "")
      .join("\n");
    // Known `/command` tokens render as the chips the composer showed, where
    // they were typed. Unknown commands (or skills removed since) stay plain text.
    const isCommand = (name: string) => !!skills?.some((s) => s.name === canonicalSkillName(name));
    // Optimistic parts carry a data URL; server parts carry a file name.
    const attachments = message.parts
      .filter((p) => p.type === "image" && p.text)
      .map((part) => attachmentPartView(part, chatAttachmentUrl));
    // The agent reads where each attachment sits; the bubble shows the attachments themselves instead.
    const shownText = attachments.length > 0 ? withoutAttachmentTokens(text) : text;
    const images = attachments.filter((a) => a.isImage);
    const files = attachments.filter((a) => !a.isImage);
    const annotations: ComposerAnnotation[] = message.parts
      .filter((part) => part.type === "annotation" && part.text)
      .map((part) => ({
        id: part.id,
        text: part.text ?? "",
      }));
    if (editDraft !== null) {
      const submit = () => {
        const next = editDraft.trim();
        // Closing the editor on a send that cannot run would drop the edit with
        // nothing to show for it.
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
          {files.length > 0 && (
            <div className="msg-files flex flex-wrap gap-1.5 mt-2 first:mt-0">
              {files.map((a, i) => (
                <a key={i} className={`msg-file no-underline [&:hover]:border-border-hover-strong ${FILE_CARD_CLASS}`} title={a.name} href={a.src} target="_blank" rel="noreferrer">
                  <FileCardContent name={a.name} />
                </a>
              ))}
            </div>
          )}
        </div>
        {forkCount === undefined ? message.id.startsWith(LOCAL_PREFIX) && (
          // Holds the controls' row so the server's copy of a just-sent message moves nothing below it.
          <div aria-hidden="true" className="h-7" />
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
  let latestResponse = sent.length - 1;
  while (latestResponse > 0 && !startsTurn(sent[latestResponse])) latestResponse--;
  const turns = responseTurns.map((turn) => turn.message);
  const response = splitResponseParts(turns, predictTextTail, replies);
  const predictingAnswer = predictTextTail && response.answerMessageId === message.id;
  const copyText = predictingAnswer && !message.completedAt ? "" : responseText({ ...message, parts: response.answer });
  const answerRef = messageRef(response.answerMessageId ?? message.id);
  return (
    <div className="msg-assistant group/turn text-base leading-relaxed text-text min-w-0">
      {turns.length > 0 && <AssistantTurn messages={turns} response={response} options={{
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
      {copyText && (
        <div className="mt-2 flex justify-end opacity-0 transition-opacity duration-80 ease-standard group-hover/turn:opacity-100 group-focus-within/turn:opacity-100">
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
      )}
    </div>
  );
});

const TURN_MARKER_TOOLS = new Set(["provider_switch", "compacted"]);

/** Whether `message` belongs to a turn that takes an earlier failed turn's place: shell
 * exchanges, local send errors, agent switches, compactions and standalone approvals start none. */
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

/** A composer `!` command and what it printed: the user's own shell run, shown
 * where it happened on the branch. */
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
