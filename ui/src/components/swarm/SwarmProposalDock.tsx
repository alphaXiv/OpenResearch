import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { Bot, Check, ChevronDown, Clock, Cpu, Minus, Plus, TriangleAlert } from "lucide-react";
import { useContext, useId, useMemo, useState, type ReactNode } from "react";
import {
  modelLabel,
  type Harness,
  type SwarmConfigInput,
  type SwarmDetail,
  type SwarmMember,
  type SwarmSetupProposal,
} from "../../api";
import { autoDir } from "../../i18n";
import { selectionHarness } from "../../modelSelection";
import { m } from "../../paraglide/messages.js";
import { getLocale } from "../../paraglide/runtime.js";
import { useWorkspace } from "../../workspace";
import { WorkspaceDomContext } from "../../WorkspaceDom";
import { BackendLogo } from "../BackendLogos";
import { ModelMark } from "../HarnessLogo";
import { ModelPicker, type ModelSelection } from "../ModelPicker";
import { Button, IconButton, Input, Switch, Textarea, Tooltip } from "../ui";
import { cn } from "../ui/cn";
import {
  agentsBilled,
  computeBackendsFromSettings,
  computeBilled,
  defaultSwarmThinking,
  draftConfigToApi,
  proposalToDraftConfig,
  recommendedSwarmAgents,
  shortModelLabel,
  thinkingChoicesFor,
  type SwarmAgentEntry,
  type SwarmComputeSpec,
  type SwarmDraftConfig,
  type SwarmSpendLimit,
  type SwarmTimeUnit,
} from "./swarmConfig";
import { SwarmIcon } from "./SwarmIcon";

const EMPTY_HARNESSES: Harness[] = [];
const SPEND_PRESETS = [10, 25, 50, 100];
const TIME_PRESETS: { value: number; unit: SwarmTimeUnit; label: () => string }[] = [
  { value: 1, unit: "h", label: () => m.swarm_time_1h() },
  { value: 2, unit: "h", label: () => m.swarm_time_2h() },
  { value: 1, unit: "d", label: () => m.swarm_time_1d() },
  { value: 1, unit: "w", label: () => m.swarm_time_1w() },
];

function agentCountLabel(count: number): string {
  const plural = new Intl.PluralRules(getLocale()).select(count) === "one";
  return plural ? m.swarm_peer_count_one({ count }) : m.swarm_peer_count_other({ count });
}

function formatSwarmTimeLimit(limit: SwarmDraftConfig["timeLimit"]): string {
  if (!limit.enabled) return m.swarm_time_none();
  const n = Math.max(1, Math.round(limit.value));
  const one = new Intl.PluralRules(getLocale()).select(n) === "one";
  switch (limit.unit) {
    case "min": return one ? m.swarm_unit_min_one({ count: n }) : m.swarm_unit_min_other({ count: n });
    case "h": return one ? m.swarm_unit_hour_one({ count: n }) : m.swarm_unit_hour_other({ count: n });
    case "d": return one ? m.swarm_unit_day_one({ count: n }) : m.swarm_unit_day_other({ count: n });
    case "w": return one ? m.swarm_unit_week_one({ count: n }) : m.swarm_unit_week_other({ count: n });
  }
}

function SpendLimitPicker({
  label,
  hint,
  icon,
  limit,
  onChange,
}: {
  label: string;
  hint: string;
  icon: ReactNode;
  limit: SwarmSpendLimit;
  onChange: (limit: SwarmSpendLimit) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const switchId = useId();
  const setAmount = (raw: number) => {
    if (Number.isFinite(raw)) onChange({ enabled: true, amountUsd: Math.max(1, Math.round(raw)) });
  };
  const summary = limit.enabled ? `$${limit.amountUsd}` : m.swarm_spend_none();

  return (
    <Popover.Root modal={false}>
      <Popover.Trigger
        render={
          <Button
            type="button"
            size="compact"
            variant="ghost"
            className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-text"
            aria-label={`${label}: ${summary}`}
          />
        }
      >
        {icon}
        <span className={cn("font-medium", limit.enabled && "font-mono tabular-nums")}>{summary}</span>
        <ChevronDown size={12} className="text-muted" aria-hidden="true" />
      </Popover.Trigger>
      <Popover.Portal container={portalContainer}>
        <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="start" sideOffset={6} collisionPadding={8}>
          <Popover.Popup className="w-64 rounded-xl border border-border bg-background p-3 shadow-menu outline-none">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor={switchId} className="text-xs font-medium text-text">
                {label}
              </label>
              <Switch id={switchId} checked={limit.enabled} onClick={() => onChange({ ...limit, enabled: !limit.enabled })} />
            </div>
            <p className="mt-1 text-xs text-subtext">{hint}</p>
            {limit.enabled ? (
              <>
                <div className="mt-2.5 flex items-center gap-1.5">
                  <span className="text-xs font-medium text-subtext">$</span>
                  <Input
                    type="number"
                    min={1}
                    step={5}
                    aria-label={m.swarm_spend_exact_input()}
                    value={limit.amountUsd}
                    onChange={(event) => setAmount(Number(event.target.value))}
                    className="h-8 flex-1 font-mono text-xs tabular-nums"
                  />
                  <span className="text-xs text-muted">USD</span>
                </div>
                <div className="mt-2 flex flex-wrap gap-1">
                  {SPEND_PRESETS.map((amount) => (
                    <Button
                      key={amount}
                      type="button"
                      size="compact"
                      variant={limit.amountUsd === amount ? "primary" : "ghost"}
                      className="font-mono text-xs tabular-nums"
                      onClick={() => setAmount(amount)}
                    >
                      ${amount}
                    </Button>
                  ))}
                </div>
              </>
            ) : (
              <p className="mt-2 text-xs text-subtext">{m.swarm_spend_none()}</p>
            )}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

export interface SwarmLaunchRequest {
  projectId: string;
  sourceSessionId: string | null;
  title?: string;
  goal: string;
  config: SwarmConfigInput;
  optimistic: SwarmDetail;
  onCreated?: (detail: SwarmDetail) => void;
}

const OPTIMISTIC_SHAPES = ["diamond", "triangle", "hexagon", "circle", "square", "pentagon"] as const;
const OPTIMISTIC_TONES = ["blue", "green", "purple", "orange", "teal", "pink", "amber", "indigo"] as const;

function buildOptimisticSwarmDetail(
  projectId: string,
  sourceSessionId: string | null,
  title: string,
  goal: string,
  config: SwarmConfigInput,
): SwarmDetail {
  const now = Date.now();
  const swarmId = `swarm_optimistic_${now}`;
  const sessionId = `chat_optimistic_${now}`;
  const members: SwarmMember[] = [];
  let idx = 0;
  for (const agent of config.agents ?? []) {
    for (let i = 0; i < agent.count; i += 1) {
      members.push({
        id: `smem_optimistic_${idx}`,
        swarmId,
        sessionId: `chat_member_optimistic_${idx}`,
        name: `agent-${idx + 1}`,
        shape: OPTIMISTIC_SHAPES[idx % OPTIMISTIC_SHAPES.length],
        tone: OPTIMISTIC_TONES[idx % OPTIMISTIC_TONES.length],
        harness: agent.harness,
        profileId: agent.profileId ?? null,
        model: agent.model,
        reasoningLevel: agent.reasoningLevel ?? null,
        statusLine: m.swarm_status_starting(),
        lastReadPostId: 0,
        lastWokenPostId: 0,
        reviewCount: 0,
        lastReviewedAt: null,
        createdAt: now + idx,
        busy: true,
        spentUsd: 0,
        activeRuns: 0,
        failing: null,
        pendingAgent: null,
      });
      idx += 1;
    }
  }
  return {
    swarm: {
      id: swarmId,
      projectId,
      sessionId,
      title,
      goal,
      status: "running",
      config: {
        agents: config.agents ?? [],
        computeBackend: config.computeBackend ?? undefined,
        maxConcurrentRuns: config.maxConcurrentRuns ?? undefined,
        spendLimitUsd: config.spendLimitUsd ?? undefined,
        computeSpendLimitUsd: config.computeSpendLimitUsd ?? undefined,
        timeLimitMs: config.timeLimitMs ?? undefined,
        autoPostRuns: config.autoPostRuns ?? true,
        assignReviewers: config.assignReviewers ?? true,
        allowModelSwap: config.allowModelSwap ?? false,
        kickoffNotes: config.kickoffNotes ?? undefined,
        checkinIntervalMs: config.checkinIntervalMs ?? undefined,
      },
      userLastReadPostId: 1,
      startedAt: now,
      endsAt: config.timeLimitMs ? now + config.timeLimitMs : null,
      endedAt: null,
      stopReason: null,
      createdAt: now,
      updatedAt: now,
      companionSessionId: sourceSessionId ?? undefined,
      companionLastReadPostId: 0,
      checkinPaused: false,
      openOperatorQuestions: 0,
    },
    members,
    questions: [],
    posts: [
      {
        id: 1,
        swarmId,
        authorKind: "user",
        authorMemberId: null,
        replyToPostId: null,
        body: goal,
        meta: null,
        mentions: [],
        createdAt: now,
      },
    ],
    spentUsd: 0,
    spend: {
      agentsUsd: 0,
      computeUsd: 0,
      agentsBilled: config.spendLimitUsd != null,
      computeBilled: config.computeSpendLimitUsd != null,
    },
    shownRuns: [],
  };
}

export function SwarmProposalDock({
  proposal,
  proposalKey,
  projectId,
  sourceSessionId,
  onOpenAgentSettings,
  onCancel,
  onLaunch,
  onStarted,
}: {
  proposal: SwarmSetupProposal;
  proposalKey: string;
  projectId: string;
  sourceSessionId?: string | null;
  onOpenAgentSettings: () => void;
  onCancel: () => void;
  onLaunch?: (request: SwarmLaunchRequest) => void;
  onStarted: (detail: SwarmDetail) => Promise<void> | void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(workspace.queries.getHarnessesQuery());
  const { data: computeSettings } = useQuery(workspace.queries.getComputeSettingsQuery(projectId));

  const headingId = useId();
  const titleInputId = useId();
  const goalInputId = useId();
  const kickoffInputId = useId();
  const slotsInputId = useId();
  const timeSwitchId = useId();
  const swapSwitchId = useId();
  const swapHintId = useId();

  const [shownKey, setShownKey] = useState(proposalKey);
  const [title, setTitle] = useState(proposal.title);
  const [goal, setGoal] = useState(proposal.goal);
  const [kickoffNotes, setKickoffNotes] = useState(proposal.kickoffNotes ?? "");
  const [config, setConfig] = useState<SwarmDraftConfig>(() =>
    proposalToDraftConfig(proposal, harnesses, computeSettings),
  );
  const [userEditedAgents, setUserEditedAgents] = useState(false);
  const [allowModelSwap, setAllowModelSwap] = useState(false);
  const [briefOpen, setBriefOpen] = useState(false);
  const [launching, setLaunching] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (shownKey !== proposalKey) {
    setShownKey(proposalKey);
    setTitle(proposal.title);
    setGoal(proposal.goal);
    setKickoffNotes(proposal.kickoffNotes ?? "");
    setConfig(proposalToDraftConfig(proposal, harnesses, computeSettings));
    setUserEditedAgents(false);
    setError(null);
  }

  if (
    !userEditedAgents
    && config.agents.length === 0
    && (proposal.agents?.length ?? 0) === 0
    && harnesses.length > 0
  ) {
    const seeded = proposalToDraftConfig(proposal, harnesses, computeSettings);
    if (seeded.agents.length > 0) {
      setConfig((current) => ({ ...current, agents: seeded.agents }));
    }
  }

  const computeBackends = useMemo(
    () => computeBackendsFromSettings(computeSettings),
    [computeSettings],
  );
  const computeSpec: SwarmComputeSpec =
    computeBackends.find((b) => b.kind === config.compute.kind) ?? computeBackends[0];
  const totalAgents = config.agents.reduce((sum, entry) => sum + entry.count, 0);
  const billed = {
    agents: agentsBilled(harnesses, config.agents),
    compute: computeBilled(computeSpec.kind),
  };

  function resolveName(selection: ModelSelection): string {
    const harness = selectionHarness(harnesses, selection);
    const matched = harness?.models.find((item) => item.id === selection.model);
    return matched ? (matched.displayName || modelLabel(matched.id)) : (selection.model ? modelLabel(selection.model) : shortModelLabel(selection.model));
  }

  function adjustCount(id: string, delta: number) {
    const next = config.agents
      .map((entry) => entry.id === id ? { ...entry, count: Math.min(12, Math.max(0, entry.count + delta)) } : entry)
      .filter((entry) => entry.count > 0);
    if (next.length === 0) return;
    setUserEditedAgents(true);
    setConfig({ ...config, agents: next });
  }

  function updateAgentModel(id: string, selection: ModelSelection) {
    const defaultThinking = defaultSwarmThinking(selection.model);
    const displayName = resolveName(selection);
    const nextSelection: ModelSelection = {
      ...selection,
      reasoningLevel: selection.reasoningLevel ?? defaultThinking,
    };
    setUserEditedAgents(true);
    setConfig({
      ...config,
      agents: config.agents.map((entry) =>
        entry.id === id
          ? {
            ...entry,
            selection: nextSelection,
            displayName,
            shortName: shortModelLabel(selection.model, displayName),
          }
          : entry,
      ),
    });
  }

  function updateAgentThinking(id: string, reasoningLevel: string) {
    setUserEditedAgents(true);
    setConfig({
      ...config,
      agents: config.agents.map((entry) =>
        entry.id === id ? { ...entry, selection: { ...entry.selection, reasoningLevel } } : entry,
      ),
    });
  }

  function addAgentFromSelection(selection: ModelSelection) {
    const defaultThinking = defaultSwarmThinking(selection.model);
    const normalized: ModelSelection = { ...selection, reasoningLevel: defaultThinking };
    const existing = config.agents.find(
      (entry) =>
        entry.selection.harness === normalized.harness
        && (entry.selection.profile ?? null) === (normalized.profile ?? null)
        && entry.selection.model === normalized.model,
    );
    if (existing) {
      adjustCount(existing.id, 1);
      return;
    }
    const displayName = resolveName(normalized);
    const added: SwarmAgentEntry = {
      id: `${normalized.harness}:${normalized.model}:${Date.now()}`,
      selection: normalized,
      displayName,
      shortName: shortModelLabel(normalized.model, displayName),
      count: 1,
    };
    setUserEditedAgents(true);
    setConfig({ ...config, agents: [...config.agents, added] });
  }

  function setComputeBackend(spec: SwarmComputeSpec) {
    setConfig({
      ...config,
      compute: {
        kind: spec.kind,
        maxConcurrent: Math.min(spec.maxSlots, Math.max(1, spec.defaultSlots)),
      },
    });
  }

  function setComputeSlots(raw: number) {
    if (!Number.isFinite(raw)) return;
    const clamped = Math.min(computeSpec.maxSlots, Math.max(1, Math.round(raw)));
    setConfig({ ...config, compute: { ...config.compute, maxConcurrent: clamped } });
  }

  function setTimeValue(raw: number) {
    if (!Number.isFinite(raw)) return;
    setConfig({ ...config, timeLimit: { ...config.timeLimit, enabled: true, value: Math.max(1, Math.round(raw)) } });
  }

  async function launchSwarm() {
    const trimmedGoal = goal.trim();
    if (launching || config.agents.length === 0 || !trimmedGoal) return;
    const trimmedTitle = title.trim();
    const apiConfig = draftConfigToApi(config, billed, {
      kickoffNotes: kickoffNotes.trim() || undefined,
      autoPostRuns: proposal.autoPostRuns,
      assignReviewers: proposal.assignReviewers,
      allowModelSwap,
    });
    if (onLaunch) {
      const resolvedTitle = trimmedTitle || trimmedGoal.split("\n")[0].slice(0, 64) || m.swarm_mode_label();
      onLaunch({
        projectId,
        sourceSessionId: sourceSessionId ?? null,
        title: trimmedTitle || undefined,
        goal: trimmedGoal,
        config: apiConfig,
        optimistic: buildOptimisticSwarmDetail(
          projectId,
          sourceSessionId ?? null,
          resolvedTitle,
          trimmedGoal,
          apiConfig,
        ),
      });
      return;
    }
    setLaunching(true);
    setError(null);
    try {
      const detail = await workspace.api.createSwarm(projectId, {
        ...(sourceSessionId ? { sourceSessionId } : {}),
        title: trimmedTitle || undefined,
        goal: trimmedGoal,
        config: apiConfig,
      });
      await onStarted(detail);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  }

  const timeUnits: { id: SwarmTimeUnit; label: () => string }[] = [
    { id: "min", label: () => m.swarm_unit_label_min() },
    { id: "h", label: () => m.swarm_unit_label_hour() },
    { id: "d", label: () => m.swarm_unit_label_day() },
    { id: "w", label: () => m.swarm_unit_label_week() },
  ];

  return (
    <section
      role="region"
      aria-labelledby={headingId}
      className="mb-2.5 overflow-hidden rounded-xl border border-border bg-background shadow-control-subtle"
    >
      <div className="px-4 py-3">
        <div className="flex items-center gap-2.5">
          <span className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-surface text-accent-teal">
            <SwarmIcon size={15} />
          </span>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <h2 id={headingId} className="m-0 min-w-0 truncate text-sm font-semibold leading-5 text-text">
              {autoDir(title.trim() || m.swarm_mode_label())}
            </h2>
            <span className="inline-flex shrink-0 items-center rounded-full bg-surface px-2 py-0.5 text-xs font-medium leading-4 tabular-nums text-subtext">
              {agentCountLabel(totalAgents)}
            </span>
          </div>
          <Tooltip interactive content={briefOpen ? m.swarm_proposal_hide_brief() : m.swarm_proposal_edit_brief()}>
            <IconButton
              type="button"
              size="small"
              aria-label={briefOpen ? m.swarm_proposal_hide_brief() : m.swarm_proposal_edit_brief()}
              aria-expanded={briefOpen}
              onClick={() => setBriefOpen((open) => !open)}
            >
              <ChevronDown
                size={15}
                className={cn(
                  "motion-safe:transition-transform duration-150 ease-standard",
                  briefOpen && "rotate-180",
                )}
              />
            </IconButton>
          </Tooltip>
        </div>
        {!briefOpen && goal.trim() && (
          <p className="mt-1.5 mb-0 ps-9.5 line-clamp-2 text-xs leading-relaxed text-subtext">
            {autoDir(goal.trim())}
          </p>
        )}
      </div>

      {briefOpen && (
        <div className="flex flex-col gap-2.5 border-t border-border-variant bg-surface px-4 py-3">
          <div className="flex flex-col gap-1">
            <label htmlFor={titleInputId} className="text-xs font-medium text-subtext">
              {m.swarm_proposal_title_label()}
            </label>
            <Input
              id={titleInputId}
              value={title}
              onChange={(event) => setTitle(event.target.value)}
              className="h-8 text-sm"
            />
          </div>
          <div className="flex flex-col gap-1">
            <label htmlFor={goalInputId} className="text-xs font-medium text-subtext">
              {m.swarm_proposal_goal_label()}
            </label>
            <Textarea
              id={goalInputId}
              value={goal}
              onChange={(event) => setGoal(event.target.value)}
              rows={2}
              className="min-h-14 text-sm leading-relaxed"
            />
          </div>
          <div className="flex flex-col gap-1">
            <label htmlFor={kickoffInputId} className="text-xs font-medium text-subtext">
              {m.swarm_proposal_kickoff_label()}
            </label>
            <Textarea
              id={kickoffInputId}
              value={kickoffNotes}
              onChange={(event) => setKickoffNotes(event.target.value)}
              rows={2}
              className="min-h-14 text-xs leading-relaxed"
            />
          </div>
        </div>
      )}

      <div className="border-t border-border-variant px-4 py-3">
        <div className="mb-2 flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span className="shrink-0 text-xs font-medium text-subtext">{m.swarm_setup_agents()}</span>
            <span className="inline-flex min-w-0 items-center truncate rounded-full bg-surface px-2 py-0.5 text-xs leading-4 tabular-nums text-subtext">
              {m.swarm_proposal_recommended_chip({
                recommended: recommendedSwarmAgents(config.compute.maxConcurrent),
                slots: config.compute.maxConcurrent,
              })}
            </span>
          </div>
          <ModelPicker
            value={null}
            onSelect={addAgentFromSelection}
            onOpenSettings={onOpenAgentSettings}
            trigger={
              <Button
                type="button"
                size="compact"
                variant="ghost"
                className="shrink-0 text-xs text-subtext hover:text-text"
              >
                <Plus size={12} aria-hidden="true" />
                <span>{m.swarm_setup_add_another_model()}</span>
              </Button>
            }
          />
        </div>

        <div className="max-h-52 divide-y divide-border-variant overflow-y-auto rounded-lg border border-border-variant bg-surface">
          {config.agents.map((entry) => {
            const choices = thinkingChoicesFor(harnesses, entry.selection);
            const defaultThinking = defaultSwarmThinking(entry.selection.model);
            const liveDisplayName = resolveName(entry.selection);
            return (
              <div
                key={entry.id}
                className="flex min-h-10 items-center gap-3 px-3 py-1.5"
              >
                <div className="flex shrink-0 items-center">
                  <ModelPicker
                    value={entry.selection}
                    onSelect={(sel) => updateAgentModel(entry.id, sel)}
                    onOpenSettings={onOpenAgentSettings}
                    reasoningChoices={choices}
                    defaultReasoningId={defaultThinking}
                    onSelectReasoning={(level) => updateAgentThinking(entry.id, level)}
                    trigger={
                      <button
                        type="button"
                        aria-label={autoDir(liveDisplayName)}
                        className="-ms-1.5 inline-flex h-7 shrink-0 cursor-pointer items-center gap-2 whitespace-nowrap rounded-md px-1.5 text-sm font-medium text-text transition-colors duration-120 ease-standard hover:bg-hover-muted focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
                      >
                        <ModelMark
                          model={{ id: entry.selection.model ?? "" }}
                          harness={entry.selection.harness}
                          size={14}
                        />
                        <span>{autoDir(liveDisplayName)}</span>
                        <ChevronDown size={12} className="shrink-0 text-muted" aria-hidden="true" />
                      </button>
                    }
                  />
                </div>

                <div className="flex min-w-0 flex-1 items-center justify-end">
                  {entry.role && (
                    <span className="hidden max-w-full truncate text-xs leading-none text-subtext sm:block">
                      {autoDir(entry.role)}
                    </span>
                  )}
                </div>

                <div className="inline-flex shrink-0 items-center rounded-md border border-border-variant bg-background p-0.5">
                  <IconButton
                    type="button"
                    size="small"
                    className="size-6 rounded-sm"
                    aria-label={m.swarm_agent_decrease({ model: autoDir(liveDisplayName) })}
                    disabled={totalAgents <= 1}
                    onClick={() => adjustCount(entry.id, -1)}
                  >
                    <Minus size={11} />
                  </IconButton>
                  <input
                    type="number"
                    min={1}
                    max={12}
                    aria-label={m.swarm_agent_count_input({ model: autoDir(liveDisplayName) })}
                    value={entry.count}
                    onChange={(event) => {
                      const nextVal = Number(event.target.value);
                      if (!Number.isFinite(nextVal) || nextVal < 1) return;
                      setUserEditedAgents(true);
                      setConfig({
                        ...config,
                        agents: config.agents.map((item) =>
                          item.id === entry.id
                            ? { ...item, count: Math.min(12, Math.max(1, Math.round(nextVal))) }
                            : item,
                        ),
                      });
                    }}
                    className="h-6 w-7 border-0 bg-transparent p-0 text-center font-mono text-xs font-medium tabular-nums text-text shadow-none focus:outline-none [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
                  />
                  <IconButton
                    type="button"
                    size="small"
                    className="size-6 rounded-sm"
                    aria-label={m.swarm_agent_increase({ model: autoDir(liveDisplayName) })}
                    disabled={entry.count >= 12}
                    onClick={() => adjustCount(entry.id, 1)}
                  >
                    <Plus size={11} />
                  </IconButton>
                </div>
              </div>
            );
          })}
        </div>

        <p className="mt-2 mb-0 text-xs text-muted">
          {m.swarm_proposal_mix_models_hint()}
        </p>

        <div className="mt-3 flex items-start justify-between gap-3">
          <div className="min-w-0">
            <label htmlFor={swapSwitchId} className="block text-xs font-medium text-text">
              {m.swarm_proposal_model_swap()}
            </label>
            <p id={swapHintId} className="m-0 text-xs text-muted">
              {m.swarm_proposal_model_swap_hint()}
            </p>
          </div>
          <Switch
            id={swapSwitchId}
            aria-describedby={swapHintId}
            checked={allowModelSwap}
            onClick={() => setAllowModelSwap(!allowModelSwap)}
          />
        </div>
      </div>

      <div
        role="note"
        className="flex items-start gap-2 border-t border-accent-amber/40 bg-accent-amber-subtle px-4 py-2 text-xs leading-relaxed text-text"
      >
        <TriangleAlert size={14} className="mt-0.5 shrink-0 text-ink-amber" aria-hidden="true" />
        <p className="m-0 min-w-0">
          {m.swarm_proposal_safety_warning()}
        </p>
      </div>

      <div className="flex flex-col gap-2 border-t border-accent-amber/40 bg-background px-2 py-2">
        {error && (
          <p role="alert" className="m-0 px-2 text-xs text-accent-red">
            {error}
          </p>
        )}
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
          <div className="flex flex-wrap items-center gap-x-1 gap-y-1">
            <Popover.Root modal={false}>
          <Popover.Trigger
            render={
              <Button
                type="button"
                size="compact"
                variant="ghost"
                className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-text"
                aria-label={m.swarm_setup_compute()}
              />
            }
          >
            <BackendLogo kind={computeSpec.kind} size={13} />
            <span className="font-medium">{computeSpec.name}</span>
            <span className="text-subtext tabular-nums">
              {m.swarm_compute_slots_short({ count: config.compute.maxConcurrent })}
            </span>
            <ChevronDown size={12} className="text-muted" aria-hidden="true" />
          </Popover.Trigger>
          <Popover.Portal container={portalContainer}>
            <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="start" sideOffset={6} collisionPadding={8}>
              <Popover.Popup className="w-80 rounded-xl border border-border bg-background p-2 shadow-menu outline-none">
                <div className="mb-1.5 px-1.5 text-2xs font-medium uppercase tracking-wide text-muted">
                  {m.swarm_compute_backends_heading()}
                </div>
                <div className="flex flex-col gap-0.5">
                  {computeBackends.map((spec) => {
                    const selected = spec.kind === config.compute.kind;
                    return (
                      <button
                        key={spec.kind}
                        type="button"
                        onClick={() => setComputeBackend(spec)}
                        className={cn(
                          "flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2 py-1.5 text-start transition-colors duration-120 ease-standard hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus",
                          selected && "bg-surface",
                        )}
                      >
                        <BackendLogo kind={spec.kind} size={16} />
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-medium text-text">{spec.name}</div>
                          {(spec.summary || spec.ready !== null) && (
                            <div className="flex items-center justify-between gap-2 text-2xs leading-normal text-muted">
                              <span className="truncate">{spec.summary}</span>
                              {spec.ready !== null && (
                                <span className={cn("shrink-0", spec.ready ? "text-ink-green" : "text-subtext")}>
                                  {spec.ready ? m.settings_page_ready() : m.settings_page_not_configured()}
                                </span>
                              )}
                            </div>
                          )}
                        </div>
                        {selected && <Check size={14} className="shrink-0 text-text" aria-hidden="true" />}
                      </button>
                    );
                  })}
                </div>
                <div className="mt-2 flex items-center justify-between gap-2 border-t border-border-variant px-1.5 pt-2">
                  <label htmlFor={slotsInputId} className="text-xs text-subtext">
                    {m.swarm_compute_max_concurrent()}
                  </label>
                  <div className="flex items-center gap-1">
                    <IconButton
                      type="button"
                      size="small"
                      aria-label={m.swarm_compute_slots_decrease()}
                      disabled={config.compute.maxConcurrent <= 1}
                      onClick={() => setComputeSlots(config.compute.maxConcurrent - 1)}
                    >
                      <Minus size={12} />
                    </IconButton>
                    <Input
                      id={slotsInputId}
                      type="number"
                      min={1}
                      max={computeSpec.maxSlots}
                      value={config.compute.maxConcurrent}
                      onChange={(event) => setComputeSlots(Number(event.target.value))}
                      className="h-7 w-14 px-2 text-center font-mono text-xs tabular-nums"
                    />
                    <IconButton
                      type="button"
                      size="small"
                      aria-label={m.swarm_compute_slots_increase()}
                      disabled={config.compute.maxConcurrent >= computeSpec.maxSlots}
                      onClick={() => setComputeSlots(config.compute.maxConcurrent + 1)}
                    >
                      <Plus size={12} />
                    </IconButton>
                  </div>
                </div>
              </Popover.Popup>
            </Popover.Positioner>
          </Popover.Portal>
        </Popover.Root>

        <span aria-hidden="true" className="mx-1 hidden h-3.5 w-px bg-border-variant sm:inline-block" />

        <Popover.Root modal={false}>
          <Popover.Trigger
            render={
              <Button
                type="button"
                size="compact"
                variant="ghost"
                className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-text"
                aria-label={m.swarm_setup_time()}
              />
            }
          >
            <Clock size={13} className="text-subtext" aria-hidden="true" />
            <span className="font-medium">{formatSwarmTimeLimit(config.timeLimit)}</span>
            <ChevronDown size={12} className="text-muted" aria-hidden="true" />
          </Popover.Trigger>
          <Popover.Portal container={portalContainer}>
            <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="start" sideOffset={6} collisionPadding={8}>
              <Popover.Popup className="w-72 rounded-xl border border-border bg-background p-3 shadow-menu outline-none">
                <div className="flex items-center justify-between gap-2">
                  <label htmlFor={timeSwitchId} className="text-xs font-medium text-text">
                    {m.swarm_setup_time()}
                  </label>
                  <Switch
                    id={timeSwitchId}
                    checked={config.timeLimit.enabled}
                    onClick={() =>
                      setConfig({
                        ...config,
                        timeLimit: { ...config.timeLimit, enabled: !config.timeLimit.enabled },
                      })
                    }
                  />
                </div>
                {config.timeLimit.enabled ? (
                  <>
                    <div className="mt-2.5 flex items-center gap-1.5">
                      <Input
                        type="number"
                        min={1}
                        aria-label={m.swarm_time_exact_input()}
                        value={config.timeLimit.value}
                        onChange={(event) => setTimeValue(Number(event.target.value))}
                        className="h-8 w-20 font-mono text-xs tabular-nums"
                      />
                      <div className="flex flex-1 items-center gap-0.5 rounded-lg border border-border bg-surface p-0.5">
                        {timeUnits.map((unit) => (
                          <button
                            key={unit.id}
                            type="button"
                            onClick={() =>
                              setConfig({ ...config, timeLimit: { ...config.timeLimit, enabled: true, unit: unit.id } })
                            }
                            className={cn(
                              "flex-1 cursor-pointer rounded-md px-1.5 py-1 text-xs font-medium transition-colors duration-120 ease-standard",
                              config.timeLimit.unit === unit.id
                                ? "bg-background text-text shadow-hairline"
                                : "text-subtext hover:text-text",
                            )}
                          >
                            {unit.label()}
                          </button>
                        ))}
                      </div>
                    </div>
                    <div className="mt-2 flex flex-wrap gap-1">
                      {TIME_PRESETS.map((preset) => (
                        <Button
                          key={`${preset.value}-${preset.unit}`}
                          type="button"
                          size="compact"
                          variant={
                            config.timeLimit.value === preset.value && config.timeLimit.unit === preset.unit
                              ? "primary"
                              : "ghost"
                          }
                          className="text-xs"
                          onClick={() =>
                            setConfig({ ...config, timeLimit: { enabled: true, value: preset.value, unit: preset.unit } })
                          }
                        >
                          {preset.label()}
                        </Button>
                      ))}
                    </div>
                  </>
                ) : (
                  <p className="mt-2 text-xs text-subtext">{m.swarm_time_none()}</p>
                )}
              </Popover.Popup>
            </Popover.Positioner>
          </Popover.Portal>
        </Popover.Root>

        {(billed.agents || billed.compute) && (
          <span aria-hidden="true" className="mx-1 hidden h-3.5 w-px bg-border-variant sm:inline-block" />
        )}
        {billed.agents && (
          <SpendLimitPicker
            label={m.swarm_setup_agent_spend()}
            hint={m.swarm_spend_agents_hint()}
            icon={<Bot size={13} className="text-subtext" aria-hidden="true" />}
            limit={config.agentSpend}
            onChange={(agentSpend) => setConfig({ ...config, agentSpend })}
          />
        )}
        {billed.compute && (
          <SpendLimitPicker
            label={m.swarm_setup_compute_spend()}
            hint={m.swarm_spend_compute_hint()}
            icon={<Cpu size={13} className="text-subtext" aria-hidden="true" />}
            limit={config.computeSpend}
            onChange={(computeSpend) => setConfig({ ...config, computeSpend })}
          />
        )}
          </div>

          <div className="ms-auto flex shrink-0 items-center gap-2">
            <Button
              type="button"
              size="small"
              variant="ghost"
              disabled={launching}
              onClick={onCancel}
            >
              {m.common_cancel()}
            </Button>
            <Button
              type="button"
              size="small"
              variant="primary"
              disabled={launching || config.agents.length === 0 || !goal.trim()}
              onClick={() => void launchSwarm()}
            >
              {m.swarm_proposal_start()}
            </Button>
          </div>
        </div>
      </div>
    </section>
  );
}
