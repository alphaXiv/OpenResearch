import { Fragment, useContext, useEffect, useLayoutEffect, useMemo, useState } from "react";
import { useWorkspace } from "../../workspace";
import { AgentMessageCard } from "../AgentMessageCard";
import { DelegateCard } from "../DelegateCard";
import { useQuery } from "@tanstack/react-query";
import { m } from "../../paraglide/messages.js";
import { fmtClock } from "../../i18n";
import { ChartSpline, ChevronDown, ChevronRight, FlaskConical, NotebookText } from "lucide-react";
import { fmtNumber, fmtDuration, type ChatMessage, type ChatPart } from "../../api";
import type { ArtifactEntry, RespondReq } from "../../api.gen";
import { type splitResponseParts, partIsVisible, type QuestionReplies } from "../../chatRendering";
import { LitSourceLogo } from "../LitSourceLogo";
import { toolActivity } from "../../worklog/activity";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "../../worklog/ActivityLabel";
import { FileScopeContext } from "../FileReference";
import { FigureReveal, pluralMessage, SourceStrip, type ShelfPaper } from "../ResearchCards";
import { discoveredPapers, linkedPapers, paperKey, type CitedPaper, type PaperMeta } from "../../researchActivity";
import { Md } from "../Md";
import type { TabOpenIntent } from "../../tabPreview";
import { Boundary } from "../ui/Boundary";
import { SwarmIcon } from "../swarm/SwarmIcon";
import {
  TurnStatusRow,
  PlainToolRun,
  reportPaths,
  shelvedPapers,
  literatureSearches,
  knownRunIds,
  ResearchToolRun,
  type OpenSubagent,
} from "./ToolRows";
import { PromptCard } from "./PromptCard";
import type { DelegateRow } from "../../delegates";
import { SteerUserBubble } from "./MessageAttachments";

export const USER_MESSAGE_BUBBLE_CLASS_NAME = "bg-panel rounded-2xl py-2.5 px-4 text-base leading-normal whitespace-pre-wrap wrap-anywhere";

interface ReceiptItem {
  icon: React.ReactNode;
  label: string;
}

function turnReceipt(parts: ChatPart[], figures: number, runExperimentName?: (runId: string) => string): ReceiptItem[] {
  const papers = new Map<string, ShelfPaper>();
  const runs = new Set<string>();
  const reports = new Set<string>();
  let searches = 0;
  let searchSource: ShelfPaper["source"] | null = null;
  for (const part of parts) {
    if (part.type !== "tool") continue;
    const activity = toolActivity(part);
    for (const paper of shelvedPapers(part, activity)) papers.set(`${paper.source}:${paper.id}`, paper);
    searches += literatureSearches(activity);
    if (literatureSearches(activity) > 0) searchSource ??= activity.litCall?.source ?? null;
    if (part.state?.status !== "error") for (const runId of knownRunIds(activity, runExperimentName)) runs.add(runId);
    if (part.state?.status === "completed") for (const report of reportPaths(activity)) reports.add(report);
  }

  const icon = (Icon: typeof FlaskConical) => <Icon size={16} strokeWidth={1.75} aria-hidden="true" className="shrink-0 text-muted" />;
  const logo = (source: ShelfPaper["source"]) => <LitSourceLogo source={source} size={16} decorative />;
  const count = (value: number, one: (params: { count: string }) => string, other: (params: { count: string }) => string) =>
    pluralMessage(value, one, other)({ count: fmtNumber(value) });
  const items: ReceiptItem[] = [];
  const firstPaper = papers.values().next().value;
  if (firstPaper) items.push({ icon: logo(firstPaper.source), label: count(papers.size, m.chat_receipt_papers_one, m.chat_receipt_papers_other) });
  else if (searches > 0 && searchSource) items.push({ icon: logo(searchSource), label: count(searches, m.chat_receipt_searches_one, m.chat_receipt_searches_other) });
  if (runs.size > 0) items.push({ icon: icon(FlaskConical), label: count(runs.size, m.chat_receipt_runs_one, m.chat_receipt_runs_other) });
  if (reports.size > 0) items.push({ icon: icon(NotebookText), label: count(reports.size, m.chat_receipt_reports_one, m.chat_receipt_reports_other) });
  if (figures > 0) items.push({ icon: icon(ChartSpline), label: count(figures, m.chat_receipt_figures_one, m.chat_receipt_figures_other) });
  return items;
}

function answerSources(answer: ChatPart[], turnParts: ChatPart[]): CitedPaper[] {
  const read = new Map<string, ShelfPaper>();
  for (const part of turnParts) {
    if (part.type !== "tool") continue;
    for (const paper of shelvedPapers(part, toolActivity(part))) read.set(paperKey(paper.source, paper.id), paper);
  }
  const text = answer.flatMap((part) => part.type === "text" && part.text ? [part.text] : []).join("\n");
  return linkedPapers(text).map((paper) => {
    const fetched = read.get(paperKey(paper.source, paper.id));
    return { ...paper, read: Boolean(fetched), output: fetched?.output };
  });
}

const TURN_FIGURE_PATH = /\bartifacts\/[^\s"'`)<>]+\.(?:svg|png|jpe?g|gif|webp)\b/i;

function useTurnFigures(messages: ChatMessage[], finished: boolean): string[] {
  const projectId = useContext(FileScopeContext)?.projectId ?? "";
  const text = useMemo(() => finished
    ? messages.flatMap((message) => message.parts).map((part) => [
      part.text,
      part.state?.output,
      JSON.stringify(part.state?.input ?? ""),
    ].join("\n")).join("\n")
    : "", [messages, finished]);
  const mentioned = TURN_FIGURE_PATH.test(text);
  const { getArtifactsQuery } = useWorkspace().queries;
  const artifacts = useQuery({ ...getArtifactsQuery(projectId), enabled: Boolean(projectId) && mentioned }).data;
  return useMemo(() => {
    if (!artifacts || !mentioned) return [];
    const start = messages[0].createdAt - 1_000;
    const end = (messages.at(-1)?.completedAt ?? Date.now()) + 5_000;
    const files: string[] = [];
    const visit = (entries: ArtifactEntry[]) => {
      for (const entry of entries) {
        if (entry.children) visit(entry.children);
        if (!entry.isDir && entry.presentation === "image" && entry.modifiedAt >= start && entry.modifiedAt <= end && text.includes(entry.path)) files.push(entry.path);
      }
    };
    visit(artifacts.entries);
    return files;
  }, [artifacts, mentioned, messages, text]);
}

type WorkTurn = { id: string; parts: ChatPart[] };

type WorkSegment =
  | { kind: "work"; key: string; turns: WorkTurn[]; elapsed: number | null; replyOnly?: boolean }
  | { kind: "part"; key: string; part: ChatPart };

function formatWorkDuration(elapsed: number | null): string | null {
  if (elapsed === null) return null;
  return elapsed < 60_000 || elapsed >= 3_600_000
    ? fmtDuration(elapsed)
    : m.chat_work_duration({ minutes: fmtNumber(Math.floor(elapsed / 60_000)), seconds: fmtNumber(Math.floor(elapsed / 1000) % 60) });
}

function containsPartId(parts: ChatPart[], id: string): boolean {
  return parts.some((part) => part.id === id || (part.children ? containsPartId(part.children, id) : false));
}

function partitionWork(
  work: WorkTurn[],
  messages: ChatMessage[],
  streaming: boolean,
  activePermissionId: string | null | undefined,
): WorkSegment[] {
  const lastMessage = messages[messages.length - 1];
  const totalElapsed = messages.reduce<number | null>((total, turn) => {
    const end = turn.completedAt ?? (streaming && turn.id === lastMessage.id ? Date.now() : null);
    return end === null ? total : (total ?? 0) + Math.max(0, end - turn.createdAt);
  }, null);
  const hasSteer = work.some((turn) => turn.parts.some((part) => part.type === "steer"));
  if (!hasSteer) {
    return work.length > 0
      ? [{ kind: "work", key: messages[0].id, turns: work, elapsed: totalElapsed }]
      : [];
  }
  const msgById = new Map(messages.map((turn) => [turn.id, turn]));
  const segments: WorkSegment[] = [];
  let currentTurns: WorkTurn[] = [];
  let currentStart: number | null = messages[0]?.createdAt ?? null;
  let foldIndex = 0;
  const pushFold = (endedAt: number | null) => {
    if (currentTurns.length === 0) return;
    const previous = segments.at(-1);
    let replyOnly = false;
    if (previous?.kind === "part" && previous.part.type === "steer" && !previous.part.orx) {
      const first = currentTurns[0];
      const visible = first.parts.filter((part) => partIsVisible(part, activePermissionId));
      const reply = visible.at(0);
      if (reply?.type === "text" && reply.text && !reply.orx) {
        replyOnly = currentTurns.length === 1 && visible.length === 1;
        if (!replyOnly) {
          segments.push({ kind: "part", key: reply.id, part: reply });
          if (visible.length === 1) currentTurns.shift();
          else first.parts = first.parts.filter((part) => part !== reply);
        }
      }
    }
    const elapsed = currentStart !== null && endedAt !== null ? Math.max(0, endedAt - currentStart) : null;
    segments.push({
      kind: "work",
      key: foldIndex === 0 ? messages[0].id : `${messages[0].id}:work:${foldIndex}`,
      turns: currentTurns,
      replyOnly,
      elapsed,
    });
    foldIndex += 1;
    currentTurns = [];
  };
  for (const turn of work) {
    const msg = msgById.get(turn.id);
    if (currentStart === null && msg) currentStart = msg.createdAt;
    let chunk: ChatPart[] = [];
    for (const part of turn.parts) {
      if (part.type === "steer") {
        if (chunk.some((item) => partIsVisible(item, activePermissionId))) {
          currentTurns.push({ id: turn.id, parts: chunk });
        }
        chunk = [];
        pushFold(part.sentAt ?? null);
        segments.push({ kind: "part", key: part.id, part });
        currentStart = part.sentAt ?? null;
      } else {
        chunk.push(part);
      }
    }
    if (chunk.some((item) => partIsVisible(item, activePermissionId))) {
      currentTurns.push({ id: turn.id, parts: chunk });
    }
  }
  const end = lastMessage.completedAt ?? (streaming ? Date.now() : null);
  pushFold(end);
  return segments;
}

function WorkFold({
  foldKey,
  replyOnly,
  turns,
  elapsed,
  messageId,
  checkinAt,
  latestCheckin,
  foldAnswer,
  answerBlock,
  footer,
  figures,
  projectId,
  artifactUrl,
  openFigure,
  options,
}: {
  foldKey: string;
  replyOnly?: boolean;
  turns: WorkTurn[];
  elapsed: number | null;
  messageId: string;
  checkinAt?: number;
  latestCheckin?: boolean;
  foldAnswer: boolean;
  answerBlock: React.ReactNode;
  footer: React.ReactNode;
  figures: string[];
  projectId: string | undefined;
  artifactUrl: (projectId: string, path: string) => string;
  openFigure: (path: string, intent: TabOpenIntent) => void;
  options: Parameters<typeof renderParts>[1];
}) {
  const [chosen, setChosen] = useState(() => options.expansionState?.get(foldKey));
  const expanded = chosen ?? (latestCheckin === true || replyOnly === true);
  const [opened, setOpened] = useState(false);
  const hasOpened = opened || expanded;
  useLayoutEffect(() => {
    if (options.revealNonce === undefined) return;
    if (options.revealPartId && !turns.some((turn) => containsPartId(turn.parts, options.revealPartId!))) return;
    options.expansionState?.set(foldKey, true);
    setOpened(true);
    setChosen(true);
  }, [options.revealNonce, options.revealPartId, options.expansionState, foldKey, turns]);
  const toggle = () => {
    setOpened(true);
    options.expansionState?.set(foldKey, !expanded);
    setChosen(!expanded);
  };
  const duration = formatWorkDuration(elapsed);
  const receipt = turnReceipt(turns.flatMap((turn) => turn.parts), figures.length, options.runExperimentName);
  const update = checkinAt === undefined ? null : m.chat_director_update({ time: fmtClock(checkinAt) });
  const updateLabel = (
    <>
      <SwarmIcon size={16} className="shrink-0 text-accent-teal" />
      <span className="min-w-0 truncate">{update}</span>
    </>
  );
  return (
    <div className={`turn-work ${foldAnswer ? "" : "mb-4"}`}>
      {update !== null ? (turns.length > 0 || foldAnswer ? (
        <button
          type="button"
          className="flex w-fit max-w-full items-center gap-2 rounded-full bg-panel py-1.5 ps-3 pe-2.5 text-start text-base text-subtext cursor-pointer hover:bg-surface hover:text-text focus-visible:outline-2 focus-visible:outline-focus"
          aria-expanded={expanded}
          data-work-toggle
          onClick={toggle}
        >
          {updateLabel}
          <ChevronDown size={14} aria-hidden="true" className={`shrink-0 text-muted transition-transform duration-200 ease-standard motion-reduce:transition-none ${expanded ? "rotate-180" : ""}`} />
        </button>
      ) : (
        <div className="flex w-fit max-w-full items-center gap-2 rounded-full bg-panel py-1.5 ps-3 pe-3.5 text-base text-subtext">{updateLabel}</div>
      )) : (
        <button
          type="button"
          className="flex w-full items-center gap-1.5 border-b border-border/50 pb-2 text-start text-base text-subtext cursor-pointer hover:text-text focus-visible:outline-2 focus-visible:outline-focus"
          aria-expanded={expanded}
          data-work-toggle
          onClick={toggle}
        >
          {receipt.length > 0 ? (
            <span className="min-w-0">
              {[...receipt, ...(duration === null ? [] : [{ icon: null, label: duration }])].map((item, index) => (
                <Fragment key={item.label}>
                  {index > 0 && <span className="text-muted"> · </span>}
                  <span className="inline-flex items-center gap-1.5 align-top">{item.icon}{item.label}</span>
                </Fragment>
              ))}
            </span>
          ) : (
            <span>{duration === null ? m.chat_work_details() : m.chat_worked_for({ duration })}</span>
          )}
          <ChevronRight size={16} className={`shrink-0 text-muted transition-transform duration-200 ease-standard motion-reduce:transition-none ${expanded ? "rotate-90" : ""}`} />
        </button>
      )}
      <div className={`tool-group-disclosure ${expanded ? "open" : ""}`} aria-hidden={!expanded} inert={!expanded}>
        <div className="tool-group-disclosure-inner">
          <div className="turn-work-content flex flex-col gap-4 pt-4">
            {hasOpened && turns.map((turn, turnIndex) => (
              <div key={`${turn.id}-${turnIndex}`}>{renderParts(turn.parts, { ...options, predictTextTail: false, pendingTailToolId: turn.id === messageId ? options.pendingTailToolId : null })}</div>
            ))}
            {hasOpened && projectId && figures.length > 0 && (
              <FigureReveal
                figures={figures}
                src={(path) => artifactUrl(projectId, path)}
                onOpen={options.onOpenFile && openFigure}
                expansionState={options.expansionState}
                expansionKey={`figures:${foldKey}`}
              />
            )}
            {hasOpened && foldAnswer && <div>{answerBlock}{footer}</div>}
          </div>
        </div>
      </div>
    </div>
  );
}

export function AssistantTurn({ messages, response, checkinAt, latestCheckin, foldAnswer, footer, options }: {
  messages: ChatMessage[];
  response: ReturnType<typeof splitResponseParts>;
  checkinAt?: number;
  latestCheckin?: boolean;
  foldAnswer: boolean;
  footer: React.ReactNode;
  options: Parameters<typeof renderParts>[1];
}) {
  const streaming = options.predictTextTail ?? false;
  const { work, answer, answerMessageId } = response;
  const message = messages[messages.length - 1];
  const answerOptions = { ...options, predictTextTail: streaming && answerMessageId === message.id };
  const [, tick] = useState(0);
  const finished = !streaming || message.completedAt != null;
  const figures = useTurnFigures(messages, finished && work.length > 0);
  const { artifactUrl } = useWorkspace().api;
  const projectId = useContext(FileScopeContext)?.projectId;
  useEffect(() => {
    if (!streaming || message.completedAt != null || work.length === 0 || checkinAt !== undefined) return;
    const timer = window.setInterval(() => tick((value) => value + 1), 1000);
    return () => window.clearInterval(timer);
  }, [streaming, message.completedAt, work.length, checkinAt]);
  if (work.length === 0 && checkinAt === undefined) return <>{renderParts(answer, answerOptions)}</>;
  const turnParts = [...work.flatMap((turn) => turn.parts), ...answer];
  const sources = finished ? answerSources(answer, turnParts) : [];
  const openFigure = (path: string, intent: TabOpenIntent) => options.onOpenFile?.(`artifacts/${path}`, undefined, undefined, undefined, intent);
  const answerBlock = (
    <div className="turn-answer">
      {renderParts(answer, answerOptions)}
      {sources.length > 0 && (
        <SourceStrip
          papers={sources}
          discovered={discoveredPapers(turnParts.flatMap((part) => part.type === "tool" && part.state?.output ? [part.state.output] : []))}
        />
      )}
    </div>
  );
  const segments = partitionWork(work, messages, streaming, options.activePermissionId).flatMap((segment): WorkSegment[] => {
    if (segment.kind === "part") return [segment];
    const isNotice = (part: ChatPart) => part.tool === "error";
    const notices = segment.turns.flatMap((turn) => turn.parts.filter(isNotice)
      .map((part): WorkSegment => ({ kind: "part", key: `${turn.id}:${part.id}`, part })));
    if (notices.length === 0) return [segment];

    const turns = segment.turns
      .map((turn) => ({ ...turn, parts: turn.parts.filter((part) => !isNotice(part)) }))
      .filter((turn) => turn.parts.some((part) => partIsVisible(part, options.activePermissionId)));
    return turns.length > 0 ? [{ ...segment, turns }, ...notices] : notices;
  });
  const firstWorkIndex = segments.findIndex((segment) => segment.kind === "work");
  const lastWorkIndex = segments.reduce((last, segment, index) => (segment.kind === "work" ? index : last), -1);
  const checkinFold = firstWorkIndex === -1 && checkinAt !== undefined;
  const answerFolded = foldAnswer && (firstWorkIndex !== -1 || checkinFold);
  return (
    <>
      {segments.map((segment, index) => segment.kind === "part" ? (
        <Fragment key={segment.key}>
          {renderParts([segment.part], { ...options, predictTextTail: false })}
        </Fragment>
      ) : (
        <WorkFold
          key={segment.key}
          foldKey={segment.key}
          replyOnly={segment.replyOnly}
          turns={segment.turns}
          elapsed={segment.elapsed}
          messageId={message.id}
          checkinAt={index === firstWorkIndex ? checkinAt : undefined}
          latestCheckin={latestCheckin}
          foldAnswer={foldAnswer && index === lastWorkIndex}
          answerBlock={answerBlock}
          footer={footer}
          figures={index === lastWorkIndex ? figures : []}
          projectId={projectId}
          artifactUrl={artifactUrl}
          openFigure={openFigure}
          options={options}
        />
      ))}
      {checkinFold && (
        <WorkFold
          foldKey={messages[0].id}
          turns={[]}
          elapsed={null}
          messageId={message.id}
          checkinAt={checkinAt}
          latestCheckin={latestCheckin}
          foldAnswer={foldAnswer}
          answerBlock={answerBlock}
          footer={footer}
          figures={[]}
          projectId={projectId}
          artifactUrl={artifactUrl}
          openFigure={openFigure}
          options={options}
        />
      )}
      {!answerFolded && answerBlock}
    </>
  );
}

export function renderParts(
  parts: ChatPart[],
  opts: {
    replies?: QuestionReplies;
    expansionState?: Map<string, boolean>;
    revealNonce?: number;
    revealPartId?: string;
    activePermissionId?: string | null;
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
    onOpenDelegate?: (sessionId: string) => void;
    predictTextTail?: boolean;
  },
): React.ReactNode[] {
  const {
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
    predictTextTail = false,
  } = opts;
  const visibleTail = parts
    .filter((part) => part.type !== "steer" && partIsVisible(part, activePermissionId))
    .at(-1);
  const rendered: React.ReactNode[] = [];
  let toolRun: ChatPart[] = [];
  let discoveredCache: Map<string, PaperMeta> | null = null;
  const discovered = () => discoveredCache ??= discoveredPapers(
    parts.flatMap((part) => part.type === "tool" && part.state?.output ? [part.state.output] : []),
  );
  const flushTools = () => {
    if (toolRun.length === 0) return;
    rendered.push(
      <Boundary key={`tg-${toolRun[0].id}`} name="work log" rev={toolRun.at(-1)} fallback={<PlainToolRun parts={toolRun} />}>
        <ResearchToolRun
          parts={toolRun}
          discovered={discovered}
          expansionState={expansionState}
          revealNonce={revealNonce}
          revealPartId={revealPartId}
          pendingTail={toolRun.some((part) => part.id === pendingTailToolId)}
          streaming={predictTextTail}
          onOpenSubagent={onOpenSubagent}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          onOpenSpawnedSession={onOpenSpawnedSession}
          runExperimentName={runExperimentName}
          onOpenExperiment={onOpenExperiment}
          experimentName={experimentName}
        />
      </Boundary>,
    );
    toolRun = [];
  };
  for (const part of parts) {
    if (!partIsVisible(part, activePermissionId)) continue;
    if (part.type === "tool" && part.tool === "api_error") {
      flushTools();
      rendered.push(<TurnStatusRow key={part.id} part={part} busy={false} recovering={false} temporaryApiError />);
      continue;
    }
    if (part.type === "tool") {
      const spawned = onOpenDelegate && delegatesAt?.get(part.id);
      if (!spawned) {
        toolRun.push(part);
        continue;
      }

      flushTools();
      toolRun.push(part);
      flushTools();
      rendered.push(
        <div key={`delegates-${part.id}`} className="my-3 flex flex-col gap-2">
          {spawned.map(({ session, status }) => <DelegateCard key={session.id} session={session} status={status} onOpen={onOpenDelegate} />)}
        </div>,
      );
      continue;
    }
    flushTools();
    if (part.type === "text")
      rendered.push(
        <Md
          key={part.id}
          partId={part.id}
          text={part.text!}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          predict={predictTextTail && part.id === visibleTail?.id}
        />,
      );
    else if (part.type === "steer") {
      const { orx } = part;
      const children = part.children ?? [];
      const receipt = part.state?.status === "accepted" ? m.chat_delivered()
        : part.state?.status === "unknown" ? m.chat_delivery_unconfirmed() : null;
      const steerImages = children
        .filter((child) => child.type === "image" && child.text)
        .map((child) => child.text ?? "");
      const steerAnnotations = children
        .filter((child) => child.type === "annotation" && child.text)
        .map((child) => ({ id: child.id, text: child.text ?? "" }));
      rendered.push(orx ? (
        <div key={part.id} className="my-2">
          <AgentMessageCard
            part={{ ...part, orx }}
            runExperimentName={runExperimentName}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
          />
        </div>
      ) : (
        <div key={part.id} className="msg-steer my-4 first:mt-0 last:mb-0 ms-auto flex w-fit max-w-[88%] flex-col items-end gap-1">
          <SteerUserBubble
            text={replies?.textById.get(part.id) ?? part.text ?? ""}
            question={replies?.questionById.get(part.id)}
            images={steerImages}
            annotations={steerAnnotations}
            className="max-w-full"
            bubbleClassName={USER_MESSAGE_BUBBLE_CLASS_NAME}
          />
          {receipt && <span role="status" className="pe-1 text-end text-xs text-subtext">{receipt}</span>}
        </div>
      ));
    }
    else if (part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved)
      continue;
    else if (part.type === "prompt" && part.prompt)
      rendered.push(
        <PromptCard
          key={part.id}
          part={part}
          questionText={replies?.questionById.get(part.id)}
          answerInTranscript={replies?.prompts.has(part.id)}
          onRespond={onRespond}
          onOpenFile={onOpenFile}
          onOpenPlan={onOpenPlan}
        />,
      );
  }
  flushTools();
  return rendered;
}
