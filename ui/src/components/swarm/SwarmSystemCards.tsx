import { Compass, MessageCircleQuestion, Sparkles } from "lucide-react";
import type { SwarmMember, SwarmPost, SwarmQuestion } from "@/api/api";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { Button, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { memberMentionChip } from "./MentionChip";
import type { SwarmPostJumpTarget } from "./SwarmBoardContext";

export function PostTime({ at, className }: { at: number; className?: string }) {
  return (
    <time className={cn("font-mono text-2xs tabular-nums text-muted", className)}>
      {new Intl.DateTimeFormat(getLocale(), { hour: "2-digit", minute: "2-digit", hour12: false }).format(at)}
    </time>
  );
}

export function SwarmRunCard({
  post,
  meta,
  owner,
  reviewer,
  onInspectMemberById,
  onOpenExperiment,
}: {
  post: SwarmPost;
  meta: NonNullable<SwarmPost["meta"]>;
  owner?: SwarmMember;
  reviewer?: SwarmMember;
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
        <PostTime at={post.createdAt} className="ms-auto" />
      </div>
      {(owner || reviewer) && (
        <div className="flex flex-wrap items-center gap-1 text-xs text-subtext">
          {owner && (
            <>
              <span>{m.swarm_card_by()}</span>
              {memberMentionChip(owner, () =>
                onInspectMemberById(owner.id, { postId: post.id, runId: meta.runId ?? undefined, createdAt: post.createdAt, role: "defined" }))}
            </>
          )}
          {owner && reviewer && <span aria-hidden="true">·</span>}
          {reviewer && (
            <>
              <span>{m.swarm_card_sent_to_prefix()}</span>
              {memberMentionChip(reviewer, () =>
                onInspectMemberById(reviewer.id, { postId: post.id, runId: meta.runId ?? undefined, createdAt: post.createdAt, role: "woken" }))}
              <span>{m.swarm_card_sent_to_suffix()}</span>
            </>
          )}
        </div>
      )}
    </div>
  );
}

export function SwarmQuestionCard({
  post,
  question,
  paused,
  owner,
  onInspectMemberById,
  onOpenQuestion,
}: {
  post: SwarmPost;
  question?: SwarmQuestion;
  paused?: boolean;
  owner?: SwarmMember;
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
        <PostTime at={post.createdAt} className="shrink-0" />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-subtext">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {owner ? (
            memberMentionChip(owner, () =>
              onInspectMemberById(owner.id, { postId: post.id, createdAt: post.createdAt, role: "defined" }))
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
