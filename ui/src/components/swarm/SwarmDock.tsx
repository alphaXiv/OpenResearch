import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { Bot, ChevronDown, ChevronUp, Cpu, MessageCircleQuestion, Play, Square, Timer, X } from "lucide-react";
import { useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import type { AgentSelection, Harness, SwarmControlOptions, SwarmDetail, SwarmMember, SwarmShownRun } from "../../api";
import { autoDir, fmtClock } from "../../i18n";
import { m } from "../../paraglide/messages.js";
import { getLocale } from "../../paraglide/runtime.js";
import { runModel } from "../../runMonitor/model";
import { shortLabels, summarize } from "../../runMonitor/summary";
import { useWorkspace } from "../../workspace";
import { WorkspaceDomContext } from "../../WorkspaceDom";
import { ModelMark } from "../HarnessLogo";
import { ModelPicker } from "../ModelPicker";
import { RunStrip } from "../run/RunStrip";
import { RunSummary } from "../run/RunSummary";
import { Button, Input, Tooltip } from "../ui";
import { cn } from "../ui/cn";
import { fmtMoney } from "../Usage";
import { AgentShapeMark } from "./AgentShapeMark";
import { isBreakthrough, mentionsOperator } from "./SwarmBoardContext";
import { asAgentShape, defaultSwarmThinking, formatRemainingMs, jobKind, memberModelName, memberToneClasses, thinkingChoicesFor } from "./swarmConfig";
import { SwarmComputePill } from "./SwarmComputePill";
import { SwarmIcon } from "./SwarmIcon";
import { SystemMetricsPill } from "./SystemMetricsPill";

const EMPTY_HARNESSES: Harness[] = [];
const ENDED_RUN = ["done", "failed", "cancelled", "lost"];

const EXTEND_OPTIONS = [
  { label: "+30m", extendMs: 30 * 60_000 },
  { label: "+1h", extendMs: 60 * 60_000 },
  { label: "+2h", extendMs: 2 * 60 * 60_000 },
  { label: "+4h", extendMs: 4 * 60 * 60_000 },
];

const MENU_ROW =
  "flex cursor-pointer items-center rounded-lg px-2 py-1.5 text-start text-xs font-medium transition-colors duration-100 ease-standard hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus disabled:cursor-default disabled:opacity-45";

const PILL = "h-7 gap-1.5 px-2 text-xs text-subtext [&:hover:not(:disabled)]:bg-hover-muted";

export function questionsCountLabel(count: number): string {
  const plural = new Intl.PluralRules(getLocale()).select(count) === "one";
  return plural ? m.swarm_questions_count_one({ count }) : m.swarm_questions_count_other({ count });
}

function queuedRunsLabel(count: number): string {
  const plural = new Intl.PluralRules(getLocale()).select(count) === "one";
  return plural ? m.swarm_queued_runs_one({ count }) : m.swarm_queued_runs_other({ count });
}

function failingLabel(failing: NonNullable<SwarmMember["failing"]>): string {
  switch (failing.cause) {
    case "usage_limit":
      return failing.resetsAt ? m.swarm_failing_usage_until({ time: fmtClock(failing.resetsAt) }) : m.swarm_failing_usage();
    case "sign_in": return m.swarm_failing_sign_in();
    case "credits": return m.swarm_failing_credits();
    case "model_unavailable": return m.swarm_failing_model();
    case "context_full": return m.swarm_failing_context();
    case "overloaded": return m.swarm_failing_overloaded();
    case "network": return m.swarm_failing_network();
    default: return m.swarm_failing_turns();
  }
}

function formatUsd(amount: number): string {
  if (amount <= 0) return "$0";
  return fmtMoney(Math.round(amount * 1_000_000), "USD");
}

export function SwarmDock({
  detail,
  starting,
  boardOpen,
  questionsShown,
  onToggleBoard,
  onToggleQuestions,
  onInspectMember,
  onOpenExperiment,
  onOpenAgentSettings,
}: {
  detail: SwarmDetail;
  starting: boolean;
  boardOpen: boolean;
  questionsShown: boolean;
  onToggleBoard: () => void;
  onToggleQuestions: () => void;
  onInspectMember: (member: SwarmMember) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
  onOpenAgentSettings: () => void;
}) {
  const workspace = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(workspace.queries.getHarnessesQuery());
  const { swarm, members, posts, shownRuns } = detail;
  const spend = detail.spend ?? { agentsUsd: detail.spentUsd, computeUsd: 0, agentsBilled: false, computeBilled: false };

  const [now, setNow] = useState(() => Date.now());
  const [trackerOpen, setTrackerOpen] = useState(false);
  const [queuedOpen, setQueuedOpen] = useState(false);
  const [collapsedRuns, setCollapsedRuns] = useState<ReadonlySet<string>>(() => new Set());
  const [rosterOpen, setRosterOpen] = useState(false);
  const [timerOpen, setTimerOpen] = useState(false);
  const [resumeOpen, setResumeOpen] = useState(false);
  const [controlling, setControlling] = useState(false);
  const [controlError, setControlError] = useState<string | null>(null);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 5_000);
    return () => window.clearInterval(timer);
  }, []);

  const membersBySession = useMemo(() => new Map(members.map((item) => [item.sessionId, item])), [members]);

  const activeShownRuns = useMemo<SwarmShownRun[]>(
    () => shownRuns.filter((item) => !ENDED_RUN.includes(item.run.status) && (item.run.status !== "starting" || !item.run.waitingReason)),
    [shownRuns],
  );
  const queuedShownRuns = useMemo<SwarmShownRun[]>(
    () => shownRuns.filter((item) => item.run.status === "starting" && Boolean(item.run.waitingReason)),
    [shownRuns],
  );
  const activeRunModels = useMemo(
    () => activeShownRuns.map((item) => runModel({
      item,
      monitor: null,
      monitorFailed: false,
      shown: true,
      agent: membersBySession.get(item.sessionId)?.name ?? "",
      now,
      nextRetryMs: null,
    })),
    [activeShownRuns, membersBySession, now],
  );
  const activeRunTitles = useMemo(
    () => activeShownRuns.map((item) => item.experimentName || item.experimentSlug || item.run.experimentId),
    [activeShownRuns],
  );
  const activeRunNamed = useMemo(() => shortLabels(activeRunTitles), [activeRunTitles]);
  const activeRunSummary = useMemo(
    () => summarize(activeRunModels, activeRunNamed, undefined, now, trackerOpen),
    [activeRunModels, activeRunNamed, now, trackerOpen],
  );

  const activeRunsByMember = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of shownRuns) {
      if (ENDED_RUN.includes(item.run.status)) continue;
      const owner = membersBySession.get(item.sessionId);
      if (owner) counts.set(owner.id, (counts.get(owner.id) ?? 0) + 1);
    }
    return counts;
  }, [shownRuns, membersBySession]);

  const { workingCount, experimentingCount, idleCount } = useMemo(() => {
    let working = 0;
    let experimenting = 0;
    let idle = 0;
    for (const member of members) {
      if (member.busy) working += 1;
      else if ((activeRunsByMember.get(member.id) ?? 0) > 0) experimenting += 1;
      else idle += 1;
    }
    return { workingCount: working, experimentingCount: experimenting, idleCount: idle };
  }, [members, activeRunsByMember]);

  const rosterBreakdown = [
    workingCount > 0 ? m.swarm_working_count({ count: workingCount }) : null,
    experimentingCount > 0 ? m.swarm_experimenting_count({ count: experimentingCount }) : null,
    idleCount > 0 ? m.swarm_idle_count({ count: idleCount }) : null,
  ].filter(Boolean).join(" · ");
  const rosterSummary = workingCount > 0 || experimentingCount > 0
    ? [
      workingCount > 0 ? m.swarm_working_count({ count: workingCount }) : null,
      experimentingCount > 0 ? m.swarm_experimenting_count({ count: experimentingCount }) : null,
    ].filter(Boolean).join(" · ")
    : m.swarm_idle_count({ count: idleCount });

  const distinctModels = useMemo(() => {
    const seen = new Set<string>();
    const list: { key: string; model: string; harness: SwarmMember["harness"] }[] = [];
    for (const member of members) {
      const lower = member.model.toLowerCase();
      const family = lower.includes("claude") || lower.includes("opus") || lower.includes("sonnet") || lower.includes("haiku")
        ? "claude"
        : lower.includes("gpt") || lower.includes("o1") || lower.includes("o3") || lower.includes("o4") || lower.includes("codex")
          ? "openai"
          : lower.includes("gemini") || lower.includes("neon")
            ? "google"
            : `${member.harness}:${member.model}`;
      if (seen.has(family)) continue;
      seen.add(family);
      list.push({ key: family, model: member.model, harness: member.harness });
      if (list.length >= 4) break;
    }
    return list;
  }, [members]);

  const unreadPings = useMemo(
    () => posts.filter((post) => post.id > swarm.userLastReadPostId && (mentionsOperator(post) || isBreakthrough(post.meta))).length,
    [posts, swarm.userLastReadPostId],
  );

  const openOperatorQuestions = useMemo(
    () => (detail.questions ?? []).filter((q) => q.status === "open" && q.audience === "operator"),
    [detail.questions],
  );

  const isRunning = swarm.status === "running";
  const remainingLabel = swarm.endsAt ? m.swarm_time_left({ time: formatRemainingMs(swarm.endsAt - now) }) : null;

  async function runControl(action: "resume" | "stop" | "limits", options?: SwarmControlOptions) {
    if (controlling) return;
    setControlling(true);
    setControlError(null);
    try {
      await workspace.api.controlSwarm(swarm.id, action, options);
    } catch (err) {
      setControlError(err instanceof Error ? err.message : String(err));
    } finally {
      setControlling(false);
    }
  }

  async function switchAgent(member: SwarmMember, agent: AgentSelection) {
    if (controlling) return;
    setControlling(true);
    setControlError(null);
    try {
      await workspace.api.switchSwarmMemberAgent(swarm.id, member.id, agent);
    } catch (err) {
      setControlError(err instanceof Error ? err.message : String(err));
    } finally {
      setControlling(false);
    }
  }

  function toggleRun(id: string) {
    setCollapsedRuns((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  return (
    <div className="mb-1.5 flex flex-col gap-1.5">
      {(activeShownRuns.length > 0 || queuedShownRuns.length > 0) && (
        <div className="@container overflow-hidden rounded-lg border border-border bg-surface text-sm text-text">
          {activeShownRuns.length > 0 && (
            <>
              <RunSummary
                models={activeRunModels}
                context={null}
                parts={activeRunSummary.parts}
                firstDone={activeRunSummary.firstDone}
                open={trackerOpen}
                onToggle={() => setTrackerOpen((v) => !v)}
              />
              {trackerOpen && (
                <ul role="list" className="m-0 max-h-[35vh] list-none overflow-y-auto overscroll-y-contain p-0">
                  {activeShownRuns.map((item, idx) => (
                    <li key={item.run.id} className="border-t border-border-variant">
                      <RunStrip
                        model={activeRunModels[idx]}
                        open={!collapsedRuns.has(item.run.id)}
                        monitor={null}
                        agent={membersBySession.get(item.sessionId)?.name ?? null}
                        label={{ text: activeRunNamed.labels[idx], title: activeRunTitles[idx] }}
                        onToggle={() => toggleRun(item.run.id)}
                        onOpenRun={() => onOpenExperiment(item.run.experimentId, item.run.id)}
                      />
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}

          {queuedShownRuns.length > 0 && (
            <div className={activeShownRuns.length > 0 ? "border-t border-border-variant" : undefined}>
              <button
                type="button"
                aria-expanded={queuedOpen}
                onClick={() => setQueuedOpen((v) => !v)}
                className="flex w-full cursor-pointer items-center justify-between gap-2 px-3 py-1.5 text-xs text-subtext transition-colors duration-120 ease-standard hover:bg-hover-subtle hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <span className="inline-flex items-center gap-2">
                  <span className="size-1.5 rounded-full bg-accent-amber" aria-hidden="true" />
                  <span className="font-medium">{queuedRunsLabel(queuedShownRuns.length)}</span>
                </span>
                {queuedOpen ? <ChevronUp size={13} aria-hidden="true" /> : <ChevronDown size={13} aria-hidden="true" />}
              </button>
              {queuedOpen && (
                <ul className="m-0 flex list-none flex-col divide-y divide-border-variant border-t border-border-variant p-0">
                  {queuedShownRuns.map((item) => {
                    const owner = membersBySession.get(item.sessionId);
                    return (
                      <li key={item.run.id} className="flex items-center justify-between gap-2 px-3 py-1.5 text-xs">
                        <button
                          type="button"
                          onClick={() => onOpenExperiment(item.run.experimentId, item.run.id)}
                          className="flex min-w-0 cursor-pointer items-center gap-2 text-start hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                        >
                          {owner && (
                            <AgentShapeMark shape={asAgentShape(owner.shape)} size={11} className={memberToneClasses(owner.tone).toneClass} />
                          )}
                          <code className="truncate font-mono text-xs text-text">
                            {item.experimentSlug || item.experimentName || item.run.experimentId}
                          </code>
                        </button>
                        <span className="shrink-0 text-2xs text-muted">{owner ? `@${owner.name}` : item.run.status}</span>
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>
          )}
        </div>
      )}

      <div className="@container">
      <div className="flex min-w-0 items-center gap-1">
        <Button
          type="button"
          size="small"
          variant="ghost"
          active={boardOpen}
          aria-pressed={boardOpen}
          aria-label={unreadPings > 0 ? m.swarm_board_tab_pings({ count: unreadPings }) : m.swarm_board_tab()}
          onClick={onToggleBoard}
          className={cn(PILL, "text-text")}
        >
          <SwarmIcon size={14} live={isRunning} className={isRunning ? "text-accent-teal" : "text-muted"} />
          <span>{m.swarm_board_tab()}</span>
          {unreadPings > 0 && (
            <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-accent-blue px-1 font-mono text-2xs font-semibold leading-none tabular-nums text-white">
              {unreadPings > 99 ? "99+" : unreadPings}
            </span>
          )}
        </Button>

        {openOperatorQuestions.length > 0 && (
          <Button
            type="button"
            size="small"
            variant={questionsShown ? "amber" : "ghost"}
            active={questionsShown}
            aria-pressed={questionsShown}
            aria-label={questionsCountLabel(openOperatorQuestions.length)}
            onClick={onToggleQuestions}
            className={cn(
              questionsShown
                ? "h-7 gap-1.5 px-2 text-xs font-medium border-accent-amber/35 text-ink-amber"
                : cn(PILL, "text-text"),
            )}
          >
            {questionsShown ? (
              <X size={13} className="shrink-0" aria-hidden="true" />
            ) : (
              <MessageCircleQuestion size={14} className="shrink-0 text-mark-amber" aria-hidden="true" />
            )}
            <span>{m.swarm_questions_tab()}</span>
            <span
              className={cn(
                "inline-flex h-4 min-w-4 items-center justify-center rounded-full px-1 font-mono text-2xs font-semibold leading-none tabular-nums",
                questionsShown
                  ? "bg-background/80 text-ink-amber"
                  : "bg-accent-amber-subtle text-ink-amber",
              )}
            >
              {openOperatorQuestions.length > 99 ? "99+" : openOperatorQuestions.length}
            </span>
          </Button>
        )}

        <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />

        <Popover.Root modal={false} open={rosterOpen} onOpenChange={setRosterOpen}>
          <Popover.Trigger render={<Button type="button" size="small" variant="ghost" disabled={starting} aria-label={rosterSummary} className={cn(PILL, "min-w-0 shrink")} />}>
            <span className="flex shrink-0 items-center -space-x-1.5" aria-hidden="true">
              {distinctModels.map((item) => (
                <span key={item.key} className="flex size-4.5 items-center justify-center rounded-full bg-background ring-1 ring-border">
                  <ModelMark model={{ id: item.model }} harness={item.harness} size={11} />
                </span>
              ))}
            </span>
            <span className="hidden truncate font-medium tabular-nums text-text @min-[36rem]:inline">{rosterSummary}</span>
            <ChevronUp size={12} className="shrink-0 text-muted" aria-hidden="true" />
          </Popover.Trigger>
          <Popover.Portal container={portalContainer}>
            <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="start" sideOffset={6} collisionPadding={8}>
              <Popover.Popup className="w-120 max-w-[calc(100vw-16px)] rounded-xl border border-border bg-background p-2 shadow-menu outline-none">
                <div className="mb-1.5 truncate px-1.5 text-2xs font-medium text-muted">{rosterBreakdown}</div>
                <div className="flex max-h-72 flex-col gap-0.5 overflow-y-auto">
                  {members.map((member) => {
                    const tones = memberToneClasses(member.tone);
                    const state = member.failing
                      ? "failing"
                      : member.busy ? "working" : (activeRunsByMember.get(member.id) ?? 0) > 0 ? "experimenting" : "idle";
                    const stateLabel = {
                      failing: m.swarm_state_failing(),
                      working: m.swarm_state_working(),
                      experimenting: m.swarm_state_experimenting(),
                      idle: m.swarm_state_idle(),
                    }[state];
                    const modelName = memberModelName(harnesses, member.harness, member.model);
                    const selection: AgentSelection = {
                      harness: member.harness,
                      profile: member.profileId,
                      model: member.model,
                      permissionMode: null,
                      reasoningLevel: member.reasoningLevel,
                    };
                    const pending = member.pendingAgent?.model
                      ? m.swarm_member_switching({ model: autoDir(memberModelName(harnesses, member.pendingAgent.harness, member.pendingAgent.model)) })
                      : null;
                    const detailLine = pending ?? (member.failing ? failingLabel(member.failing) : member.statusLine);
                    return (
                      <div key={member.id} className="flex items-center gap-1 rounded-lg transition-colors duration-120 ease-standard hover:bg-surface">
                        <button
                          type="button"
                          onClick={() => {
                            setRosterOpen(false);
                            onInspectMember(member);
                          }}
                          className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-lg py-1.5 ps-2 text-start focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                        >
                          <AgentShapeMark shape={asAgentShape(member.shape)} size={13} className={tones.toneClass} />
                          <span className="min-w-0 flex-1">
                            <span className={cn("block truncate text-xs font-medium", tones.toneClass)}>@{autoDir(member.name)}</span>
                            {detailLine && (
                              <span className={cn("block truncate text-2xs", member.failing && !pending ? "text-ink-red" : "text-muted")}>{detailLine}</span>
                            )}
                          </span>
                        </button>
                        <ModelPicker
                          value={selection}
                          onSelect={(agent) => {
                            const sameModel = agent.harness === member.harness
                              && (agent.profile ?? null) === member.profileId
                              && agent.model === member.model;
                            if (!sameModel) void switchAgent(member, { ...agent, reasoningLevel: null });
                          }}
                          reasoningChoices={thinkingChoicesFor(harnesses, selection)}
                          defaultReasoningId={defaultSwarmThinking(member.model)}
                          onSelectReasoning={(level) => {
                            if (level !== member.reasoningLevel) void switchAgent(member, { ...selection, reasoningLevel: level });
                          }}
                          onOpenSettings={() => {
                            setRosterOpen(false);
                            onOpenAgentSettings();
                          }}
                          disabled={controlling || starting}
                          trigger={
                            <button
                              type="button"
                              aria-label={m.swarm_member_switch_model({ name: autoDir(member.name), model: autoDir(modelName) })}
                              className="inline-flex h-7 max-w-48 shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-2 text-sm text-subtext whitespace-nowrap transition-[background,color] duration-150 ease-standard hover:bg-hover-muted hover:text-text data-[popup-open]:bg-hover-muted data-[popup-open]:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus disabled:cursor-default disabled:opacity-45"
                            >
                              <ModelMark model={{ id: member.model }} harness={member.harness} size={14} />
                              <span className="truncate">{autoDir(modelName)}</span>
                              <ChevronDown size={14} className="shrink-0 text-muted" aria-hidden="true" />
                            </button>
                          }
                        />
                        <Tooltip content={stateLabel}>
                          <span role="img" aria-label={stateLabel} className="me-1 inline-flex size-5 shrink-0 items-center justify-center">
                            <span
                              className={cn(
                                "size-2 rounded-full",
                                {
                                  failing: "bg-accent-red",
                                  working: "bg-accent-green",
                                  experimenting: "bg-accent-teal",
                                  idle: "bg-border-strong",
                                }[state],
                              )}
                            />
                          </span>
                        </Tooltip>
                      </div>
                    );
                  })}
                </div>
              </Popover.Popup>
            </Popover.Positioner>
          </Popover.Portal>
        </Popover.Root>

        <span className="hidden @min-[40rem]:contents">
          <SystemMetricsPill />
        </span>

        {swarm.config.computeBackend && (
          <SwarmComputePill
            backend={jobKind(swarm.config.computeBackend)}
            limit={swarm.config.maxConcurrentRuns ?? null}
            runs={shownRuns}
            members={members}
            onInspectMember={onInspectMember}
          />
        )}

        <div className="min-w-0 flex-1" />

        {isRunning ? (
          <Popover.Root modal={false} open={timerOpen} onOpenChange={setTimerOpen}>
            <Popover.Trigger render={<Button type="button" size="small" variant="ghost" disabled={controlling || starting} className={cn(PILL, "tabular-nums")} />}>
              <Timer size={13} className="shrink-0" aria-hidden="true" />
              <span>{remainingLabel ?? m.swarm_resume_no_limit()}</span>
            </Popover.Trigger>
            <Popover.Portal container={portalContainer}>
              <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="end" sideOffset={6} collisionPadding={8}>
                <Popover.Popup className="flex w-44 flex-col gap-0.5 rounded-xl border border-border bg-background p-1.5 shadow-menu outline-none">
                  {EXTEND_OPTIONS.map((opt) => (
                    <button
                      key={opt.label}
                      type="button"
                      disabled={controlling}
                      onClick={() => {
                        setTimerOpen(false);
                        void runControl("limits", { extendMs: opt.extendMs });
                      }}
                      className={cn(MENU_ROW, "justify-between text-text tabular-nums")}
                    >
                      <span>{m.swarm_add_time()}</span>
                      <span className="font-mono text-2xs text-subtext">{opt.label}</span>
                    </button>
                  ))}
                  {swarm.endsAt !== null && (
                    <button
                      type="button"
                      disabled={controlling}
                      onClick={() => {
                        setTimerOpen(false);
                        void runControl("limits", { clearTimeLimit: true });
                      }}
                      className={cn(MENU_ROW, "text-text")}
                    >
                      {m.swarm_run_until_stopped()}
                    </button>
                  )}
                  <div className="my-0.5 h-px bg-border-variant" />
                  <button
                    type="button"
                    disabled={controlling}
                    onClick={() => {
                      setTimerOpen(false);
                      workspace.dialogs.showConfirmDialog({
                        title: m.swarm_stop_confirm_title(),
                        description: m.swarm_stop_confirm_description(),
                        confirmLabel: m.swarm_stop_confirm_action(),
                        destructive: true,
                        onCancel: "close",
                        onConfirm: () => runControl("stop"),
                      });
                    }}
                    className={cn(MENU_ROW, "gap-2 text-accent-red")}
                  >
                    <Square size={11} className="shrink-0" aria-hidden="true" />
                    {m.swarm_stop_confirm_action()}
                  </button>
                </Popover.Popup>
              </Popover.Positioner>
            </Popover.Portal>
          </Popover.Root>
        ) : (
          <Popover.Root modal={false} open={resumeOpen} onOpenChange={setResumeOpen}>
            <Popover.Trigger render={<Button type="button" size="small" variant="ghost" disabled={controlling || starting} className={PILL} />}>
              <Play size={13} aria-hidden="true" />
              <span>{m.swarm_resume()}</span>
              <ChevronUp size={11} className="text-muted" aria-hidden="true" />
            </Popover.Trigger>
            <Popover.Portal container={portalContainer}>
              <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="end" sideOffset={6} collisionPadding={8}>
                <Popover.Popup className="flex w-40 flex-col gap-0.5 rounded-xl border border-border bg-background p-1.5 shadow-menu outline-none">
                  {EXTEND_OPTIONS.map((opt) => (
                    <button
                      key={opt.label}
                      type="button"
                      disabled={controlling}
                      onClick={() => {
                        setResumeOpen(false);
                        void runControl("resume", { extendMs: opt.extendMs });
                      }}
                      className={cn(MENU_ROW, "justify-between text-text tabular-nums")}
                    >
                      <span>{m.swarm_resume()}</span>
                      <span className="font-mono text-2xs text-subtext">{opt.label}</span>
                    </button>
                  ))}
                  <div className="my-0.5 h-px bg-border-variant" />
                  <button
                    type="button"
                    disabled={controlling}
                    onClick={() => {
                      setResumeOpen(false);
                      void runControl("resume", { clearTimeLimit: true });
                    }}
                    className={cn(MENU_ROW, "text-subtext hover:text-text")}
                  >
                    {m.swarm_resume_no_limit()}
                  </button>
                </Popover.Popup>
              </Popover.Positioner>
            </Popover.Portal>
          </Popover.Root>
        )}
        {(spend.agentsBilled || swarm.config.spendLimitUsd != null) && (
          <SwarmSpendPill
            label={m.swarm_setup_agent_spend()}
            icon={<Bot size={12} aria-hidden="true" />}
            spentUsd={spend.agentsUsd}
            limitUsd={swarm.config.spendLimitUsd ?? null}
            disabled={controlling || starting}
            onChange={(limitUsd) => runControl("limits", limitUsd === null ? { clearSpendLimit: true } : { spendLimitUsd: limitUsd })}
          />
        )}
        {(spend.computeBilled || swarm.config.computeSpendLimitUsd != null) && (
          <SwarmSpendPill
            label={m.swarm_setup_compute_spend()}
            icon={<Cpu size={12} aria-hidden="true" />}
            spentUsd={spend.computeUsd}
            limitUsd={swarm.config.computeSpendLimitUsd ?? null}
            disabled={controlling || starting}
            onChange={(limitUsd) => runControl("limits", limitUsd === null ? { clearComputeSpendLimit: true } : { computeSpendLimitUsd: limitUsd })}
          />
        )}
      </div>
      </div>

      {controlError && (
        <div role="alert" className="px-3 text-xs text-accent-red">
          {controlError}
        </div>
      )}
    </div>
  );
}

function SwarmSpendPill({
  label,
  icon,
  spentUsd,
  limitUsd,
  disabled,
  onChange,
}: {
  label: string;
  icon: ReactNode;
  spentUsd: number | null;
  limitUsd: number | null;
  disabled: boolean;
  onChange: (limitUsd: number | null) => Promise<void>;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState("");

  const spent = spentUsd === null ? m.swarm_spend_checking() : formatUsd(spentUsd);
  const summary = limitUsd === null ? spent : `${spent} / ${formatUsd(limitUsd)}`;
  const draftUsd = Number(draft);
  const draftValid = draft.trim() !== "" && Number.isFinite(draftUsd) && draftUsd > 0;

  function openChange(next: boolean) {
    if (next) setDraft(limitUsd === null ? "" : String(limitUsd));
    setOpen(next);
  }

  function apply(next: number | null) {
    setOpen(false);
    void onChange(next);
  }

  return (
    <Popover.Root modal={false} open={open} onOpenChange={openChange}>
      <Popover.Trigger
        render={
          <Button
            type="button"
            size="small"
            variant="ghost"
            disabled={disabled}
            aria-label={`${label}: ${summary}`}
            className="h-7 gap-1 px-1.5 font-mono text-xs text-subtext tabular-nums [&:hover:not(:disabled)]:bg-hover-muted"
          />
        }
      >
        {icon}
        {summary}
      </Popover.Trigger>
      <Popover.Portal container={portalContainer}>
        <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="end" sideOffset={6} collisionPadding={8}>
          <Popover.Popup className="w-60 rounded-xl border border-border bg-background p-3 shadow-menu outline-none">
            <form
              onSubmit={(event) => {
                event.preventDefault();
                if (draftValid) apply(draftUsd);
              }}
            >
              <div className="flex items-baseline justify-between gap-2">
                <span className="text-xs font-medium text-text">{label}</span>
                <span className="font-mono text-2xs text-subtext tabular-nums">{spentUsd === null ? m.swarm_spend_checking() : m.swarm_spent({ amount: formatUsd(spentUsd) })}</span>
              </div>
              <div className="mt-2.5 flex items-center gap-1.5">
                <span className="text-xs font-medium text-subtext">$</span>
                <Input
                  type="number"
                  min={0}
                  step="any"
                  autoFocus
                  placeholder={m.swarm_spend_none()}
                  aria-label={m.swarm_spend_exact_input()}
                  value={draft}
                  onChange={(event) => setDraft(event.target.value)}
                  className="h-8 flex-1 font-mono text-xs tabular-nums"
                />
              </div>
              <div className="mt-2.5 flex justify-end gap-1.5">
                {limitUsd !== null && (
                  <Button type="button" size="compact" variant="ghost" onClick={() => apply(null)}>
                    {m.swarm_spend_none()}
                  </Button>
                )}
                <Button type="submit" size="compact" variant="primary" disabled={!draftValid || draftUsd === limitUsd}>
                  {m.swarm_spend_set()}
                </Button>
              </div>
            </form>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
