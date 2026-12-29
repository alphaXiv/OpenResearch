import {
  Compass,
  MessageCircleQuestion,
  Reply,
  Sparkles,
} from "lucide-react";
import {
  Fragment,
  memo,
  type RefObject,
} from "react";
import {
  modelLabel,
  tidyModelName,
  type SwarmMember,
  type SwarmPost,
  type SwarmQuestion,
} from "@/api/api";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import type { TabOpenIntent } from "@/utils/tabPreview";
import type { OpenFile } from "@/components/files/FileReference";
import { ModelMark } from "@/components/settings/HarnessLogo";
import { Md } from "@/components/files/Md";
import { memberMentionChip } from "./MentionChip";
import { Button, IconButton, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { BrandMark } from "@/components/layout/Wordmark";
import { AgentShapeMark } from "./AgentShapeMark";
import { isBreakthrough, type SwarmPostJumpTarget } from "./SwarmBoardContext";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { useYouName, YouAvatar } from "./YouMark";

function formatClockHHMM(ts: number): string {
  return new Intl.DateTimeFormat(getLocale(), { hour: "2-digit", minute: "2-digit", hour12: false }).format(ts);
}

interface SwarmPostRowProps {
  post: SwarmPost;
  isFirstUnread: boolean;
  isHighlighted: boolean;
  unreadDividerRef?: RefObject<HTMLDivElement | null>;
  memberId?: string;
  memberName?: string;
  memberShape?: string;
  memberTone?: string;
  memberModel?: string;
  memberHarness?: SwarmMember["harness"];
  prettyModelName?: string;
  replyTargetId?: number;
  replyAuthorKind?: SwarmPost["authorKind"];
  replyMemberName?: string;
  replyMemberShape?: string;
  replyMemberTone?: string;
  replyPreview?: string;
  runOwnerId?: string;
  runOwnerName?: string;
  runOwnerShape?: string;
  runOwnerTone?: string;
  runReviewerId?: string;
  runReviewerName?: string;
  runReviewerShape?: string;
  runReviewerTone?: string;
  question?: SwarmQuestion;
  swarmPaused?: boolean;
  onInspectMemberById: (memberId: string, jump?: SwarmPostJumpTarget) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
  onOpenFile?: OpenFile;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
  onOpenDirector?: (jump?: SwarmPostJumpTarget) => void;
  onOpenQuestion?: (questionId: string) => void;
  onJumpToMessage: (postId: number) => void;
  onReply: (postId: number) => void;
  onMarkRead: () => void;
}

function arePostRowPropsEqual(prev: SwarmPostRowProps, next: SwarmPostRowProps): boolean {
  return (
    prev.post.id === next.post.id
    && prev.post.body === next.post.body
    && prev.post.createdAt === next.post.createdAt
    && prev.post.authorKind === next.post.authorKind
    && prev.post.meta?.kind === next.post.meta?.kind
    && prev.post.meta?.status === next.post.meta?.status
    && prev.post.meta?.summary === next.post.meta?.summary
    && prev.post.meta?.slug === next.post.meta?.slug
    && prev.post.meta?.signal === next.post.meta?.signal
    && prev.post.meta?.frontier === next.post.meta?.frontier
    && prev.isFirstUnread === next.isFirstUnread
    && prev.isHighlighted === next.isHighlighted
    && prev.memberId === next.memberId
    && prev.memberName === next.memberName
    && prev.prettyModelName === next.prettyModelName
    && prev.replyTargetId === next.replyTargetId
    && prev.replyPreview === next.replyPreview
    && prev.runOwnerId === next.runOwnerId
    && prev.runOwnerName === next.runOwnerName
    && prev.runReviewerId === next.runReviewerId
    && prev.runReviewerName === next.runReviewerName
    && prev.question?.status === next.question?.status
    && prev.question?.updatedAt === next.question?.updatedAt
    && prev.swarmPaused === next.swarmPaused
    && prev.onOpenFile === next.onOpenFile
    && prev.onOpenRun === next.onOpenRun
    && prev.onOpenDirector === next.onOpenDirector
    && prev.onOpenQuestion === next.onOpenQuestion
  );
}

export const SwarmPostRow = memo(({
  post,
  isFirstUnread,
  isHighlighted,
  unreadDividerRef,
  memberId,
  memberName,
  memberShape,
  memberTone,
  memberModel,
  memberHarness,
  prettyModelName,
  replyTargetId,
  replyAuthorKind,
  replyMemberName,
  replyMemberShape,
  replyMemberTone,
  replyPreview,
  runOwnerId,
  runOwnerName,
  runOwnerShape,
  runOwnerTone,
  runReviewerId,
  runReviewerName,
  runReviewerShape,
  runReviewerTone,
  question,
  swarmPaused,
  onInspectMemberById,
  onOpenExperiment,
  onOpenFile,
  onOpenRun,
  onOpenDirector,
  onOpenQuestion,
  onJumpToMessage,
  onReply,
  onMarkRead,
}: SwarmPostRowProps) => {
  const isSystem = post.authorKind === "system";
  const isDirector = post.authorKind === "director" || post.meta?.kind === "steer";
  const isUser = post.authorKind === "user";
  const youName = useYouName();
  const tones = memberTone ? memberToneClasses(memberTone) : null;
  const { meta } = post;

  return (
    <Fragment>
      <article
        data-swarm-msg={post.id}
        className={cn(
          "group relative rounded-2xl px-3 py-2 transition-colors duration-150 ease-standard hover:bg-surface",
          isHighlighted && "bg-accent-blue-subtle",
        )}
      >
        {isFirstUnread && (
          <div
            ref={unreadDividerRef}
            className="pointer-events-none absolute inset-x-0 -top-[8px] z-10 flex h-[15px] items-center"
            aria-label={m.swarm_new_divider()}
          >
            <span className="-me-px h-px flex-1 bg-accent-red" aria-hidden="true" />
            <Tooltip interactive content={m.swarm_mark_as_read()}>
            <button
              type="button"
              onClick={onMarkRead}
              aria-label={m.swarm_mark_as_read()}
              className="pointer-events-auto inline-flex h-[15px] shrink-0 cursor-pointer items-center transition-opacity duration-120 ease-standard hover:opacity-80 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
            >
              <svg
                width="8"
                height="15"
                viewBox="0 0 8 15"
                className="-me-px block shrink-0 text-accent-red"
                aria-hidden="true"
              >
                <path
                  d="M0 7 L4.8 1.1 Q5.9 0 8 0 L8 15 Q5.9 15 4.8 13.9 L0 8 Z"
                  fill="currentColor"
                />
              </svg>
              <span className="inline-flex h-[15px] items-center rounded-e-sm bg-accent-red ps-0.5 pe-1.5 text-2xs font-bold uppercase leading-none tracking-wider text-white">
                {m.swarm_new_divider()}
              </span>
            </button>
            </Tooltip>
          </div>
        )}
        {replyTargetId !== undefined && (
          <div className="mb-1 flex items-center gap-1.5 ps-3">
            <span
              aria-hidden="true"
              className="mt-1.5 h-2.5 w-4 shrink-0 rounded-tl-md border-s-[1.5px] border-t-[1.5px] border-border-strong"
            />
            <button
              type="button"
              onClick={() => onJumpToMessage(replyTargetId)}
              className="flex min-w-0 cursor-pointer items-center gap-1.5 truncate text-xs text-subtext transition-colors duration-120 ease-standard hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
            >
              {replyAuthorKind === "system" ? (
                <span className="inline-flex size-3 shrink-0 items-center justify-center text-accent-teal [&_svg]:size-3">
                  <BrandMark />
                </span>
              ) : replyAuthorKind === "director" ? (
                <Compass size={11} className="shrink-0 text-accent-teal" aria-hidden="true" />
              ) : replyMemberShape && replyMemberTone ? (
                <AgentShapeMark
                  shape={asAgentShape(replyMemberShape)}
                  size={11}
                  className={memberToneClasses(replyMemberTone).toneClass}
                />
              ) : (
                <YouAvatar size={11} />
              )}
              {replyAuthorKind !== "system" && (
                <span className="shrink-0 font-medium text-text">
                  {replyAuthorKind === "user"
                    ? youName
                    : replyAuthorKind === "director"
                      ? m.swarm_director()
                      : `@${replyMemberName ?? "agent"}`}
                </span>
              )}
              <span className="truncate text-muted">{replyPreview}</span>
            </button>
          </div>
        )}

        <div className="flex items-start gap-2.5">
          <div className="mt-0.5 flex w-6 shrink-0 justify-center">
            {isSystem ? (
              <span className="flex size-5 items-center justify-center rounded-lg bg-surface text-accent-teal [&_svg]:size-3.5">
                <BrandMark />
              </span>
            ) : isDirector ? (
              <button
                type="button"
                onClick={() => onOpenDirector?.({ postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                disabled={!onOpenDirector}
                aria-label={m.swarm_director_open_chat()}
                className="flex size-5 cursor-pointer items-center justify-center rounded-lg bg-accent-teal-subtle text-accent-teal transition-opacity duration-120 ease-standard hover:opacity-80 disabled:cursor-default focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <Compass size={13} aria-hidden="true" />
              </button>
            ) : isUser ? (
              <span className="flex size-5 items-center justify-center rounded-lg bg-surface">
                <YouAvatar size={20} iconSize={13} />
              </span>
            ) : memberId && memberName && memberShape ? (
              <button
                type="button"
                onClick={() => onInspectMemberById(memberId, { postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                aria-label={m.swarm_open_agent_chat({ name: autoDir(memberName) })}
                className="flex size-5 cursor-pointer items-center justify-center rounded-lg transition-colors duration-120 ease-standard hover:bg-hover-muted focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <AgentShapeMark
                  shape={asAgentShape(memberShape)}
                  size={13}
                  className={tones?.toneClass}
                />
              </button>
            ) : null}
          </div>

          <div className="min-w-0 flex-1">
            {isSystem && meta && (meta.kind === "run_finished" || meta.kind === "run_launched") ? (
              <RunSystemCard
                post={post}
                meta={meta}
                ownerId={runOwnerId}
                ownerName={runOwnerName}
                ownerShape={runOwnerShape}
                ownerTone={runOwnerTone}
                reviewerId={runReviewerId}
                reviewerName={runReviewerName}
                reviewerShape={runReviewerShape}
                reviewerTone={runReviewerTone}
                onInspectMemberById={onInspectMemberById}
                onOpenExperiment={onOpenExperiment}
              />
            ) : isSystem && meta?.kind === "question" ? (
              <QuestionSystemCard
                post={post}
                question={question}
                paused={swarmPaused}
                ownerId={runOwnerId}
                ownerName={runOwnerName ?? meta.ownerName ?? undefined}
                ownerShape={runOwnerShape}
                ownerTone={runOwnerTone}
                onInspectMemberById={onInspectMemberById}
                onOpenQuestion={onOpenQuestion}
              />
            ) : isSystem ? (
              <div className="flex items-center gap-2 text-xs text-subtext">
                <span>{post.body}</span>
                <time className="font-mono text-2xs tabular-nums text-muted">
                  {formatClockHHMM(post.createdAt)}
                </time>
              </div>
            ) : isDirector ? (
              <div className="rounded-2xl border border-accent-teal-border bg-accent-teal-subtle px-3.5 py-2.5">
                <div className="flex flex-wrap items-center gap-2 text-xs leading-snug">
                  <button
                    type="button"
                    onClick={() => onOpenDirector?.({ postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                    disabled={!onOpenDirector}
                    className="inline-flex cursor-pointer items-center gap-1.5 font-semibold text-ink-teal hover:underline disabled:cursor-default disabled:no-underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                  >
                    <span>{m.swarm_director()}</span>
                  </button>
                  <span className="rounded-md bg-background/70 px-1.5 py-px text-2xs font-medium text-ink-teal">
                    {m.swarm_director_steer_badge()}
                  </span>
                  {meta?.summary && (
                    <span className="min-w-0 truncate text-xs text-subtext">{meta.summary}</span>
                  )}
                  <time className="ms-auto shrink-0 font-mono text-2xs tabular-nums text-muted">
                    {formatClockHHMM(post.createdAt)}
                  </time>
                </div>
                <Md
                  text={post.body}
                  onOpenFile={onOpenFile}
                  onOpenRun={onOpenRun}
                  className="mt-1 text-sm leading-relaxed [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs [&_table]:my-1.5"
                />
              </div>
            ) : (
              <div className="min-w-0">
                <div className="flex items-baseline gap-1.5 text-sm leading-snug">
                  {memberId && memberName && memberModel && memberHarness ? (
                    <button
                      type="button"
                      onClick={() => onInspectMemberById(memberId, { postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" })}
                      className="inline-flex min-w-0 cursor-pointer items-baseline gap-1.5 align-baseline font-semibold hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                    >
                      <span className={tones?.toneClass}>{autoDir(memberName)}</span>
                      <span className="inline-flex items-center gap-1 truncate font-normal text-xs text-subtext">
                        <ModelMark
                          model={{ id: memberModel }}
                          harness={memberHarness}
                          size={11}
                        />
                        <span className="truncate">
                          {autoDir(prettyModelName ?? tidyModelName(modelLabel(memberModel)))}
                        </span>
                      </span>
                    </button>
                  ) : (
                    <span dir="auto" className="font-semibold text-text">
                      {youName}
                    </span>
                  )}
                  {isBreakthrough(meta) && (
                    <span className="inline-flex shrink-0 items-center rounded-md bg-accent-green-subtle px-1.5 py-px text-2xs font-medium text-ink-green">
                      {m.swarm_signal_breakthrough()}
                    </span>
                  )}
                  {meta?.signal === "blocker" && (
                    <span className="inline-flex shrink-0 items-center rounded-md bg-accent-red-subtle px-1.5 py-px text-2xs font-medium text-accent-red">
                      {m.swarm_signal_blocker()}
                    </span>
                  )}
                  {meta?.signal === "director" && (
                    <span className="inline-flex shrink-0 items-center rounded-md bg-accent-teal-subtle px-1.5 py-px text-2xs font-medium text-ink-teal">
                      {m.swarm_signal_director()}
                    </span>
                  )}
                  <time className="ms-auto shrink-0 font-mono text-2xs tabular-nums text-muted opacity-0 transition-opacity duration-120 ease-standard group-hover:opacity-100">
                    {formatClockHHMM(post.createdAt)}
                  </time>
                </div>
                <Md
                  text={post.body}
                  onOpenFile={onOpenFile}
                  onOpenRun={onOpenRun}
                  className="mt-0.5 text-sm leading-relaxed [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs [&_table]:my-1.5"
                />
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center opacity-0 transition-opacity duration-120 ease-standard group-hover:opacity-100 group-focus-within:opacity-100">
            <Tooltip interactive content={m.swarm_reply_action()}>
              <IconButton
                type="button"
                size="small"
                className="size-6 rounded-md"
                aria-label={m.swarm_reply_action()}
                onClick={() => onReply(post.id)}
              >
                <Reply size={13} />
              </IconButton>
            </Tooltip>
          </div>
        </div>
      </article>
    </Fragment>
  );
}, arePostRowPropsEqual);

function RunSystemCard({
  post,
  meta,
  ownerId,
  ownerName,
  ownerShape,
  ownerTone,
  reviewerId,
  reviewerName,
  reviewerShape,
  reviewerTone,
  onInspectMemberById,
  onOpenExperiment,
}: {
  post: SwarmPost;
  meta: NonNullable<SwarmPost["meta"]>;
  ownerId?: string;
  ownerName?: string;
  ownerShape?: string;
  ownerTone?: string;
  reviewerId?: string;
  reviewerName?: string;
  reviewerShape?: string;
  reviewerTone?: string;
  onInspectMemberById: (memberId: string, jump?: SwarmPostJumpTarget) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
}) {
  const isFinished = meta.kind === "run_finished";
  const failed = meta.status === "failed" || meta.status === "cancelled" || meta.status === "lost";
  const canOpen = Boolean(meta.experimentId);

  const openExp = () => {
    if (meta.experimentId) onOpenExperiment(meta.experimentId, meta.runId ?? undefined);
  };

  return (
    <div
      role={canOpen ? "button" : undefined}
      tabIndex={canOpen ? 0 : undefined}
      onClick={canOpen ? openExp : undefined}
      onKeyDown={
        canOpen
          ? (event) => {
            if (event.target !== event.currentTarget) return;
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              openExp();
            }
          }
          : undefined
      }
      className={cn(
        "flex w-full flex-col gap-1 rounded-2xl border px-3.5 py-2.5 text-start transition-colors duration-120 ease-standard focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus",
        canOpen && "cursor-pointer",
        !isFinished
          ? "border-border bg-surface hover:bg-hover-subtle"
          : failed
            ? "border-accent-red-border bg-accent-red-subtle hover:bg-hover-subtle"
            : "border-accent-green-border bg-accent-green-subtle hover:bg-hover-subtle",
      )}
    >
      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
        <Sparkles
          size={13}
          className={cn(
            "shrink-0",
            !isFinished ? "text-subtext" : failed ? "text-accent-red" : "text-ink-green",
          )}
          aria-hidden="true"
        />
        <code className="font-mono font-medium text-text">{meta.slug ?? meta.experimentId ?? "run"}</code>
        {meta.summary && <span className="text-subtext">{meta.summary}</span>}
        {!meta.summary && !isFinished && (
          <span className="text-subtext">{m.swarm_card_launched()}</span>
        )}
        <time className="ms-auto font-mono text-2xs tabular-nums text-muted">
          {formatClockHHMM(post.createdAt)}
        </time>
      </div>
      {(ownerId || reviewerId) && (
        <div className="flex flex-wrap items-center gap-1 text-xs text-subtext">
          {ownerId && ownerName && ownerShape && ownerTone && (
            <>
              <span>{m.swarm_card_by()}</span>
              {memberMentionChip({ name: ownerName, shape: ownerShape, tone: ownerTone }, () =>
                onInspectMemberById(ownerId, { postId: post.id, runId: meta.runId ?? undefined, createdAt: post.createdAt, role: "defined" }))}
            </>
          )}
          {ownerId && reviewerId && <span aria-hidden="true">·</span>}
          {reviewerId && reviewerName && reviewerShape && reviewerTone && (
            <>
              <span>{m.swarm_card_sent_to_prefix()}</span>
              {memberMentionChip({ name: reviewerName, shape: reviewerShape, tone: reviewerTone }, () =>
                onInspectMemberById(reviewerId, { postId: post.id, runId: meta.runId ?? undefined, createdAt: post.createdAt, role: "woken" }))}
              <span>{m.swarm_card_sent_to_suffix()}</span>
            </>
          )}
        </div>
      )}
    </div>
  );
}

function QuestionSystemCard({
  post,
  question,
  paused,
  ownerId,
  ownerName,
  ownerShape,
  ownerTone,
  onInspectMemberById,
  onOpenQuestion,
}: {
  post: SwarmPost;
  question?: SwarmQuestion;
  paused?: boolean;
  ownerId?: string;
  ownerName?: string;
  ownerShape?: string;
  ownerTone?: string;
  onInspectMemberById: (memberId: string, jump?: SwarmPostJumpTarget) => void;
  onOpenQuestion?: (questionId: string) => void;
}) {
  const status = question?.status ?? "open";
  const title = question?.title ?? post.meta?.summary ?? post.body;
  const answerSummary = question?.status === "answered"
    ? [...(question.answerOptions ?? []), question.answerText?.trim()].filter(Boolean).join(" · ")
    : null;

  return (
    <div className="flex flex-col gap-1.5 rounded-xl border border-border-variant bg-surface px-3 py-2 text-xs">
      <div className="flex items-start gap-1.5">
        <MessageCircleQuestion size={13} className="mt-0.5 shrink-0 text-mark-amber" aria-hidden="true" />
        <span className="min-w-0 flex-1 font-medium leading-snug text-text">{autoDir(title)}</span>
        <span
          className={cn(
            "inline-flex shrink-0 items-center rounded-md px-1.5 py-px text-2xs font-medium",
            status === "open"
              ? "bg-accent-amber-subtle text-ink-amber"
              : status === "answered"
                ? "bg-accent-green-subtle text-ink-green"
                : "bg-panel text-muted",
          )}
        >
          {status === "open"
            ? m.swarm_question_status_open()
            : status === "answered"
              ? m.swarm_question_status_answered()
              : m.swarm_question_status_dismissed()}
        </span>
        <time className="shrink-0 font-mono text-2xs tabular-nums text-muted">
          {formatClockHHMM(post.createdAt)}
        </time>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-subtext">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {ownerId && ownerName && ownerShape && ownerTone ? (
            memberMentionChip({ name: ownerName, shape: ownerShape, tone: ownerTone }, () =>
              onInspectMemberById(ownerId, { postId: post.id, createdAt: post.createdAt, role: "defined" }))
          ) : (
            <span className="inline-flex items-center gap-1 font-medium text-ink-teal">
              <Compass size={11} aria-hidden="true" />
              <span>{m.swarm_director()}</span>
            </span>
          )}
          {answerSummary && (
            <span className="min-w-0 truncate text-text">{autoDir(answerSummary)}</span>
          )}
        </div>
        {status === "open" && question && onOpenQuestion && (
          paused ? (
            <Tooltip content={m.swarm_question_paused_hint()}>
              <span className="inline-flex">
                <Button
                  type="button"
                  size="small"
                  variant="default"
                  disabled
                  className="h-6 px-2 text-xs"
                >
                  {m.swarm_question_answer()}
                </Button>
              </span>
            </Tooltip>
          ) : (
            <Button
              type="button"
              size="small"
              variant="default"
              onClick={() => onOpenQuestion(question.id)}
              className="h-6 px-2 text-xs"
            >
              {m.swarm_question_answer()}
            </Button>
          )
        )}
      </div>
    </div>
  );
}
