import type { ChatMessage, ChatPart, ChatPrompt, ChatToolState, Project, Run, SwarmSetupProposal } from "./api";
import type { ApiRun, Pane as SavedPane, ProjectView, WireMessage, WirePart, WirePrompt, WireToolState, WorkspaceState } from "./api.gen";
import type { Flag, RunMonitor, RunMonitorEvent, RunMonitorSummary, RunRule } from "./runMonitor/types";
import { isRecord, parsePane, type Pane, type ProjectWorkspace, type TaskWorkspace } from "./workspaceState";

const holds = (value: unknown, lists: string[], records: string[]): value is Record<string, unknown> =>
  isRecord(value) && lists.every((name) => Array.isArray(value[name])) && records.every((name) => isRecord(value[name]));

export const isRunMonitor = (value: unknown): value is RunMonitor =>
  holds(value, ["phases", "flags", "rules"], ["stageOrder", "latest", "series", "rows", "groups", "media", "versus", "counts"])
  && holds(value.view, ["headline", "blocks"], ["signals"])
  && holds(value.watch, ["looks"], []);

const isMonitorDelta = (value: unknown): value is RunMonitorEvent =>
  holds(value, ["phases", "flags", "rules"], ["stageOrder", "latest", "groups", "media", "versus", "counts", "append", "appendRows", "dropRows"])
  && holds(value.watch, ["looks"], []);

export function toRunMonitorEvent(value: unknown): RunMonitorEvent | null {
  if (isMonitorDelta(value)) return value;
  if (!isRecord(value) || typeof value.runId !== "string") return null;
  return { runId: value.runId, rev: Number(value.rev), generation: String(value.generation), reset: true };
}

const isMonitorSummary = (value: unknown): value is RunMonitorSummary => holds(value, [], ["signals", "bindings"]);

const isRule = (value: unknown): value is RunRule =>
  isRecord(value) && typeof value.name === "string" && typeof value.text === "string";

export const isFlag = (value: unknown): value is Flag => isRecord(value) && typeof value.id === "string";

const isRun = <T extends ApiRun>(run: T): run is T & Run =>
  run.contact?.type !== "live" && (run.monitor == null || isMonitorSummary(run.monitor)) && (run.outcome?.rule === undefined || isRule(run.outcome.rule));

export function toRun<T extends ApiRun>(run: T): Omit<T, "contact" | "monitor" | "outcome"> & Pick<Run, "contact" | "monitor" | "outcome"> {
  if (isRun(run)) return run;
  const { contact, monitor, outcome } = run;
  return {
    ...run,
    contact: contact?.type === "live" ? null : contact,
    monitor: isMonitorSummary(monitor) ? monitor : null,
    outcome: outcome && { ...outcome, rule: isRule(outcome.rule) ? outcome.rule : undefined },
  };
}

const isProject = (project: ProjectView): project is ProjectView & Project => project.icon === undefined || isRecord(project.icon);
export const toProject = (project: ProjectView): Project => isProject(project) ? project : { ...project, icon: undefined };

const isToolState = (state: WireToolState): state is ChatToolState =>
  state.input === undefined || isRecord(state.input) && (state.input.outputFiles === undefined || Array.isArray(state.input.outputFiles));

function toToolState(state: WireToolState): ChatToolState {
  if (isToolState(state)) return state;
  return { ...state, input: isRecord(state.input) ? { ...state.input, outputFiles: undefined } : undefined };
}

const isSwarmSetup = (value: unknown): value is SwarmSetupProposal =>
  isRecord(value) && (value.agents === undefined || Array.isArray(value.agents));

const isPrompt = (prompt: WirePrompt): prompt is ChatPrompt =>
  prompt.resolved !== undefined
  && (prompt.toolInput === undefined || isRecord(prompt.toolInput))
  && (prompt.swarmSetup === undefined || isSwarmSetup(prompt.swarmSetup));

const toPrompt = (prompt: WirePrompt): ChatPrompt => isPrompt(prompt) ? prompt : {
  ...prompt,
  resolved: prompt.resolved ?? false,
  toolInput: isRecord(prompt.toolInput) ? prompt.toolInput : undefined,
  swarmSetup: isSwarmSetup(prompt.swarmSetup) ? prompt.swarmSetup : undefined,
};

const isPart = (part: WirePart): part is ChatPart =>
  (!part.state || isToolState(part.state)) && (!part.prompt || isPrompt(part.prompt)) && (part.children ?? []).every(isPart);

export const toPart = (part: WirePart): ChatPart => isPart(part) ? part : {
  ...part,
  state: part.state && toToolState(part.state),
  prompt: part.prompt && toPrompt(part.prompt),
  children: part.children?.map(toPart),
};

const isMessage = (message: WireMessage): message is ChatMessage => message.parts.every(isPart);
export const toMessage = (message: WireMessage): ChatMessage =>
  isMessage(message) ? message : { ...message, parts: message.parts.map(toPart) };

const toPane = (pane: SavedPane): Pane | undefined =>
  pane.kind === "side" ? { kind: "side", sessionId: pane.sessionId ?? null } : parsePane(pane);

export function toProjectWorkspace(saved: WorkspaceState): ProjectWorkspace {
  const task = ({ tabs, active, previewKey, terminalId, ...rest }: WorkspaceState["tasks"][string]): TaskWorkspace => ({
    ...rest,
    tabs: tabs.flatMap((tab) => toPane(tab) ?? []),
    active: (active && toPane(active)) ?? null,
    previewKey: previewKey ?? null,
    ...(terminalId && { terminalId }),
  });
  return {
    ...saved,
    version: 1,
    lastTaskId: saved.lastTaskId ?? null,
    lastLocation: saved.lastLocation ?? null,
    tasks: Object.fromEntries(Object.entries(saved.tasks).map(([key, value]) => [key, task(value)])),
  };
}
