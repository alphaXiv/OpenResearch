import { Fragment, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { WorkspaceDomContext } from "../../WorkspaceDom";
import { harnessDisplayName } from "../../modelSelection";
import { LOCAL_ERROR_PART_ID } from "../../queries/chatState";
import { m } from "../../paraglide/messages.js";
import { autoDir } from "../../i18n";
import { ChevronRight, CircleX, Gauge, Hourglass, LogIn, TriangleAlert, WifiOff } from "lucide-react";
import { fmtNumber, type ChatPart, type ChatToolState, type FailureCause, type Harness } from "../../api";
import { isParentUpdate, parentUpdateText, isUsageLimitPart, isModelAccessLimitPart } from "../../chatRendering";
import { recoveryAction as parseRecoveryAction, retryStatusLabel } from "../../chatRecovery";
import { parseOrxLit } from "../LitSourceLogo";
import {
  activityInProgress,
  inputString,
  plainActivity,
  toolActivity,
  type ToolActivity,
} from "../../worklog/activity";
import {
  MoreSteps,
  ToolActivityLabel,
  type OpenTranscriptFile,
  type OpenTranscriptTarget,
} from "../../worklog/ActivityLabel";
import { ToolActivityIcon } from "../../worklog/glyphs";
import { baseName } from "../../worklog/steps";
import { codeSummary, leadActivity, mixedSummary } from "../../worklog/summary";
import { PaperShelf, pluralMessage, ReportCard, RunCard, type ShelfPaper } from "../ResearchCards";
import type { PaperMeta } from "../../researchActivity";
import { Md } from "../Md";
import { tabOpenGestureHandlers, type TabOpenIntent } from "../../tabPreview";
import { Button, Spinner } from "../ui";
import { Disclosure } from "./Disclosure";

const TOOL_LINE_CLASS_NAME = "tool-line flex-1 min-w-0 line-clamp-2 break-words text-base leading-6";
export const TOOL_OUTPUT_CLASS_NAME = "tool-output py-1.5 px-2.5 font-mono text-xs text-subtext whitespace-pre-wrap wrap-anywhere max-h-65 overflow-y-auto bg-background border border-border-variant rounded-sm";

export type OpenSubagent = (
  spawnPartId: string,
  label: string | undefined,
  intent: TabOpenIntent,
) => void;

export function cleanToolError(value: string): string {
  return value
    .replace(/^Exit code \d+\s*/i, "")
    .split("\n")
    .filter((line) => !/^\s*\[orx-(?:run|experiment):[^\]]+\]\s*$/.test(line))
    .join("\n")
    .trim();
}

function emptyToolInput(input: unknown): boolean {
  if (input == null) return true;
  return typeof input === "object" && !Array.isArray(input) && Object.keys(input).length === 0;
}

const TOOL_LABEL_DWELL_MS = 250;

/** Hold each in-progress tool label on screen for a minimum dwell before
 * swapping to the next, so a burst of sub-second calls reads as a steady
 * sequence instead of a flicker. Activation and deactivation are immediate —
 * only label→label swaps are paced — and the swap always lands on the latest
 * activity, skipping intermediates that expired within one dwell. */
function useDwelledActivity(activity: ToolActivity | null, provisional: boolean): ToolActivity | null {
  const [shown, setShown] = useState<ToolActivity | null>(activity);
  const shownAt = useRef(Date.now());
  const latest = useRef(activity);
  useEffect(() => {
    // Updated in the effect (not during render) so discarded concurrent
    // renders can't leak into the pending swap's timer.
    latest.current = activity;
    if (activity?.label === shown?.label) return;
    // A provisional activity (its call not yet classifiable) never replaces a
    // real label — hold the previous one until the call resolves. It still
    // paints when there is nothing better to show.
    if (provisional && activity != null && shown != null) return;
    if (activity == null || shown == null) {
      shownAt.current = Date.now();
      setShown(activity);
      return;
    }
    const remaining = TOOL_LABEL_DWELL_MS - (Date.now() - shownAt.current);
    if (remaining <= 0) {
      shownAt.current = Date.now();
      setShown(activity);
      return;
    }
    const timeout = window.setTimeout(() => {
      shownAt.current = Date.now();
      setShown(latest.current);
    }, remaining);
    return () => window.clearTimeout(timeout);
  }, [activity, shown, provisional]);
  // Same-label activities pass through fresh: the dwell paces label swaps
  // only, so metadata that resolves later (run ids, file refs) isn't held
  // back with a stale copy.
  return activity != null && activity.label === shown?.label ? activity : shown;
}

const TOOL_TAIL_SHIMMER_DELAY_MS = 160;
function useDelayedToolShimmer(active: boolean): boolean {
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    if (!active) {
      setVisible(false);
      return;
    }
    const timeout = window.setTimeout(
      () => setVisible(true),
      TOOL_TAIL_SHIMMER_DELAY_MS,
    );
    return () => window.clearTimeout(timeout);
  }, [active]);

  return active && visible;
}

interface SquashedToolPart {
  part: ChatPart;
  activity: ToolActivity;
  count: number;
}

function squashableToolPartKey(part: ChatPart, activity: ToolActivity): string | null {
  if (isSubagentPart(part) || part.state?.status !== "completed") return null;
  return JSON.stringify([
    activity.kind,
    activity.label,
    activity.files ?? null,
    activity.more ?? null,
    activity.command ?? null,
    activity.litCall?.kind === "paper" ? activity.litCall.id ?? null : null,
    activity.runIds ?? null,
    activity.experimentIds ?? null,
    activity.spawnedSessionIds ?? null,
    activity.queries ?? null,
  ]);
}

function squashToolParts(parts: ChatPart[]): SquashedToolPart[] {
  const squashed: SquashedToolPart[] = [];
  let previousKey: string | null = null;
  for (const part of parts) {
    const activity = toolActivity(part);
    const key = squashableToolPartKey(part, activity);
    const previous = squashed.at(-1);
    if (key && previous && previousKey === key) {
      previous.count++;
    } else {
      squashed.push({ part, activity, count: 1 });
    }
    previousKey = key;
  }
  return squashed;
}

export type FailureInput = NonNullable<ChatToolState["input"]>;

/** How a chat answers a failed turn: the agent or account it ran on, and what fixes a cause here, if anything does. */
export interface FailureActions {
  agent: (input: FailureInput) => Harness | undefined;
  fix: (cause: FailureCause, input: FailureInput) => (() => void) | undefined;
}

const FAILURE_LABEL: Record<FailureCause, (agent?: string) => string> = {
  sign_in: (agent) => agent ? m.chat_failure_signed_out({ name: autoDir(agent) }) : m.onboarding_not_signed_in(),
  usage_limit: () => m.chat_session_limit_reached(),
  credits: () => m.chat_failure_credits(),
  model_unavailable: () => m.chat_model_unavailable(),
  context_full: () => m.chat_failure_context_full(),
  overloaded: () => m.chat_failure_overloaded(),
  network: () => m.chat_panel_temporary_api_error(),
};

const FIX_LABEL: Partial<Record<FailureCause, () => string>> = {
  sign_in: () => m.harness_setup_login(),
  model_unavailable: () => m.model_picker_choose_model(),
  context_full: () => m.usage_compact(),
};

export function isSignInFailure(part: ChatPart) {
  return part.state?.input?.cause === "sign_in";
}

export function TurnStatusRow({
  part,
  busy,
  recovering,
  onRecover,
  failure,
  usageLimited = false,
  temporaryApiError = false,
}: {
  part: ChatPart;
  usageLimited?: boolean;
  temporaryApiError?: boolean;
  busy: boolean;
  recovering: boolean;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
}) {
  const input = part.state?.input;
  const nextRetryAt = input?.nextRetryAt ?? null;
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (typeof nextRetryAt !== "number") return;
    setNow(Date.now());
    if (nextRetryAt <= Date.now()) return;
    const timer = window.setInterval(() => {
      const current = Date.now();
      setNow(current);
      if (current >= nextRetryAt) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [nextRetryAt]);
  if (part.id === "turn-retry") {
    const label = retryStatusLabel(input ?? {}, now);
    return (
      <div className="turn-retry-row mt-4 flex items-center gap-2 py-1 px-1 text-sm text-subtext">
        <Spinner />
        <span>{label}</span>
      </div>
    );
  }
  const action = parseRecoveryAction(input?.recoveryAction);
  const turnId = input?.turnId;
  const reportedCause = input?.cause;
  const cause = isSignInFailure(part) ? "sign_in"
    : reportedCause && Object.hasOwn(FAILURE_LABEL, reportedCause) ? reportedCause
    : isModelAccessLimitPart(part) ? "model_unavailable" : usageLimited ? "usage_limit" : temporaryApiError ? "network" : undefined;
  const agent = input && failure?.agent(input);
  const errorMessage = cleanToolError(part.state?.error || "");
  const errorHeadline = errorMessage.split("\n", 1)[0].trim();
  const label = cause ? FAILURE_LABEL[cause](agent && (agent.profile?.name ?? harnessDisplayName(agent)))
    : errorHeadline || m.chat_turn_incomplete();
  const Icon = cause === "network" ? WifiOff : cause === "overloaded" ? Hourglass : cause === "sign_in" ? LogIn : cause === "usage_limit" ? Gauge : TriangleAlert;
  const quiet = cause === "network" || cause === "overloaded";
  const fixLabel = cause && FIX_LABEL[cause];
  const fix = fixLabel && input && failure?.fix(cause, input);
  // While the agent is signed out, only signing in, here or in the composer, sends the turn again.
  const waitsForSignIn = cause === "sign_in" && agent?.authState === "needsLogin";
  const recover = onRecover && turnId && (action === "retry" || action === "continue") && !waitsForSignIn
    ? action
    : undefined;
  return (
    <div className="turn-failure mt-4 text-base text-subtext">
      <div className="flex items-center justify-between gap-3">
        <p className="m-0 flex items-center gap-2">
          <Icon size={18} className={quiet ? "shrink-0 text-subtext" : "shrink-0 text-accent-red"} aria-hidden="true" />
          <span>{label}</span>
        </p>
        {cause === "sign_in" && fix && (
          <Button type="button" size="small" variant="primary" className="shrink-0" disabled={busy || recovering} onClick={fix} aria-haspopup="dialog">
            {m.harness_setup_login()}
          </Button>
        )}
      </div>
      {((fix && cause !== "sign_in") || recover) && (
        <div className="mt-2 flex flex-wrap items-center gap-2">
          {fix && cause !== "sign_in" && (
            <Button type="button" size="small" variant="primary" disabled={busy || recovering} onClick={fix}>
              {fixLabel()}
            </Button>
          )}
          {recover && turnId && (
            <Button type="button" size="small" disabled={busy || recovering} onClick={() => onRecover?.(turnId, recover)}>
              {recovering ? m.chat_starting() : cause === "usage_limit" ? m.chat_try_again() : recover === "retry" ? m.app_retry() : m.chat_continue()}
            </Button>
          )}
        </div>
      )}
      {errorMessage && errorMessage !== label && (
        <Disclosure id={`${part.id}:${turnId ?? ""}`} className="group/limit mt-2">
          <summary className="flex w-fit max-w-full items-center gap-1.5 cursor-pointer list-none rounded-sm text-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
            <ChevronRight size={14} className="shrink-0 text-text transition-transform duration-120 ease-standard group-open/limit:rotate-90 motion-reduce:transition-none" aria-hidden="true" />
            <span>{m.onboarding_error_details()}</span>
          </summary>
          <pre className="mt-2 rounded-md bg-surface p-2 text-sm font-mono whitespace-pre-wrap wrap-anywhere">
            {errorMessage}
          </pre>
        </Disclosure>
      )}
    </div>
  );
}

/** A tool run that failed to draw, one row per call as it reads without the work log's recognizers. */
export function PlainToolRun({ parts }: { parts: ChatPart[] }) {
  return parts.map((part) => {
    const activity = plainActivity(part);
    const label = part.state?.status === "running" ? activity.progressLabel ?? activity.label : activity.label;
    return (
      <div key={part.id} data-part-id={part.id} className="tool-row flex items-start gap-2 min-w-0 py-1 px-1">
        <ToolActivityIcon activity={activity} className="text-muted" />
        <span className={`${TOOL_LINE_CLASS_NAME} text-subtext`} title={activity.command}>{label}</span>
      </div>
    );
  });
}

/** Routine successful calls are static activity rows. Only failures disclose
 * raw command/output, because that detail is useful for diagnosis. */
function ToolRow({
  part,
  expansionState,
  revealNonce,
  revealPartId,
  activity,
  repeatCount = 1,
  quiet = false,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
}: {
  part: ChatPart;
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  revealPartId?: string;
  activity: ToolActivity;
  repeatCount?: number;
  /** Supporting work, such as reading code, drawn a step dimmer than research. */
  quiet?: boolean;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const { state } = part;
  const failed = state?.status === "error";
  const errorMessage = cleanToolError(state?.error || state?.output || "");
  const hasDetail = failed && Boolean(errorMessage);
  const key = `error:${part.id}`;
  const [detailOpen, setDetailOpen] = useState(() => expansionState?.get(key) ?? false);
  useLayoutEffect(() => {
    if (revealNonce === undefined || !hasDetail || part.id !== revealPartId) return;
    expansionState?.set(key, true);
    setDetailOpen(true);
  }, [revealNonce, revealPartId, hasDetail, expansionState, key, part.id]);
  const detailId = elementId(`tool-error-${part.id.replace(/[^A-Za-z0-9_-]/g, "-")}`);
  if (part.id === LOCAL_ERROR_PART_ID) {
    return (
      <div className="local-error mt-4 flex items-start gap-2 text-base text-subtext">
        <TriangleAlert size={18} className="mt-0.5 shrink-0 text-accent-red" aria-hidden="true" />
        <span className="wrap-anywhere">{errorMessage}</span>
      </div>
    );
  }
  if (part.tool === "error") {
    return <TurnStatusRow part={part} busy={false} recovering={false} usageLimited={isUsageLimitPart(part)} />;
  }
  const line = (
    <>
      {failed && <span className="sr-only">{m.chat_panel_failed()} </span>}
      {failed ? (
        <span className="flex h-6 shrink-0 items-center text-accent-red">
          <CircleX size={16} strokeWidth={1.5} className="tool-kind-icon" aria-hidden="true" />
        </span>
      ) : (
        <ToolActivityIcon activity={activity} className="text-muted" />
      )}
      <span className={`${TOOL_LINE_CLASS_NAME} ${failed ? "text-accent-red group-hover/detail:text-text" : quiet ? "text-muted" : "text-subtext"}`} title={activity.command}>
        <ToolActivityLabel
          activity={activity}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          onOpenSpawnedSession={onOpenSpawnedSession}
          runExperimentName={runExperimentName}
          onOpenExperiment={onOpenExperiment}
          experimentName={experimentName}
        />
        {repeatCount > 1 && (
          <span className="tool-repeat-count ms-1 text-muted font-normal" title={m.a11y_identical_calls({ count: fmtNumber(repeatCount) })}>
            ×{repeatCount}
          </span>
        )}
      </span>
    </>
  );

  if (!hasDetail) {
    return <div data-part-id={part.id} className="tool-row flex items-start gap-2 min-w-0 py-1 px-1">{line}</div>;
  }

  return (
    <div data-part-id={part.id} className="tool-row tool-row-error flex flex-col min-w-0">
      <div
        className="group/detail flex items-start gap-2 w-fit max-w-full py-1 px-1 min-w-0 rounded-sm cursor-pointer hover:bg-surface"
        onClick={toggleUnlessControl(() => { expansionState?.set(key, !detailOpen); setDetailOpen(!detailOpen); })}
      >
        {line}
        <button
          type="button"
          data-row-toggle
          className="tool-row-detail-toggle inline-flex h-6 shrink-0 items-center justify-center p-0.5 rounded-sm cursor-pointer"
          aria-expanded={detailOpen}
          aria-controls={detailId}
          aria-label={detailOpen ? m.a11y_hide_error_details({ activity: activity.label }) : m.a11y_show_error_details({ activity: activity.label })}
        >
          <ChevronRight size={16} className={`text-accent-red transition-transform duration-120 ease-standard ${detailOpen ? "rotate-90" : ""}`} />
        </button>
      </div>
      {detailOpen && (
        <div className="tool-detail mt-1 me-0 mb-1 ms-6" id={detailId}>
          <div className={TOOL_OUTPUT_CLASS_NAME}>
            {errorMessage.slice(0, 20000)}
          </div>
        </div>
      )}
    </div>
  );
}

/** Toggles the row on click, unless a nested link or button without `data-row-toggle` was hit. */
function toggleUnlessControl(toggle: () => void) {
  return (event: React.MouseEvent<HTMLElement>) => {
    const control = (event.target as Element).closest("a, button, [role='button']");
    if (control && !control.hasAttribute("data-row-toggle")) return;
    toggle();
  };
}

/** Consecutive calls render as one Codex-style activity group: a readable
 * aggregate description and a collapsible list of semantic rows. */
function ToolGroup({
  parts,
  expansionState,
  revealNonce,
  revealPartId,
  pendingTail,
  streaming = false,
  summary,
  summaryMore,
  quiet = false,
  onOpenSubagent,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
}: {
  parts: ChatPart[];
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  revealPartId?: string;
  pendingTail?: boolean;
  streaming?: boolean;
  /** What the closed group says it did; "Used tools" when absent. */
  summary?: string;
  /** The other steps a summary that names one step leaves out. */
  summaryMore?: string[];
  quiet?: boolean;
  onOpenSubagent?: OpenSubagent;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
}) {
  const key = `tool:${parts[0].id}`;
  const [open, setOpen] = useState(() => expansionState?.get(key) ?? false);
  const [hasOpened, setHasOpened] = useState(open);
  const holdsRevealedPart = revealPartId !== undefined && findPartById(parts, revealPartId) !== null;
  useLayoutEffect(() => {
    if (revealNonce === undefined || !holdsRevealedPart) return;
    expansionState?.set(key, true);
    setOpen(true);
    setHasOpened(true);
  }, [revealNonce, holdsRevealedPart, expansionState, key]);
  const toggle = () => {
    setHasOpened(true);
    expansionState?.set(key, !open);
    setOpen(!open);
  };
  const displayParts = squashToolParts(parts);
  const activities = displayParts.map(({ activity }) => activity);
  const tail = pendingTail ? displayParts.at(-1) : streaming
    ? [...displayParts].reverse().find(({ part }) => isSubagentPart(part) && part.state?.status === "running")
    : undefined;
  const tailPart = tail?.part;
  const tailActivity = tail?.activity;
  const rawPending = tailPart?.state?.status !== "error"
    ? (tailActivity && activityInProgress(tailActivity)) ?? null
    : null;
  // Hold the prior label while a call lacks input, unless its name provides a
  // specific progress label already.
  const tailUnclassified = !!tailPart && tailPart.state?.status === "running" &&
    !rawPending?.progressLabel &&
    (emptyToolInput(tailPart.state.input) || (rawPending?.kind === "command" && !inputString(tailPart.state.input ?? {}, "command", "cmd")));
  const pendingActivity = useDwelledActivity(rawPending, tailUnclassified);
  const shimmering = useDelayedToolShimmer(pendingActivity != null);
  const iconActivity = pendingActivity ?? leadActivity(activities) ?? { kind: "command", label: m.chat_panel_used_tools() };
  const summaryLabel = pendingActivity
    ? pendingActivity.label
    : summary ?? m.chat_panel_used_tools();
  if (parts.length === 1) {
    if (isSubagentPart(parts[0])) {
      return (
        <div className="tool-group my-3.5 mx-0">
          <SubagentBlock
            part={parts[0]}
            pendingTail={pendingTail || (streaming && parts[0].state?.status === "running")}
            onOpenSubagent={onOpenSubagent}
          />
        </div>
      );
    }
    if (pendingActivity) {
      return (
        <div className="tool-group my-3.5 mx-0">
          <div className="tool-row flex items-start gap-2 min-w-0 py-1 px-1 text-base leading-6 text-subtext">
            <ToolActivityIcon activity={pendingActivity} className={shimmering ? "tool-running-shimmer-icon" : "text-muted"} />
            <span
              className={`${shimmering ? "tool-running-shimmer" : ""} min-w-0 line-clamp-2 break-words`}
              title={pendingActivity.command ?? summaryLabel}
            >
              <ToolActivityLabel
                activity={pendingActivity}
                onOpenFile={onOpenFile}
                onOpenRun={onOpenRun}
                onOpenSpawnedSession={onOpenSpawnedSession}
                runExperimentName={runExperimentName}
                onOpenExperiment={onOpenExperiment}
                experimentName={experimentName}
              />
            </span>
          </div>
        </div>
      );
    }
    return (
      <div className="tool-group my-3.5 mx-0">
        <ToolRow
          part={parts[0]}
          activity={displayParts[0].activity}
          quiet={quiet}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          onOpenSpawnedSession={onOpenSpawnedSession}
          runExperimentName={runExperimentName}
          onOpenExperiment={onOpenExperiment}
          experimentName={experimentName}
        />
      </div>
    );
  }

  return (
    <div className="tool-group my-3.5 mx-0">
      <div
        className={`tool-group-summary flex items-start gap-2 w-fit max-w-full py-1 px-1 text-base leading-6 text-start cursor-pointer ${quiet && !pendingActivity ? "text-muted" : "text-subtext"}`}
        onClick={toggleUnlessControl(toggle)}
      >
        <ToolActivityIcon activity={iconActivity} className={shimmering ? "tool-running-shimmer-icon" : "text-muted"} />
        {pendingActivity ? (
          <span
            className={`tool-group-label min-w-0 line-clamp-2 break-words ${shimmering ? "tool-running-shimmer" : ""}`}
            title={pendingActivity.command ?? summaryLabel}
          >
            <ToolActivityLabel
              activity={pendingActivity}
              onOpenFile={onOpenFile}
              onOpenRun={onOpenRun}
              onOpenSpawnedSession={onOpenSpawnedSession}
              runExperimentName={runExperimentName}
              onOpenExperiment={onOpenExperiment}
              experimentName={experimentName}
            />
          </span>
        ) : (
          <button
            type="button"
            className="tool-group-label min-w-0 whitespace-normal break-words cursor-pointer text-start"
            data-row-toggle
            aria-expanded={open}
          >
            {summaryLabel}
          </button>
        )}
        {!pendingActivity && summaryMore?.length ? <MoreSteps steps={summaryMore} className="h-6 items-center" /> : null}
        <button
          type="button"
          className="tool-group-chevron-button inline-flex h-6 shrink-0 items-center justify-center p-px cursor-pointer rounded-sm"
          data-row-toggle
          aria-expanded={open}
          aria-label={open ? m.chat_collapse_tool_activity() : m.chat_expand_tool_activity()}
        >
          <ChevronRight size={16} className={`tool-chevron text-muted transition-[transform,color] duration-120 ease-standard [&.open]:rotate-90 ${open ? "open" : ""}`} />
        </button>
      </div>
      <div
        className={`tool-group-disclosure ${open ? "open" : ""}`}
        aria-hidden={!open}
        inert={!open}
      >
        <div className="tool-group-disclosure-inner">
          <div className="tool-group-rows flex flex-col gap-px mt-0.5 me-0 mb-1 ms-6">
            {hasOpened && displayParts.map(({ part, count, activity }) => isSubagentPart(part) ? (
              <SubagentBlock
                key={part.id}
                part={part}
                pendingTail={(streaming && part.state?.status === "running") || (pendingTail && part.id === tailPart?.id)}
                onOpenSubagent={onOpenSubagent}
              />
            ) : (
              <ToolRow
                key={part.id}
                part={part}
                expansionState={expansionState}
                revealNonce={revealNonce}
                revealPartId={revealPartId}
                repeatCount={count}
                activity={activity}
                quiet={quiet}
                onOpenFile={onOpenFile}
                onOpenRun={onOpenRun}
                onOpenSpawnedSession={onOpenSpawnedSession}
                runExperimentName={runExperimentName}
                onOpenExperiment={onOpenExperiment}
                experimentName={experimentName}
              />
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

type ToolFacet = "literature" | "runs" | "experiments" | "guides" | "reports" | "code" | "other";

function toolFacet(part: ChatPart, activity: ToolActivity): ToolFacet {
  if (isSubagentPart(part) || activity.aside) return "other";
  if (activity.litCall) return "literature";
  switch (activity.kind) {
    case "run":
    case "log":
      return "runs";
    case "project":
      return "experiments";
    case "skill":
      return "guides";
    case "edit":
      return reportPaths(activity).length > 0 ? "reports" : "code";
    case "read":
    case "search":
    case "command":
      return "code";
    default:
      return "other";
  }
}

/** The Markdown files the agent wrote to the artifacts directory. */
export function reportPaths(activity: ToolActivity): string[] {
  if (activity.kind !== "edit") return [];
  return (activity.files ?? []).flatMap((file) => /(?:^|[\\/])artifacts[\\/].+\.md$/i.test(file.path) ? [file.path] : []);
}

/** The papers a call finished reading, which the shelf shows in place of its row. */
export function shelvedPapers(part: ChatPart, activity: ToolActivity): ShelfPaper[] {
  const lit = activity.litCall;
  if (lit?.kind !== "paper" || part.state?.status !== "completed") return [];
  const ids = activity.paperIds ?? (lit.id ? [lit.id] : []);
  return ids.map((id) => ({
    source: ids.length === 1 ? lit.source : parseOrxLit(["orx", "paper", id])?.source ?? lit.source,
    id,
    output: ids.length === 1 ? part.state?.output : undefined,
  }));
}

export function literatureSearches(activity: ToolActivity): number {
  return activity.litCall && activity.kind === "search" ? Math.max(1, activity.queries?.length ?? 0) : 0;
}

/** The runs a call names that this workspace knows. */
export function knownRunIds(activity: ToolActivity, runExperimentName?: (runId: string) => string): string[] {
  if (activity.kind !== "run" && activity.kind !== "log") return [];
  return (activity.runIds ?? []).filter((runId) => !runExperimentName || Boolean(runExperimentName(runId)));
}

function reportTitle(parts: ChatPart[], path: string): { title: string; lines: number | null } {
  for (const part of [...parts].reverse()) {
    const input = part.state?.input ?? {};
    const content = typeof input.content === "string" ? input.content : null;
    if (!content || !toolActivity(part).files?.some((file) => file.path === path)) continue;
    const heading = /^#\s+(.+)$/m.exec(content)?.[1]?.trim();
    return { title: heading || baseName(path), lines: content.replace(/\n$/, "").split("\n").length };
  }
  return { title: baseName(path), lines: null };
}

type ToolGroupProps = React.ComponentProps<typeof ToolGroup>;

/** A run of tool calls sorted by what the research did: papers read, runs
 * launched, reports written, then the code and other work that supported it.
 * The calls still pending sort last, where the current step shows. */
export function ResearchToolRun({ parts, pendingTail, discovered, ...props }: ToolGroupProps & {
  /** Papers `orx discover` found earlier in the message, for naming the papers read. */
  discovered: () => Map<string, PaperMeta>;
}) {
  const pendingId = pendingTail ? parts.at(-1)?.id : undefined;
  const facets = new Map<ToolFacet, ChatPart[]>();
  for (const part of parts) {
    const facet = toolFacet(part, toolActivity(part));
    facets.set(facet, [...(facets.get(facet) ?? []), part]);
  }
  const ordered = [...facets].sort(([, a], [, b]) =>
    Number(a.some((part) => part.id === pendingId)) - Number(b.some((part) => part.id === pendingId)));
  const group = (groupParts: ChatPart[], extra: Partial<ToolGroupProps> = {}) => (
    <ToolGroup
      key={`tg-${groupParts[0].id}`}
      {...props}
      {...extra}
      parts={groupParts}
      pendingTail={groupParts.some((part) => part.id === pendingId)}
    />
  );

  return ordered.map(([facet, facetParts]) => {
    const activities = facetParts.map(toolActivity);
    switch (facet) {
      case "literature": {
        const shelf = new Map<string, ShelfPaper>();
        const rows: ChatPart[] = [];
        for (const part of facetParts) {
          const papers = shelvedPapers(part, toolActivity(part));
          for (const paper of papers) {
            const key = `${paper.source}:${paper.id}`;
            const shelved = shelf.get(key) ?? { ...paper, partIds: [] };
            shelved.partIds?.push(part.id);
            shelf.set(key, shelved);
          }
          if (papers.length === 0) rows.push(part);
        }
        const searches = rows.reduce((total, part) => total + literatureSearches(toolActivity(part)), 0);
        const summary = searches > 0
          ? pluralMessage(searches, m.activity_surveyed_literature_one, m.activity_surveyed_literature_other)({ count: fmtNumber(searches) })
          : m.activity_checked_literature();
        return (
          <Fragment key={`literature-${facetParts[0].id}`}>
            {rows.length > 0 && group(rows, { summary })}
            {shelf.size > 0 && <PaperShelf papers={[...shelf.values()]} discovered={discovered()} />}
          </Fragment>
        );
      }
      case "runs": {
        const cards = new Map<string, ChatPart[]>();
        const rows: ChatPart[] = [];
        for (const part of facetParts) {
          // A card names one decision, so a call that made others stays a row that lists them.
          const runIds = part.state?.status === "error" || toolActivity(part).more ? [] : knownRunIds(toolActivity(part), props.runExperimentName);
          for (const runId of runIds) cards.set(runId, [...(cards.get(runId) ?? []), part]);
          if (runIds.length === 0) rows.push(part);
        }
        return (
          <Fragment key={`runs-${facetParts[0].id}`}>
            {rows.length > 0 && group(rows, {
              quiet: true,
              summary: rows.every((part) => toolActivity(part).kind === "log") ? m.activity_reviewed_run_logs() : m.activity_checked_experiments(),
            })}
            {[...cards].map(([runId, runParts]) => {
              const part = runParts.at(-1)!;
              const pending = part.id === pendingId && part.state?.status === "running";
              const activity = pending ? activityInProgress(toolActivity(part)) : toolActivity(part);
              const name = props.runExperimentName?.(runId) || m.tree_experiment();
              return (
                <RunCard
                  key={runId}
                  runId={runId}
                  label={activity.runLabel?.(autoDir(name)) ?? activity.label}
                  pending={pending}
                  partIds={runParts.map((runPart) => runPart.id)}
                  onOpenRun={props.onOpenRun}
                />
              );
            })}
          </Fragment>
        );
      }
      case "experiments":
        return group(facetParts, { quiet: true, summary: m.activity_checked_experiments() });
      case "guides": {
        const count = fmtNumber(facetParts.length);
        const summary = activities.every((activity) => activity.guide)
          ? pluralMessage(facetParts.length, m.activity_loaded_research_guides_one, m.activity_loaded_research_guides_other)({ count })
          : pluralMessage(facetParts.length, m.activity_loaded_skills_one, m.activity_loaded_skills_other)({ count });
        return group(facetParts, { quiet: true, summary });
      }
      case "reports": {
        const reports = new Set<string>();
        const rows: ChatPart[] = [];
        for (const part of facetParts) {
          const activity = toolActivity(part);
          const paths = reportPaths(activity);
          const completed = part.state?.status === "completed";
          if (completed) for (const path of paths) reports.add(path);
          // Cards stand in for the row only when they cover everything it did.
          if (!completed || paths.length < (activity.files?.length ?? 0) || activity.more) rows.push(part);
        }
        return (
          <Fragment key={`reports-${facetParts[0].id}`}>
            {rows.length > 0 && group(rows)}
            {[...reports].map((path) => (
              <ReportCard
                key={path}
                path={path}
                {...reportTitle(facetParts, path)}
                partIds={facetParts.filter((part) => toolActivity(part).files?.some((file) => file.path === path)).map((part) => part.id)}
                onOpen={props.onOpenFile && ((target, intent) => props.onOpenFile?.(target, undefined, undefined, undefined, intent))}
              />
            ))}
          </Fragment>
        );
      }
      case "code":
        return group(facetParts, { quiet: true, summary: codeSummary(activities) });
      case "other":
        return group(facetParts, mixedSummary(activities));
    }
  });
}

/** Whether a tool name is a sub-agent spawn: codex tags rows `subagent`,
 * Claude spawns via `Task`/`Agent`, OpenCode via `task`. */
function isSpawnTool(tool: string | undefined): boolean {
  const name = (tool ?? "").toLowerCase();
  return name === "subagent" || name === "task" || name === "agent";
}

function isSubagentPart(part: ChatPart): boolean {
  return part.type === "tool" && (isParentUpdate(part) || isSpawnTool(part.tool) || part.state?.title === "subagent" || (part.children?.length ?? 0) > 0);
}

/** Find a part by id anywhere in a parts tree (depth-first). Used by the
 * end-pane sub-agent tab to locate a spawn part across a session's messages. */
export function findPartById(parts: ChatPart[], id: string): ChatPart | null {
  for (const part of parts) {
    if (part.id === id) return part;
    const nested = part.children && findPartById(part.children, id);
    if (nested) return nested;
  }
  return null;
}

export function AgentUpdateRow({ part }: { part: ChatPart }) {
  const text = parentUpdateText(part);
  const label = <><ToolActivityIcon activity={{ kind: "agent", label: m.activity_sent_update_to_parent() }} className="text-muted" /><span className={`${TOOL_LINE_CLASS_NAME} text-subtext`}>{m.activity_sent_update_to_parent()}</span></>;
  if (!text) return <div className="tool-row flex items-start gap-2 min-w-0 py-1 px-1">{label}</div>;
  return (
    <Disclosure id={part.id} className="min-w-0 [&[open]_.update-chevron]:rotate-90">
      <summary className="tool-row flex cursor-pointer list-none items-center gap-2 min-w-0 py-1 px-1 rounded-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
        {label}<ChevronRight size={12} className="update-chevron text-muted" aria-hidden="true" />
      </summary>
      <div className="ps-7 py-2 text-sm"><Md text={text} /></div>
    </Disclosure>
  );
}

/** Agent events open their transcript even before its first content arrives. */
function SubagentBlock({
  part,
  pendingTail,
  onOpenSubagent,
}: {
  part: ChatPart;
  pendingTail?: boolean;
  onOpenSubagent?: OpenSubagent;
}) {
  const errored = part.state?.status === "error";
  const errorMessage = cleanToolError(part.state?.error || part.state?.output || "");
  const activity = pendingTail && !errored
    ? activityInProgress(toolActivity(part))
    : toolActivity(part);
  const shimmering = useDelayedToolShimmer(Boolean(pendingTail && !errored));
  if (isParentUpdate(part)) return <AgentUpdateRow part={part} />;
  const line = (
    <>
      {errored && <span className="sr-only">{m.chat_panel_failed()} </span>}
      {errored ? (
        <span className="flex h-6 shrink-0 items-center text-accent-red">
          <CircleX size={16} strokeWidth={1.5} className="subagent-icon" aria-hidden="true" />
        </span>
      ) : (
        <ToolActivityIcon activity={activity} className={`subagent-icon ${shimmering ? "tool-running-shimmer-icon" : "text-muted"}`} />
      )}
      {/* Spawn rows read as activity, not prose — gray like the tool rows
          around them. */}
      <span className={`${TOOL_LINE_CLASS_NAME} ${shimmering ? "tool-running-shimmer" : errored ? "text-accent-red" : "text-subtext"}`}>{activity.label}</span>
    </>
  );
  return (
    <button
      className="subagent-row flex items-start gap-2 w-full py-1 px-1 cursor-pointer text-text text-base text-start rounded-sm [&:hover:not(:disabled)]:bg-surface [&:disabled]:cursor-default"
      data-part-id={part.id}
      title={errored && errorMessage ? errorMessage : m.chat_open_subagent_transcript()}
      {...tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
        onOpenSubagent?.(part.id, activity.label, intent),
      )}
      disabled={!onOpenSubagent}
    >
      {line}
      <span className="subagent-row-chevron flex h-6 shrink-0 items-center text-muted">
        <ChevronRight size={12} />
      </span>
    </button>
  );
}
