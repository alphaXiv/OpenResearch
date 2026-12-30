import { Compass, Reply } from "lucide-react";
import { memo, type RefObject } from "react";
import {
  modelLabel,
  tidyModelName,
  type SwarmMember,
  type SwarmPost,
  type SwarmQuestion,
} from "@/api/api";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import type { TabOpenIntent } from "@/utils/tabPreview";
import type { OpenFile } from "@/components/files/FileReference";
import { ModelMark } from "@/components/settings/HarnessLogo";
import { Md } from "@/components/files/Md";
import { IconButton, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { BrandMark } from "@/components/layout/Wordmark";
import { AgentShapeMark } from "./AgentShapeMark";
import { isBreakthrough, type SwarmPostJumpTarget } from "./SwarmBoardContext";
import { PostTime, SwarmQuestionCard, SwarmRunCard } from "./SwarmSystemCards";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { useYouName, YouAvatar } from "./YouMark";

type InspectMember = (memberId: string, jump?: SwarmPostJumpTarget) => void;
type OpenDirector = (jump?: SwarmPostJumpTarget) => void;
type OpenRun = (runId: string, intent: TabOpenIntent) => void;

interface SwarmPostRowProps {
  post: SwarmPost;
  member?: SwarmMember;
  modelName?: string;
  replyTo?: SwarmPost;
  replyToMember?: SwarmMember;
  runOwner?: SwarmMember;
  runReviewer?: SwarmMember;
  question?: SwarmQuestion;
  swarmPaused: boolean;
  isFirstUnread: boolean;
  isHighlighted: boolean;
  unreadDividerRef: RefObject<HTMLDivElement | null>;
  onInspectMemberById: InspectMember;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
  onOpenFile?: OpenFile;
  onOpenRun?: OpenRun;
  onOpenDirector?: OpenDirector;
  onOpenQuestion?: (questionId: string) => void;
  onJumpToMessage: (postId: number) => void;
  onReply: (postId: number) => void;
  onMarkRead: () => Promise<void>;
}

function samePost(prev?: SwarmPost, next?: SwarmPost): boolean {
  return prev?.id === next?.id
    && prev?.body === next?.body
    && prev?.createdAt === next?.createdAt
    && prev?.authorKind === next?.authorKind
    && prev?.meta?.kind === next?.meta?.kind
    && prev?.meta?.status === next?.meta?.status
    && prev?.meta?.summary === next?.meta?.summary
    && prev?.meta?.slug === next?.meta?.slug
    && prev?.meta?.signal === next?.meta?.signal
    && prev?.meta?.frontier === next?.meta?.frontier;
}

function sameMember(prev?: SwarmMember, next?: SwarmMember): boolean {
  return prev?.id === next?.id && prev?.name === next?.name;
}

function sameQuestion(prev?: SwarmQuestion, next?: SwarmQuestion): boolean {
  return prev?.status === next?.status && prev?.updatedAt === next?.updatedAt;
}

function arePostRowPropsEqual(prev: SwarmPostRowProps, next: SwarmPostRowProps): boolean {
  return samePost(prev.post, next.post)
    && samePost(prev.replyTo, next.replyTo)
    && sameMember(prev.member, next.member)
    && sameMember(prev.replyToMember, next.replyToMember)
    && sameMember(prev.runOwner, next.runOwner)
    && sameMember(prev.runReviewer, next.runReviewer)
    && sameQuestion(prev.question, next.question)
    && prev.modelName === next.modelName
    && prev.swarmPaused === next.swarmPaused
    && prev.isFirstUnread === next.isFirstUnread
    && prev.isHighlighted === next.isHighlighted
    && prev.onOpenFile === next.onOpenFile
    && prev.onOpenRun === next.onOpenRun
    && prev.onOpenDirector === next.onOpenDirector
    && prev.onOpenQuestion === next.onOpenQuestion;
}

function isDirectorPost(post: SwarmPost): boolean {
  return post.authorKind === "director" || post.meta?.kind === "steer";
}

export const SwarmPostRow = memo(({
  post,
  member,
  modelName,
  replyTo,
  replyToMember,
  runOwner,
  runReviewer,
  question,
  swarmPaused,
  isFirstUnread,
  isHighlighted,
  unreadDividerRef,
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
  const { meta } = post;
  const isSystem = post.authorKind === "system";
  const jumpTarget: SwarmPostJumpTarget = { postId: post.id, body: post.body, createdAt: post.createdAt, role: "defined" };

  return (
    <article
      data-swarm-msg={post.id}
      className={cn(
        "group relative rounded-2xl px-3 py-2 transition-colors duration-150 ease-standard hover:bg-surface",
        isHighlighted && "bg-accent-blue-subtle",
      )}
    >
      {isFirstUnread && <NewPostsDivider dividerRef={unreadDividerRef} onMarkRead={onMarkRead} />}
      {replyTo && <ReplyQuote post={replyTo} member={replyToMember} onJumpToMessage={onJumpToMessage} />}

      <div className="flex items-start gap-2.5">
        <div className="mt-0.5 flex w-6 shrink-0 justify-center">
          <PostAvatar
            post={post}
            member={member}
            jumpTarget={jumpTarget}
            onInspectMemberById={onInspectMemberById}
            onOpenDirector={onOpenDirector}
          />
        </div>

        <div className="min-w-0 flex-1">
          {isSystem && (meta?.kind === "run_finished" || meta?.kind === "run_launched") ? (
            <SwarmRunCard
              post={post}
              meta={meta}
              owner={runOwner}
              reviewer={runReviewer}
              onInspectMemberById={onInspectMemberById}
              onOpenExperiment={onOpenExperiment}
            />
          ) : isSystem && meta?.kind === "question" ? (
            <SwarmQuestionCard
              post={post}
              question={question}
              paused={swarmPaused}
              owner={runOwner}
              onInspectMemberById={onInspectMemberById}
              onOpenQuestion={onOpenQuestion}
            />
          ) : isSystem ? (
            <div className="flex items-center gap-2 text-xs text-subtext">
              <span>{post.body}</span>
              <PostTime at={post.createdAt} />
            </div>
          ) : isDirectorPost(post) ? (
            <DirectorPost
              post={post}
              jumpTarget={jumpTarget}
              onOpenDirector={onOpenDirector}
              onOpenFile={onOpenFile}
              onOpenRun={onOpenRun}
            />
          ) : (
            <MemberPost
              post={post}
              member={member}
              modelName={modelName}
              jumpTarget={jumpTarget}
              onInspectMemberById={onInspectMemberById}
              onOpenFile={onOpenFile}
              onOpenRun={onOpenRun}
            />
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
  );
}, arePostRowPropsEqual);

function NewPostsDivider({ dividerRef, onMarkRead }: { dividerRef: RefObject<HTMLDivElement | null>; onMarkRead: () => Promise<void> }) {
  return (
    <div
      ref={dividerRef}
      className="pointer-events-none absolute inset-x-0 -top-[8px] z-10 flex h-[15px] items-center"
      aria-label={m.swarm_new_divider()}
    >
      <span className="-me-px h-px flex-1 bg-accent-red" aria-hidden="true" />
      <Tooltip interactive content={m.swarm_mark_as_read()}>
      <button
        type="button"
        onClick={() => void onMarkRead()}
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
  );
}

function ReplyQuote({ post, member, onJumpToMessage }: {
  post: SwarmPost;
  member?: SwarmMember;
  onJumpToMessage: (postId: number) => void;
}) {
  const youName = useYouName();
  return (
    <div className="mb-1 flex items-center gap-1.5 ps-3">
      <span
        aria-hidden="true"
        className="mt-1.5 h-2.5 w-4 shrink-0 rounded-tl-md border-s-[1.5px] border-t-[1.5px] border-border-strong"
      />
      <button
        type="button"
        onClick={() => onJumpToMessage(post.id)}
        className="flex min-w-0 cursor-pointer items-center gap-1.5 truncate text-xs text-subtext transition-colors duration-120 ease-standard hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
      >
        {post.authorKind === "system" ? (
          <span className="inline-flex size-3 shrink-0 items-center justify-center text-accent-teal [&_svg]:size-3">
            <BrandMark />
          </span>
        ) : post.authorKind === "director" ? (
          <Compass size={11} className="shrink-0 text-accent-teal" aria-hidden="true" />
        ) : member ? (
          <AgentShapeMark
            shape={asAgentShape(member.shape)}
            size={11}
            className={memberToneClasses(member.tone).toneClass}
          />
        ) : (
          <YouAvatar size={11} />
        )}
        {post.authorKind !== "system" && (
          <span className="shrink-0 font-medium text-text">
            {post.authorKind === "user"
              ? youName
              : post.authorKind === "director"
                ? m.swarm_director()
                : `@${member?.name ?? "agent"}`}
          </span>
        )}
        <span className="truncate text-muted">{post.meta?.slug ? `${post.meta.slug} · ${post.meta.summary ?? post.body}` : post.body}</span>
      </button>
    </div>
  );
}

function PostAvatar({ post, member, jumpTarget, onInspectMemberById, onOpenDirector }: {
  post: SwarmPost;
  member?: SwarmMember;
  jumpTarget: SwarmPostJumpTarget;
  onInspectMemberById: InspectMember;
  onOpenDirector?: OpenDirector;
}) {
  if (post.authorKind === "system") {
    return (
      <span className="flex size-5 items-center justify-center rounded-lg bg-surface text-accent-teal [&_svg]:size-3.5">
        <BrandMark />
      </span>
    );
  }
  if (isDirectorPost(post)) {
    return (
      <button
        type="button"
        onClick={() => onOpenDirector?.(jumpTarget)}
        disabled={!onOpenDirector}
        aria-label={m.swarm_director_open_chat()}
        className="flex size-5 cursor-pointer items-center justify-center rounded-lg bg-accent-teal-subtle text-accent-teal transition-opacity duration-120 ease-standard hover:opacity-80 disabled:cursor-default focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
      >
        <Compass size={13} aria-hidden="true" />
      </button>
    );
  }
  if (post.authorKind === "user") {
    return (
      <span className="flex size-5 items-center justify-center rounded-lg bg-surface">
        <YouAvatar size={20} iconSize={13} />
      </span>
    );
  }
  return member && (
    <button
      type="button"
      onClick={() => onInspectMemberById(member.id, jumpTarget)}
      aria-label={m.swarm_open_agent_chat({ name: autoDir(member.name) })}
      className="flex size-5 cursor-pointer items-center justify-center rounded-lg transition-colors duration-120 ease-standard hover:bg-hover-muted focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
    >
      <AgentShapeMark
        shape={asAgentShape(member.shape)}
        size={13}
        className={memberToneClasses(member.tone).toneClass}
      />
    </button>
  );
}

function DirectorPost({ post, jumpTarget, onOpenDirector, onOpenFile, onOpenRun }: {
  post: SwarmPost;
  jumpTarget: SwarmPostJumpTarget;
  onOpenDirector?: OpenDirector;
  onOpenFile?: OpenFile;
  onOpenRun?: OpenRun;
}) {
  return (
    <div className="rounded-2xl border border-accent-teal-border bg-accent-teal-subtle px-3.5 py-2.5">
      <div className="flex flex-wrap items-center gap-2 text-xs leading-snug">
        <button
          type="button"
          onClick={() => onOpenDirector?.(jumpTarget)}
          disabled={!onOpenDirector}
          className="inline-flex cursor-pointer items-center gap-1.5 font-semibold text-ink-teal hover:underline disabled:cursor-default disabled:no-underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
        >
          <span>{m.swarm_director()}</span>
        </button>
        <span className="rounded-md bg-background/70 px-1.5 py-px text-2xs font-medium text-ink-teal">
          {m.swarm_director_steer_badge()}
        </span>
        {post.meta?.summary && (
          <span className="min-w-0 truncate text-xs text-subtext">{post.meta.summary}</span>
        )}
        <PostTime at={post.createdAt} className="ms-auto shrink-0" />
      </div>
      <Md
        text={post.body}
        onOpenFile={onOpenFile}
        onOpenRun={onOpenRun}
        className="mt-1 text-sm leading-relaxed [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs [&_table]:my-1.5"
      />
    </div>
  );
}

function MemberPost({ post, member, modelName, jumpTarget, onInspectMemberById, onOpenFile, onOpenRun }: {
  post: SwarmPost;
  member?: SwarmMember;
  modelName?: string;
  jumpTarget: SwarmPostJumpTarget;
  onInspectMemberById: InspectMember;
  onOpenFile?: OpenFile;
  onOpenRun?: OpenRun;
}) {
  const youName = useYouName();
  const { meta } = post;
  return (
    <div className="min-w-0">
      <div className="flex items-baseline gap-1.5 text-sm leading-snug">
        {member ? (
          <button
            type="button"
            onClick={() => onInspectMemberById(member.id, jumpTarget)}
            className="inline-flex min-w-0 cursor-pointer items-baseline gap-1.5 align-baseline font-semibold hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
          >
            <span className={memberToneClasses(member.tone).toneClass}>{autoDir(member.name)}</span>
            <span className="inline-flex items-center gap-1 truncate font-normal text-xs text-subtext">
              <ModelMark
                model={{ id: member.model }}
                harness={member.harness}
                size={11}
              />
              <span className="truncate">
                {autoDir(modelName ?? tidyModelName(modelLabel(member.model)))}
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
        <PostTime at={post.createdAt} className="ms-auto shrink-0 opacity-0 transition-opacity duration-120 ease-standard group-hover:opacity-100" />
      </div>
      <Md
        text={post.body}
        onOpenFile={onOpenFile}
        onOpenRun={onOpenRun}
        className="mt-0.5 text-sm leading-relaxed [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs [&_table]:my-1.5"
      />
    </div>
  );
}
