import { useContext, useState, type ComponentProps, type MouseEvent } from "react";
import { ArrowUpRight, ChevronDown, CircleAlert, CircleCheck, CircleX, Compass, MessagesSquare, TriangleAlert, User } from "lucide-react";
import { useQuery } from "@tanstack/react-query";

import { fmtDuration, modelLabel, tidyModelName, type ChatPart, type OrxSource, type SwarmPost } from "../api";
import { useWorkspace } from "../workspace";
import { CITED_ID, firstLine } from "../agentMessages";
import { autoDir } from "../i18n";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { tabOpenGestureHandlers } from "../tabPreview";
import { ChatLinksContext, CitedWords } from "./ChatLinks";
import { FileScopeContext } from "./FileReference";
import { HarnessLogo, ModelMark } from "./HarnessLogo";
import { Md } from "./Md";
import { BrandMark } from "./Wordmark";
import { AgentShapeMark } from "./swarm/AgentShapeMark";
import { SwarmIcon } from "./swarm/SwarmIcon";
import { SwarmBoardContext, resolveSwarmWakePosts, type SwarmBoardContextValue } from "./swarm/SwarmBoardContext";
import { asAgentShape, memberToneClasses } from "./swarm/swarmConfig";
import { cn } from "./ui/cn";

type Props = {
  part: ChatPart & { orx: OrxSource };
  messageCreatedAt?: number;
  runExperimentName?: (runId: string) => string;
  onOpenFile?: ComponentProps<typeof Md>["onOpenFile"];
  onOpenRun?: ComponentProps<typeof Md>["onOpenRun"];
};

export function AgentMessageCard(props: Props) {
  return props.part.orx.kind === "run" ? <RunCard {...props} /> : <SentCard {...props} />;
}

function RunCard({ part, runExperimentName, onOpenRun }: Props) {
  const { from: runId, status } = part.orx;
  const scope = useContext(FileScopeContext);
  const { listRunsQuery } = useWorkspace().queries;
  const { data: run } = useQuery({
    ...listRunsQuery(scope?.projectId ?? ""),
    enabled: Boolean(scope && runId),
    select: (runs) => runs.find((candidate) => candidate.id === runId),
  });
  const took = run?.endedAt ? fmtDuration(run.endedAt - run.createdAt) : null;
  const [Icon, label, tone] = status === "done"
    ? [CircleCheck, took ? m.run_done_in({ duration: took }) : m.status_done(), "bg-accent-green-subtle [&_.tone]:text-accent-green"]
    : status === "failed"
      ? [CircleX, took ? m.run_failed_after({ duration: took }) : m.status_failed(), "bg-accent-red-subtle [&_.tone]:text-accent-red"]
      : [CircleAlert, m.status_lost(), "bg-accent-amber-subtle [&_.tone]:text-accent-amber"];
  const name = (runId && runExperimentName?.(runId)) || m.tree_experiment();
  return (
    <button
      type="button"
      className={`agent-message me-auto flex w-fit min-w-0 max-w-[88%] items-center gap-2 rounded-full py-1.5 ps-3 pe-3.5 text-start text-base enabled:cursor-pointer enabled:hover:brightness-110 focus-visible:outline-2 focus-visible:outline-focus ${tone}`}
      disabled={!runId || !onOpenRun}
      title={runId ? m.a11y_open_logs_for_run({ run: runId }) : undefined}
      {...tabOpenGestureHandlers<HTMLButtonElement>((intent) => runId && onOpenRun?.(runId, intent))}
    >
      <Icon size={16} aria-hidden="true" className="tone shrink-0" />
      <span className="min-w-0 truncate text-text">{name}</span>
      <span className="tone shrink-0">{label}</span>
    </button>
  );
}

function SentCard({ part, messageCreatedAt, onOpenFile, onOpenRun }: Props) {
  const [open, setOpen] = useState(false);
  const links = useContext(ChatLinksContext);
  const swarmCtx = useContext(SwarmBoardContext);
  const boardPosts = swarmCtx
    ? resolveSwarmWakePosts(part, swarmCtx.detail, swarmCtx.viewerSessionId, messageCreatedAt)
    : [];
  if (swarmCtx && boardPosts.length > 0) {
    return (
      <div className="agent-message me-auto flex w-full max-w-[92%] flex-col gap-1.5">
        {boardPosts.map((post) => (
          <SwarmBoardWakeCard
            key={post.id}
            post={post}
            swarmCtx={swarmCtx}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
          />
        ))}
      </div>
    );
  }
  const { kind, from } = part.orx;
  const text = part.text ?? "";
  const isCurrentSwarm = Boolean(from && from === swarmCtx?.detail.swarm.sessionId);
  const chat = kind === "monitoring" || !from ? undefined : links?.chat(from);
  const sender = kind === "monitoring" || !from
    ? m.agent_message_openresearch()
    : isCurrentSwarm
      ? m.swarm_mode_label()
      : chat?.title || m.agent_message_other_chat();
  const icon = kind === "monitoring"
    ? <TriangleAlert size={16} aria-hidden="true" className="shrink-0 text-accent-amber" />
    : isCurrentSwarm
      ? <SwarmIcon size={16} className="shrink-0 text-accent-teal" />
      : chat
        ? <HarnessLogo harness={chat.harness} size={16} />
        : <MessagesSquare size={16} aria-hidden="true" className="shrink-0 text-subtext" />;
  const preview = kind === "monitoring" ? m.agent_message_runs_unmonitored() : firstLine(text);
  const expandable = kind === "monitoring" || preview !== text.trim();
  const senderClass = "flex min-w-0 max-w-[45%] shrink-0 items-center gap-2 py-1.5 ps-3 pe-1 text-subtext";
  const previewText = preview && <span className="min-w-0 truncate text-text"><PreviewText text={preview} /></span>;
  return (
    <div className="agent-message me-auto flex w-fit min-w-0 max-w-[88%] flex-col items-start gap-1.5">
      <div className={`flex min-w-0 max-w-full items-center rounded-full ${open ? "" : "bg-panel has-[>button:last-child:hover]:bg-surface"}`}>
        {chat && from && !isCurrentSwarm ? (
          <button
            type="button"
            className={`${senderClass} cursor-pointer hover:text-text hover:underline focus-visible:outline-2 focus-visible:outline-focus`}
            onClick={() => links?.onOpenChat(from)}
          >
            {icon}
            <span className="min-w-0 truncate">{m.agent_message_from({ sender })}</span>
          </button>
        ) : (
          <span className={senderClass}>
            {icon}
            <span className="min-w-0 truncate">{m.agent_message_from({ sender })}</span>
          </span>
        )}
        {expandable ? (
          <button
            type="button"
            aria-expanded={open}
            aria-label={open ? undefined : preview}
            className="flex min-w-0 cursor-pointer items-center gap-2 rounded-e-full py-1.5 ps-1 pe-2.5 text-start text-base focus-visible:outline-2 focus-visible:outline-focus"
            onClick={() => setOpen((value) => !value)}
          >
            {!open && previewText}
            <ChevronDown
              size={14}
              aria-hidden="true"
              className={`shrink-0 text-muted transition-transform duration-200 ease-standard motion-reduce:transition-none ${open ? "rotate-180" : ""}`}
            />
          </button>
        ) : (
          <span className="flex min-w-0 py-1.5 ps-1 pe-3.5 text-base">{previewText}</span>
        )}
      </div>
      {open && (
        <div dir="auto" className="msg-agent max-w-full rounded-2xl bg-panel px-4 py-2.5 text-base wrap-anywhere">
          <Md text={text} onOpenFile={onOpenFile} onOpenRun={onOpenRun} />
        </div>
      )}
    </div>
  );
}

function PreviewText({ text }: { text: string }) {
  const links = useContext(ChatLinksContext);
  const pieces = [];
  let last = 0;
  for (const match of text.matchAll(CITED_ID)) {
    pieces.push(text.slice(last, match.index));
    pieces.push(match[0].startsWith("msg_")
      ? <CitedWords key={match.index} cited={match[0]} />
      : links?.chat(match[0])?.title || match[0]);
    last = match.index + match[0].length;
  }
  pieces.push(text.slice(last));
  return <>{pieces}</>;
}

function formatBoardTime(ts: number): string {
  return new Intl.DateTimeFormat(getLocale(), { hour: "2-digit", minute: "2-digit", hour12: false }).format(ts);
}

function SwarmBoardWakeCard({
  post,
  swarmCtx,
  onOpenFile,
  onOpenRun,
}: {
  post: SwarmPost;
  swarmCtx: SwarmBoardContextValue;
  onOpenFile?: ComponentProps<typeof Md>["onOpenFile"];
  onOpenRun?: ComponentProps<typeof Md>["onOpenRun"];
}) {
  const { detail, onJumpToBoardPost } = swarmCtx;
  const member = post.authorMemberId
    ? detail.members.find((candidate) => candidate.id === post.authorMemberId)
    : undefined;
  const tones = member ? memberToneClasses(member.tone) : null;
  const isDirector = post.authorKind === "director" || post.meta?.kind === "steer";
  const isSystem = post.authorKind === "system";
  const isUser = post.authorKind === "user";
  const { meta } = post;

  const handleActivate = (event: MouseEvent<HTMLElement>) => {
    const target = event.target as HTMLElement | null;
    if (target?.closest("a, button")) return;
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed) return;
    onJumpToBoardPost(post.id);
  };

  return (
    <div
      role="button"
      tabIndex={0}
      aria-label={m.swarm_view_on_board()}
      onClick={handleActivate}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onJumpToBoardPost(post.id);
        }
      }}
      className={cn(
        "group w-full cursor-pointer rounded-2xl border px-3.5 py-2.5 text-start transition-colors duration-120 ease-standard focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus",
        isDirector
          ? "border-accent-teal-border bg-accent-teal-subtle hover:brightness-98"
          : "border-border bg-surface hover:bg-hover-subtle",
      )}
    >
      <div className="flex flex-wrap items-center gap-1.5 text-xs leading-snug">
        {isDirector ? (
          <>
            <Compass size={13} className="shrink-0 text-accent-teal" aria-hidden="true" />
            <span className="font-semibold text-ink-teal">{m.swarm_director()}</span>
            <span className="rounded-md bg-background/70 px-1.5 py-px text-2xs font-medium text-ink-teal">
              {m.swarm_director_steer_badge()}
            </span>
          </>
        ) : isSystem ? (
          <>
            <span className="inline-flex size-4 shrink-0 items-center justify-center text-accent-teal [&_svg]:size-3">
              <BrandMark />
            </span>
            <span className="font-mono font-medium text-text">
              {meta?.slug ?? meta?.experimentId ?? "orx"}
            </span>
          </>
        ) : isUser ? (
          <>
            <User size={13} className="shrink-0 text-subtext" aria-hidden="true" />
            <span className="font-semibold text-text">{m.swarm_you()}</span>
          </>
        ) : member ? (
          <>
            <AgentShapeMark shape={asAgentShape(member.shape)} size={12} className={tones?.toneClass} />
            <span className={cn("font-semibold", tones?.toneClass)}>@{autoDir(member.name)}</span>
            <span className="inline-flex items-center gap-1 truncate font-normal text-subtext">
              <ModelMark model={{ id: member.model }} harness={member.harness} size={11} />
              <span className="truncate">{autoDir(tidyModelName(modelLabel(member.model)))}</span>
            </span>
          </>
        ) : null}

        {(meta?.signal === "breakthrough" || meta?.signal === "frontier" || meta?.frontier) && (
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

        <span className="ms-auto inline-flex shrink-0 items-center gap-1.5 text-2xs text-muted">
          <span className="inline-flex items-center gap-0.5 opacity-0 transition-opacity duration-120 ease-standard group-hover:opacity-100 group-focus-visible:opacity-100">
            <span>{m.swarm_view_on_board()}</span>
            <ArrowUpRight size={11} aria-hidden="true" />
          </span>
          <time className="font-mono tabular-nums">{formatBoardTime(post.createdAt)}</time>
        </span>
      </div>
      <Md
        text={post.body}
        onOpenFile={onOpenFile}
        onOpenRun={onOpenRun}
        className="mt-1 text-sm leading-relaxed wrap-anywhere [&_p]:my-1 [&_ul]:my-1 [&_ol]:my-1 [&_pre]:my-1.5 [&_pre]:rounded-xl [&_:is(code,.mention-chip)]:text-xs"
      />
    </div>
  );
}
