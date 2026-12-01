import {
  modelLabel,
  reasoningFor,
  tidyModelName,
  type ComputeSettings,
  type Harness,
  type OptionChoice,
  type SwarmAgentConfig,
  type SwarmConfig as ApiSwarmConfig,
  type SwarmSetupProposal,
} from "../../api";
import { selectionHarness } from "../../modelSelection";
import type { ModelSelection } from "../ModelPicker";
import type { SwarmShape } from "./AgentShapeMark";

export type SwarmTimeUnit = "min" | "h" | "d" | "w";

export interface SwarmAgentEntry {
  id: string;
  selection: ModelSelection;
  displayName: string;
  shortName: string;
  count: number;
  role?: string;
}

export interface SwarmComputeSpec {
  kind: string;
  name: string;
  hardware: string;
  cluster: string;
  rateLabel: string;
  availability: string;
  defaultSlots: number;
  maxSlots: number;
}

export interface SwarmDraftConfig {
  agents: SwarmAgentEntry[];
  compute: {
    kind: string;
    maxConcurrent: number;
  };
  spendLimit: {
    enabled: boolean;
    amountUsd: number;
  };
  timeLimit: {
    enabled: boolean;
    value: number;
    unit: SwarmTimeUnit;
  };
}

export const FALLBACK_THINKING_CHOICES: OptionChoice[] = [
  { id: "low", label: "Low" },
  { id: "medium", label: "Medium" },
  { id: "high", label: "High" },
  { id: "max", label: "Max" },
];

export function thinkingChoicesFor(harnesses: Harness[], selection: ModelSelection): OptionChoice[] {
  const harness = selectionHarness(harnesses, selection);
  if (harness) {
    const advertised = reasoningFor(harness, selection.model);
    if (advertised.choices.length > 0) return advertised.choices;
  }
  return FALLBACK_THINKING_CHOICES;
}

export function defaultSwarmThinking(modelId: string | null | undefined): string {
  const lower = (modelId ?? "").toLowerCase();
  if (lower.includes("haiku") || lower.includes("luna")) return "max";
  return "high";
}

export function shortModelLabel(modelId: string | null | undefined, displayName?: string): string {
  const raw = (displayName || modelId || "").trim();
  if (!raw) return "Agent";
  const lower = raw.toLowerCase();
  if (lower.includes("opus")) return "Opus";
  if (lower.includes("sonnet")) return "Sonnet";
  if (lower.includes("haiku")) return "Haiku";
  if (lower.includes("neon")) return "Neon";
  if (lower.includes("luna")) return "Luna";
  if (lower.includes("gemini")) return raw.replace(/^gemini\s*/i, "Gemini ").split(/\s+/).slice(0, 2).join(" ");
  if (lower.includes("gpt-")) return raw.replace(/^openai\//i, "").toUpperCase();
  const tail = raw.includes("/") ? raw.slice(raw.lastIndexOf("/") + 1) : raw;
  return tail.length > 18 ? `${tail.slice(0, 17)}…` : tail;
}

export function memberModelName(harnesses: Harness[], harnessId: string, modelId: string): string {
  const byHarness = harnesses.find((item) => item.id === harnessId);
  const matched =
    byHarness?.models.find((item) => item.id === modelId)
    ?? harnesses.flatMap((item) => item.models).find((item) => item.id === modelId);
  if (matched?.displayName) return tidyModelName(matched.displayName);
  return tidyModelName(modelLabel(modelId));
}

export function jobKind(id: string): string {
  return id.endsWith("_job") ? id : `${id}_job`;
}

export function computeBackendsFromSettings(settings?: ComputeSettings | null): SwarmComputeSpec[] {
  const targets = settings?.targets ?? [];
  const base: SwarmComputeSpec[] = [
    {
      kind: "local_job",
      name: "Local machine",
      hardware: "Host CPU / GPU",
      cluster: "This device",
      rateLabel: "$0/hr",
      availability: "Ready",
      defaultSlots: 2,
      maxSlots: 8,
    },
    {
      kind: "k8s_job",
      name: "Kubernetes",
      hardware: "Cluster GPUs",
      cluster: "k8s",
      rateLabel: "Cluster",
      availability: "Configured",
      defaultSlots: 4,
      maxSlots: 32,
    },
    {
      kind: "ssh_job",
      name: "SSH host",
      hardware: "Remote GPUs",
      cluster: "ssh",
      rateLabel: "Remote",
      availability: "Configured",
      defaultSlots: 4,
      maxSlots: 16,
    },
    {
      kind: "modal_job",
      name: "Modal",
      hardware: "On-demand GPUs",
      cluster: "Cloud",
      rateLabel: "Metered",
      availability: "Configured",
      defaultSlots: 4,
      maxSlots: 32,
    },
    {
      kind: "slurm_job",
      name: "Slurm",
      hardware: "HPC queue",
      cluster: "Slurm",
      rateLabel: "Cluster",
      availability: "Configured",
      defaultSlots: 4,
      maxSlots: 32,
    },
    {
      kind: "hf_job",
      name: "Hugging Face Jobs",
      hardware: "Managed GPUs",
      cluster: "HF",
      rateLabel: "Metered",
      availability: "Configured",
      defaultSlots: 2,
      maxSlots: 16,
    },
    {
      kind: "openresearch_job",
      name: "OpenResearch Cloud",
      hardware: "Managed GPUs",
      cluster: "Cloud",
      rateLabel: "Metered",
      availability: "Configured",
      defaultSlots: 2,
      maxSlots: 16,
    },
  ];
  if (targets.length === 0) return base;
  const byKind = new Map(base.map((b) => [b.kind, b]));
  const result: SwarmComputeSpec[] = [];
  for (const target of targets) {
    const kind = jobKind(target.id);
    const preset = byKind.get(kind);
    result.push({
      kind,
      name: preset?.name ?? target.id,
      hardware: preset?.hardware ?? "Compute",
      cluster: target.summary || preset?.cluster || target.id,
      rateLabel: preset?.rateLabel ?? "",
      availability: target.configured && target.enabled ? "Ready" : "Setup needed",
      defaultSlots: preset?.defaultSlots ?? 2,
      maxSlots: preset?.maxSlots ?? 16,
    });
  }
  return result;
}

export function defaultSwarmDraftConfig(harnesses?: Harness[]): SwarmDraftConfig {
  const ready = preferredReadyHarnesses(harnesses);
  const agents: SwarmAgentEntry[] = [];
  for (const h of ready.slice(0, 2)) {
    const picked = h.models.find((m) => !/terra/i.test(m.id)) ?? h.models.at(0);
    const model = picked?.id ?? h.defaultModel;
    if (!model) continue;
    const displayName = picked?.displayName || modelLabel(model);
    agents.push({
      id: `${h.id}:${model}`,
      selection: {
        harness: h.id,
        profile: h.profile?.id ?? null,
        model,
        permissionMode: null,
        reasoningLevel: defaultSwarmThinking(model),
      },
      displayName,
      shortName: shortModelLabel(model, displayName),
      count: 2,
    });
  }
  return {
    agents,
    compute: { kind: "local_job", maxConcurrent: 2 },
    spendLimit: { enabled: true, amountUsd: 25 },
    timeLimit: { enabled: true, value: 2, unit: "h" },
  };
}

export function msToTimeLimit(ms: number | null | undefined): SwarmDraftConfig["timeLimit"] {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) {
    return { enabled: false, value: 2, unit: "h" };
  }
  const weekMs = 7 * 86_400_000;
  const dayMs = 86_400_000;
  const hourMs = 3_600_000;
  const minMs = 60_000;
  if (ms >= weekMs && ms % weekMs === 0) return { enabled: true, value: Math.round(ms / weekMs), unit: "w" };
  if (ms >= dayMs && ms % dayMs === 0) return { enabled: true, value: Math.round(ms / dayMs), unit: "d" };
  if (ms >= hourMs && ms % hourMs === 0) return { enabled: true, value: Math.round(ms / hourMs), unit: "h" };
  return { enabled: true, value: Math.max(1, Math.round(ms / minMs)), unit: "min" };
}

function preferredReadyHarnesses(harnesses?: Harness[]): Harness[] {
  const ready = (harnesses ?? []).filter((h) => h.agentReady && h.defaultModel);
  const rank = (id: string) => {
    if (id === "claude-code") return 0;
    if (id === "codex") return 1;
    if (id === "antigravity") return 2;
    if (id === "cursor") return 3;
    if (id === "opencode") return 4;
    return 5;
  };
  return [...ready].sort((a, b) => rank(a.id) - rank(b.id));
}

function resolveDisplayName(
  harnesses: Harness[] | undefined,
  harnessId: string,
  profileId: string | null | undefined,
  modelId: string,
): string {
  const h = harnesses?.find((item) => item.id === harnessId && (item.profile?.id ?? null) === (profileId ?? null))
    ?? harnesses?.find((item) => item.id === harnessId);
  const matched = h?.models.find((m) => m.id === modelId);
  return matched?.displayName || modelLabel(modelId);
}

function defaultComputeKind(computeSettings?: ComputeSettings | null): string {
  const raw = computeSettings?.projectDefault?.backend ?? computeSettings?.defaultBackend ?? null;
  if (raw) return jobKind(raw);
  const configured = computeSettings?.targets.find((t) => t.configured && t.enabled && t.id !== "local");
  if (configured) return jobKind(configured.id);
  return "local_job";
}

export function proposalToDraftConfig(
  proposal: SwarmSetupProposal,
  harnesses?: Harness[],
  computeSettings?: ComputeSettings | null,
): SwarmDraftConfig {
  const fallback = defaultSwarmDraftConfig(harnesses);
  const backends = computeBackendsFromSettings(computeSettings);
  const rawKind = proposal.computeBackend ?? defaultComputeKind(computeSettings);
  const normalizedKind = jobKind(rawKind);
  const spec = backends.find((b) => b.kind === normalizedKind) ?? backends[0];

  const agents: SwarmAgentEntry[] = (proposal.agents ?? [])
    .filter((a) => a.count > 0 && a.model)
    .map((a, idx) => {
      const displayName = resolveDisplayName(harnesses, a.harness, a.profileId, a.model);
      return {
        id: `${a.harness}:${a.model}:${idx}`,
        selection: {
          harness: a.harness,
          profile: a.profileId ?? null,
          model: a.model,
          permissionMode: null,
          reasoningLevel: a.reasoningLevel ?? defaultSwarmThinking(a.model),
        },
        displayName,
        shortName: shortModelLabel(a.model, displayName),
        count: Math.min(12, Math.max(1, a.count)),
        role: a.role?.trim() || undefined,
      };
    });

  const maxConcurrent = proposal.maxConcurrentRuns != null && proposal.maxConcurrentRuns > 0
    ? Math.min(spec.maxSlots, Math.max(1, Math.round(proposal.maxConcurrentRuns)))
    : spec.defaultSlots;

  return {
    agents: agents.length > 0 ? agents : fallback.agents,
    compute: {
      kind: spec.kind,
      maxConcurrent,
    },
    spendLimit: proposal.spendLimitUsd !== undefined
      ? (proposal.spendLimitUsd != null && proposal.spendLimitUsd > 0
        ? { enabled: true, amountUsd: Math.round(proposal.spendLimitUsd) }
        : { enabled: false, amountUsd: 25 })
      : fallback.spendLimit,
    timeLimit: proposal.timeLimitMs !== undefined
      ? msToTimeLimit(proposal.timeLimitMs)
      : fallback.timeLimit,
  };
}

export function recommendedSwarmAgents(maxConcurrentRuns: number): number {
  const slots = Math.max(1, Math.round(maxConcurrentRuns));
  const buffer = Math.max(2, Math.min(6, Math.round(slots * 0.5)));
  return Math.min(24, slots + buffer);
}

export function timeLimitToMs(limit: SwarmDraftConfig["timeLimit"]): number | null {
  if (!limit.enabled) return null;
  const n = Math.max(1, Math.round(limit.value));
  switch (limit.unit) {
    case "min": return n * 60_000;
    case "h": return n * 3_600_000;
    case "d": return n * 86_400_000;
    case "w": return n * 7 * 86_400_000;
  }
}

export function draftConfigToApi(
  draft: SwarmDraftConfig,
  extra?: { kickoffNotes?: string; autoPostRuns?: boolean; assignReviewers?: boolean; allowModelSwap?: boolean },
): ApiSwarmConfig {
  const agents: SwarmAgentConfig[] = draft.agents
    .filter((entry) => entry.count > 0 && entry.selection.model)
    .map((entry) => ({
      harness: entry.selection.harness,
      profileId: entry.selection.profile ?? null,
      model: entry.selection.model!,
      reasoningLevel: entry.selection.reasoningLevel ?? defaultSwarmThinking(entry.selection.model),
      count: entry.count,
    }));
  return {
    agents,
    computeBackend: draft.compute.kind,
    maxConcurrentRuns: draft.compute.maxConcurrent,
    spendLimitUsd: draft.spendLimit.enabled ? draft.spendLimit.amountUsd : null,
    timeLimitMs: timeLimitToMs(draft.timeLimit),
    autoPostRuns: extra?.autoPostRuns ?? true,
    assignReviewers: extra?.assignReviewers ?? true,
    allowModelSwap: extra?.allowModelSwap ?? false,
    kickoffNotes: extra?.kickoffNotes ?? null,
  };
}

export function memberToneClasses(tone: string): { toneClass: string; mentionClass: string } {
  switch (tone) {
    case "green":
      return { toneClass: "text-ink-green", mentionClass: "bg-accent-green-subtle text-ink-green" };
    case "purple":
      return { toneClass: "text-ink-purple", mentionClass: "bg-accent-purple-subtle text-ink-purple" };
    case "orange":
      return { toneClass: "text-ink-orange", mentionClass: "bg-accent-orange-subtle text-ink-orange" };
    case "teal":
      return { toneClass: "text-ink-teal", mentionClass: "bg-accent-teal-subtle text-ink-teal" };
    case "pink":
      return { toneClass: "text-ink-pink", mentionClass: "bg-accent-pink-subtle text-ink-pink" };
    case "amber":
      return { toneClass: "text-ink-amber", mentionClass: "bg-accent-amber-subtle text-ink-amber" };
    case "indigo":
      return { toneClass: "text-ink-indigo", mentionClass: "bg-accent-indigo-subtle text-ink-indigo" };
    default:
      return { toneClass: "text-accent-blue-strong", mentionClass: "bg-accent-blue-subtle text-accent-blue-strong" };
  }
}

export function asAgentShape(shape: string): SwarmShape {
  if (
    shape === "diamond"
    || shape === "triangle"
    || shape === "hexagon"
    || shape === "circle"
    || shape === "square"
    || shape === "pentagon"
  ) {
    return shape;
  }
  return "diamond";
}

export function formatRemainingMs(ms: number): string {
  if (ms <= 0) return "0m";
  const totalMins = Math.ceil(ms / 60_000);
  if (totalMins < 60) return `${totalMins}m`;
  const hours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (hours < 24) return mins > 0 ? `${hours}h ${mins}m` : `${hours}h`;
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours > 0 ? `${days}d ${remHours}h` : `${days}d`;
}
