import { Fragment, useContext, useEffect, useLayoutEffect, useMemo, useState } from "react";
import { useWorkspace } from "../../workspace";
import { AgentMessageCard } from "../AgentMessageCard";
import { useQuery } from "@tanstack/react-query";
import { m } from "../../paraglide/messages.js";
import { ChartSpline, ChevronRight, FlaskConical, NotebookText } from "lucide-react";
import {
  fmtNumber,
  fmtDuration,
  type ArtifactEntry,
  type ChatMessage,
  type ChatPart,
  type PromptAnswer,
} from "../../api";
import { partIsVisible, type splitResponseParts, type QuestionReplies } from "../../chatRendering";
import { LitSourceLogo } from "../LitSourceLogo";
import { toolActivity } from "../../worklog/activity";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "../../worklog/ActivityLabel";
import { FileScopeContext } from "../FileReference";
import { FigureReveal, pluralMessage, SourceStrip, type ShelfPaper } from "../ResearchCards";
import { discoveredPapers, linkedPapers, paperKey, type CitedPaper, type PaperMeta } from "../../researchActivity";
import { Md } from "../Md";
import type { TabOpenIntent } from "../../tabPreview";
import { Boundary } from "../ui/Boundary";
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

export const USER_MESSAGE_BUBBLE_CLASS_NAME = "bg-panel rounded-2xl py-2.5 px-4 text-base leading-normal whitespace-pre-wrap wrap-anywhere";

interface ReceiptItem {
  icon: React.ReactNode;
  label: string;
}

/** What a finished turn produced, for its fold line: papers it read (or the
 * searches, when it read none), runs, reports and figures. */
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

/** The papers an answer links, each marked with whether the turn fetched it. */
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

/** Images in the artifacts directory a finished turn wrote and named: written
 * while it ran, and mentioned in its calls or its answer. */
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

export function AssistantTurn({ messages, response, options }: {
  messages: ChatMessage[];
  response: ReturnType<typeof splitResponseParts>;
  options: Parameters<typeof renderParts>[1];
}) {
  const streaming = options.predictTextTail ?? false;
  const { work, answer, answerMessageId } = response;
  const message = messages[messages.length - 1];
  const answerOptions = { ...options, predictTextTail: streaming && answerMessageId === message.id };
  const key = messages[0].id;
  const [expanded, setExpanded] = useState(() => options.expansionState?.get(key) ?? false);
  const [hasOpened, setHasOpened] = useState(expanded);
  useLayoutEffect(() => {
    if (options.revealNonce === undefined) return;
    options.expansionState?.set(key, true);
    setHasOpened(true);
    setExpanded(true);
  }, [options.revealNonce, options.expansionState, key]);
  const [, tick] = useState(0);
  const finished = !streaming || message.completedAt != null;
  const figures = useTurnFigures(messages, finished && work.length > 0);
  const { artifactUrl } = useWorkspace().api;
  const projectId = useContext(FileScopeContext)?.projectId;
  useEffect(() => {
    if (!streaming || message.completedAt != null || work.length === 0) return;
    const timer = window.setInterval(() => tick((value) => value + 1), 1000);
    return () => window.clearInterval(timer);
  }, [streaming, message.completedAt, work.length]);
  if (work.length === 0) return <>{renderParts(answer, answerOptions)}</>;
  const elapsed = messages.reduce<number | null>((total, turn) => {
    const end = turn.completedAt ?? (streaming && turn.id === message.id ? Date.now() : null);
    return end === null ? total : (total ?? 0) + Math.max(0, end - turn.createdAt);
  }, null);
  const duration = elapsed === null ? null : elapsed < 60_000 || elapsed >= 3_600_000
    ? fmtDuration(elapsed)
    : m.chat_work_duration({ minutes: fmtNumber(Math.floor(elapsed / 60_000)), seconds: fmtNumber(Math.floor(elapsed / 1000) % 60) });
  const turnParts = [...work.flatMap((turn) => turn.parts), ...answer];
  const receipt = turnReceipt(work.flatMap((turn) => turn.parts), figures.length, options.runExperimentName);
  const sources = finished ? answerSources(answer, turnParts) : [];
  const openFigure = (path: string, intent: TabOpenIntent) => options.onOpenFile?.(`artifacts/${path}`, undefined, undefined, undefined, intent);
  return (
    <>
      <div className="turn-work mb-4">
        <button
          type="button"
          className="flex w-full items-center gap-1.5 border-b border-border/50 pb-2 text-start text-base text-subtext cursor-pointer hover:text-text focus-visible:outline-2 focus-visible:outline-focus"
          aria-expanded={expanded}
          data-work-toggle
          onClick={() => { setHasOpened(true); options.expansionState?.set(key, !expanded); setExpanded(!expanded); }}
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
        <div className={`tool-group-disclosure ${expanded ? "open" : ""}`} aria-hidden={!expanded} inert={!expanded}>
          <div className="tool-group-disclosure-inner">
            <div className="turn-work-content flex flex-col gap-4 pt-4">
              {hasOpened && work.map((turn) => (
                <div key={turn.id}>{renderParts(turn.parts, { ...options, predictTextTail: false, pendingTailToolId: turn.id === message.id ? options.pendingTailToolId : null })}</div>
              ))}
              {hasOpened && projectId && figures.length > 0 && (
                <FigureReveal
                  figures={figures}
                  src={(path) => artifactUrl(projectId, path)}
                  onOpen={options.onOpenFile && openFigure}
                  expansionState={options.expansionState}
                  expansionKey={`figures:${key}`}
                />
              )}
            </div>
          </div>
        </div>
      </div>
      <div className="turn-answer">
        {renderParts(answer, answerOptions)}
        {sources.length > 0 && (
          <SourceStrip
            papers={sources}
            discovered={discoveredPapers(turnParts.flatMap((part) => part.type === "tool" && part.state?.output ? [part.state.output] : []))}
          />
        )}
      </div>
    </>
  );
}

/** Shared assistant-parts renderer, reused for a message body and (recursively)
 * for a sub-agent's nested transcript. Coalesces consecutive tool parts into one
 * collapsed group, including clickable sub-agent rows. Text and prompts break
 * a run and render inline; reasoning parts are never rendered. */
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
    onRespond?: (answer: PromptAnswer) => Promise<boolean>;
    onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
    onOpenSubagent?: OpenSubagent;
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
    predictTextTail = false,
  } = opts;
  // A steer never becomes the tail — the streaming caret belongs on the
  // assistant text it interrupted.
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
    // A part that renders nothing must not break a tool run either — e.g. the
    // empty reasoning parts encrypted-thinking models produced (stored
    // transcripts predating the ingest-side skip still carry them), or a
    // resolved permission card. Without this, each invisible part splits
    // consecutive tools into single-row groups.
    if (!partIsVisible(part, activePermissionId)) continue;
    if (part.type === "tool" && part.tool === "api_error") {
      flushTools();
      rendered.push(<TurnStatusRow key={part.id} part={part} busy={false} recovering={false} temporaryApiError />);
      continue;
    }
    if (part.type === "tool") {
      toolRun.push(part);
      continue;
    }
    flushTools();
    // The visibility skip above guarantees text parts here are non-empty and
    // that reasoning parts never reach this point.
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
        // A message the user sent into this turn while it ran — the same bubble a
        // user message gets, sitting where the agent received it.
        <div
          key={part.id}
          dir="auto"
          role="note"
          aria-label={m.chat_panel_you_mid_task()}
          className={`msg-steer my-4 first:mt-0 last:mb-0 ms-auto w-fit max-w-[88%] ${USER_MESSAGE_BUBBLE_CLASS_NAME}`}
        >
          {replies?.questionById.has(part.id) && <div className="mb-1 truncate text-subtext">{replies.questionById.get(part.id)}</div>}
          {replies?.textById.get(part.id) ?? part.text}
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
