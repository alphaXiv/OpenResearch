import type { ChatActiveRun } from "../api";

/** A measurement as the server keeps it; JSON can't carry NaN, so it arrives as "NaN", "Infinity" or "-Infinity". */
export type SignalValue = number | string | null;
export type Point = [number, number | null];
export type Bindings = Record<string, SignalValue | Versus>;

export type FlagState = "raised" | "waking" | "agent_looking" | "waiting" | "asking" | (string & {});

export interface Versus {
  d: number;
  good: boolean;
  flat: boolean;
  mag: number;
  parent: number;
  step?: number;
}

export type VersusBy = "step" | "final";

export interface Sentence {
  template: string;
  t: number;
}

export interface RunRule {
  name: string;
  text: string;
  does: "stop" | "ask";
}

export interface SignalSpec {
  label?: string;
  unit?: string;
  digits?: number;
  better?: "lower" | "higher";
  smooth?: number;
  as?: "duration" | "compact";
  scale?: number;
  sign?: boolean;
  pick?: "latest" | "best";
  labels?: Record<string, string>;
  vs?: VersusBy;
}

export interface ChartSeries {
  x: string;
  y: string;
  label?: string;
  ghost?: boolean;
}

export type Signals = Record<string, SignalSpec>;

export type ChartEdit =
  | { kind: "x" | "y"; log: boolean }
  | { kind: "smooth"; signal: string; weight: number | null };

export interface ChartBlock {
  chart: string[];
  x?: string;
  from?: string;
  series?: ChartSeries[];
  by?: string;
  xScale?: "log";
  yScale?: "log";
  xRange?: "parent";
  mark?: "line" | "points" | "bars";
  ghost?: "parent" | "false";
}

export type ViewBlock = { phase?: string; title?: string } & (
  | ChartBlock
  | { stats: string[]; vs?: VersusBy }
  | { table: string; columns: string[]; last?: number; vs?: "parent" | VersusBy }
  | { bars: string; by: string }
  | { cells: string }
  | { media: string; last: number }
  | { text: string }
);

export interface ViewTree {
  signals: Signals;
  headline: string[];
  blocks: ViewBlock[];
}


export type BriefLabel = "question" | "healthy" | "noise" | "worth_a_flag" | "from_parent" | "decided";

export interface Look {
  id: string;
  at: number;
  kind: "change" | "ceiling" | "manual" | "terminal";
  whole: number | null;
  said: "same" | "new" | "flag" | "error" | "interrupted" | (string & {});
  text: string;
  template: string | null;
  bindings: Bindings | null;
  with: string[];
  why: string;
  stage: string | null;
  withheld: string[];
  omitted?: string | null;
  notedUnder?: number | null;
}

interface Evidence {
  lines: string[];
  from: number | null;
  to: number | null;
  ident: string;
  byteFrom: number;
  byteTo: number;
}

export interface Flag {
  id: string;
  at: number;
  whole: number | null;
  template: string;
  detail: string;
  text?: string;
  bindings?: Bindings | null;
  evidence: Evidence | null;
  state: FlagState | "kept" | "stopped";
  handback?: number | null;
  choice?: {
    by: "user" | "agent" | "rule" | null;
    c: "stop" | "keep" | "ask";
    at: number | null;
    reason?: string | null;
    rule?: string | null;
    moot?: boolean;
    unsettled?: boolean;
  };
  source: "look" | "tripwire" | "rule" | (string & {});
  lookId?: string;
  noted?: { at: number; text: string; lookId: string }[];
}

export interface Setup {
  line: string | null;
  stage: string | null;
  startsAt: number | null;
}

export interface StageOrder {
  index: number | null;
  count: number | null;
  first: number | null;
}

export interface RunMonitorSummary {
  tone: "starting" | "running" | "flag" | "done" | "failed" | "stopped" | "revising" | (string & {});
  whole: number | null;
  stage: { name: string; done: number | null; of: number | null; unit: string | null } | null;
  stageOrder: StageOrder;
  headline: { name: string; label: string; value: SignalValue } | null;
  sentence: Sentence | null;
  bindings: Bindings;
  signals: Signals;
  estimate: Omit<Estimate, "pastLimitMs"> | null;
  segments?: Progress["segments"];
  unavailable?: string;
  availability?: { state: "stale" | "rebuilding" | (string & {}); reason: string | null };
  limitEndsAt: number | null;
  flag: { id: string; state: FlagState; handback?: number | null; template?: string | null; text?: string | null; bindings?: Bindings | null } | null;
  setup: Setup | null;
  logError: string | null;
  rev: number;
  generation: string;
  asOf: number;
}

export interface RunOutcome {
  by: "user" | "agent" | "rule";
  rule?: RunRule;
  at: number;
  reason?: string | null;
}

export interface Phase {
  name: string;
  of: number | null;
  unit: string | null;
  priorMs: number | null;
  startedAt: number | null;
  endedAt: number | null;
  planned?: boolean;
  skipped?: boolean;
}

export interface Progress {
  phase: number;
  done: number | null;
  segments: { weight: number; fill: number | null }[];
  whole: number | null;
  lastAt: number | null;
  stallMs: number | null;
}

export interface Estimate {
  loMs: number | null;
  midMs: number | null;
  hiMs: number | null;
  at: number;
  pending: boolean;
  pastLimitMs?: number | null;
  floor: boolean;
  untimed?: string[];
}

export interface Cost {
  soFar: number | null;
  projected: number | null;
  spend: number | null;
  budget: number | null;
}

export interface Watch {
  state: "on" | "off" | "no_model" | "needs_pick" | "none" | "unknown" | (string & {});
  model: string | null;
  why?: string | null;
  looks: Look[];
  spentUsd: number | null;
  tokens?: number;
  floorUntil?: number | null;
  error: { code: string; message: string } | null;
}

export interface MediaItem {
  path: string;
  version: string;
}

export interface MediaGallery {
  items: MediaItem[];
  skipped?: number;
  truncated?: boolean;
  error?: { kind: "unsupported"; backend: string } | { kind: "unreadable"; detail: string };
}

export interface RunMonitor {
  runId: string;
  rev: number;
  generation: string;
  asOf: number;
  availability: { state: "live" | "stale" | "rebuilding" | "unavailable" | (string & {}); reason: string | null; collectionIncomplete?: true };
  view: ViewTree;
  viewFrom: { experimentId: string; markup: string; isDefault: boolean };
  source: "declared" | "pattern" | "detected" | "trackio" | null;
  pattern?: string;
  phases: Phase[];
  stageOrder: StageOrder;
  progress: Progress | null;
  x: { name: string; max: number | null };
  latest: Record<string, SignalValue>;
  best?: Record<string, SignalValue>;
  series: Record<string, Point[]>;
  seriesRev: number;
  rows: Record<string, Record<string, SignalValue>[]>;
  groups: Record<string, Record<string, { key: string; ok: number; n: number }[]>>;
  media: Record<string, MediaGallery>;
  parent: { runId: string; phase: string | null; series: Record<string, Point[]>; rows?: Record<string, Record<string, SignalValue>[]> } | null;
  logError: string | null;
  pace?: { times: number; than: "parent" | "earlier" } | null;
  disagrees?: { stage: string; of: number; unit: string | null; table: string; rows: number } | null;
  headline: string | null;
  versus: Record<VersusBy, Record<string, Versus>>;
  counts: Record<string, number>;
  estimate: Estimate | null;
  limit: { endsAt: number } | null;
  cost: Cost | null;
  watch: Watch;
  sentence: Sentence | null;
  flagId: string | null;
  flags: Flag[];
  setup: Setup | null;
  revising: boolean;
  brief: { label: BriefLabel; text: string }[];
  rules: RunRule[];
  statusText: string;
}

export type RunMonitorEvent =
  | (Pick<RunMonitor, "runId" | "rev" | "generation"> & { reset: true; watch?: Watch })
  | (Omit<RunMonitor, "view" | "parent" | "series" | "rows"> & {
    reset?: never;
    appendFrom: number;
    append: RunMonitor["series"];
    appendRows: RunMonitor["rows"];
    dropRows: Record<string, number>;
  });

export interface ChatShownRun extends ChatActiveRun {
  experimentSlug: string;
  runNo: number;
  runCount: number;
  watch?: ChatWatch | null;
}

export interface ChatWatch {
  lookId: string;
  at: number;
  runIds: string[];
  keys: Record<string, string>;
  summary: { template: string } | null;
}

export type ShownRun = ChatActiveRun & Partial<Pick<ChatShownRun, "experimentSlug" | "runNo" | "runCount" | "watch">>;
