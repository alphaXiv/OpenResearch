import type { ChatMessage, ChatPart, ChatPrompt, ChatToolState, Run } from "./api";
import type { ApiRun, WireMessage, WirePart, WirePrompt, WireToolState } from "./api.gen";
import type { Flag, RunMonitor, RunMonitorEvent, RunMonitorSummary } from "./runMonitorTypes";
import { isRecord } from "@/utils/workspaceState";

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

const isMonitorSummary = (value: unknown): value is RunMonitorSummary => isRecord(value);

export const isFlag = (value: unknown): value is Flag => isRecord(value) && typeof value.id === "string";

const isRun = <T extends ApiRun>(run: T): run is T & Run =>
  run.contact?.type !== "live" && (run.monitor == null || isMonitorSummary(run.monitor));

export function toRun<T extends ApiRun>(run: T): Omit<T, "contact" | "monitor"> & Pick<Run, "contact" | "monitor"> {
  if (isRun(run)) return run;
  const { contact, monitor } = run;
  return { ...run, contact: contact?.type === "live" ? null : contact, monitor: isMonitorSummary(monitor) ? monitor : null };
}

const isToolState = (state: WireToolState): state is ChatToolState =>
  state.input === undefined || isRecord(state.input) && (state.input.outputFiles === undefined || Array.isArray(state.input.outputFiles));

function toToolState(state: WireToolState): ChatToolState {
  if (isToolState(state)) return state;
  return { ...state, input: isRecord(state.input) ? { ...state.input, outputFiles: undefined } : undefined };
}

const isPrompt = (prompt: WirePrompt): prompt is ChatPrompt => prompt.toolInput === undefined || isRecord(prompt.toolInput);

const toPrompt = (prompt: WirePrompt): ChatPrompt => isPrompt(prompt) ? prompt : { ...prompt, toolInput: undefined };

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
