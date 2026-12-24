import type { ExperimentView } from "./components/DetailDrawer";
import type { CodeView } from "./components/CodeTab";
import type { WorktreeView } from "./components/WorktreeTab";
import { DEMO_MAIN_SESSION_ID, type SwarmMember } from "./api";
import type { TabOpenIntent } from "./tabPreview";
import type { Pane, TaskWorkspace } from "./workspaceState";
import { MAIN_SPLIT, openSplit, pruneSplits, splitIds, type DockTarget, type SplitTree } from "./panelSplits";

export function tabPane(tab: RightTab, runId?: string | null): Pane {
  if (typeof tab === "string") return { kind: "home", view: tab };
  if ("code" in tab) return { kind: "code", experimentId: tab.experimentId, branch: tab.branch, view: tab.view };
  if ("kind" in tab) {
    if (tab.kind === "plan") return { kind: "plan", sessionId: tab.sessionId, promptId: tab.promptId };
    if (tab.kind === "side") return { kind: "side", sessionId: tab.sessionId };
    return { kind: "subagent", sessionId: tab.sessionId, spawnPartId: tab.spawnPartId };
  }
  if ("path" in tab) return { kind: "file", path: tab.path, source: tab.source, sessionId: tab.sessionId, ref: tab.ref, line: tab.line, branchLabel: tab.branchLabel };
  const selectedRun = runId === undefined ? tab.runId : runId;
  return { kind: "experiment", experimentId: tab.id, view: tab.view, ...(selectedRun ? { runId: selectedRun } : {}) };
}

export function paneTab(pane: Pane): RightTab {
  switch (pane.kind) {
    case "home": return pane.view;
    case "experiment": return { id: pane.experimentId, view: pane.view, ...(pane.runId ? { runId: pane.runId } : {}) };
    case "file": return { path: pane.path, source: pane.source, sessionId: pane.sessionId, ref: pane.ref, line: pane.line, branchLabel: pane.branchLabel };
    case "code": return { code: true, experimentId: pane.experimentId, branch: pane.branch, view: pane.view, toggled: new Set() };
    case "plan": return { kind: "plan", sessionId: pane.sessionId, promptId: pane.promptId, plan: "" };
    case "subagent": return { kind: "subagent", sessionId: pane.sessionId, spawnPartId: pane.spawnPartId };
    case "side": return { kind: "side", sessionId: pane.sessionId };
  }
}

export function rememberWorkspace(state: RightPaneSessionState, scroll: TaskWorkspace["scroll"], sourceModes: TaskWorkspace["sourceModes"]): TaskWorkspace {
  const activeKey = rightTabKey(state.rightTab);
  const tabs = state.tabs.map((tab) => tabPane(tab, rightTabKey(tab) === activeKey ? state.selectedRunId : undefined));
  const expanded: TaskWorkspace["expanded"] = { files: [...state.filesToggled] };
  for (const tab of state.tabs) if (isCodeTab(tab)) expanded[rightTabKey(tab)] = [...tab.toggled];
  return { tabs, active: state.panelOpen ? tabPane(state.rightTab, state.selectedRunId) : null,
    previewKey: state.previewKey, history: state.history,
    expanded, scroll, sourceModes, filesView: state.filesView, scope: state.scope, panelMax: state.panelMax,
    ...(state.tabs.includes("terminal") && state.terminalId ? { terminalId: state.terminalId } : {}),
    ...(typeof state.splitTree === "string" ? {} : { splitTree: state.splitTree, splits: state.splits }) };
}

export function restoreWorkspace(saved: TaskWorkspace | undefined, pane: Pane | undefined): RightPaneSessionState {
  const state = initialRightPaneSessionState();
  if (saved) {
    state.filesView = saved.filesView;
    state.filesToggled = new Set(saved.expanded.files);
    state.scope = saved.scope;
    state.panelMax = saved.panelMax;
    state.tabs = saved.tabs.map((item) => {
      const tab = paneTab(item);
      return isCodeTab(tab) ? { ...tab, toggled: new Set(saved.expanded[rightTabKey(tab)] ?? []) } : tab;
    });
    state.splitTree = saved.splitTree ?? MAIN_SPLIT;
    state.splits = saved.splits ?? {};
    const open = new Set(state.tabs.map(rightTabKey));
    state.history = saved.history.filter((key) => open.has(key) || isSwarmKey(key));
    state.previewKey = saved.previewKey && open.has(saved.previewKey) ? saved.previewKey : null;
  }
  state.rightTab = pane ? paneTab(pane) : saved?.active ? paneTab(saved.active) : "experiments";
  state.panelOpen = pane !== undefined;
  state.selectedRunId = pane?.kind === "experiment" ? pane.runId ?? null : null;
  if (state.tabs.includes("terminal")) state.terminalId = saved?.terminalId ?? crypto.randomUUID();
  const shown = state.history.filter((key) => !isSwarmKey(key)).at(-1);
  return pane && shown === rightTabKey(paneTab(pane)) ? { ...state, tabs: putTab(state.tabs, paneTab(pane)) } : applyPane(state, pane);
}

export interface ExpViewDef {
  id: string;
  view: ExperimentView;
  runId?: string;
}

export interface FileViewDef {
  path: string;
  source?: "repo" | "artifacts" | "abs";
  sessionId?: string;
  ref?: string;
  branchLabel?: string;
  line?: number;
  lineScrollRequest?: number;
}

export const fileTabKey = (t: FileViewDef) =>
  `${t.source ?? "repo"}:${t.sessionId ?? ""}:${t.ref ?? ""}:${t.path}`;

export const fileScrollKey = (projectId: string, ownerSessionId: string | null, tab: FileViewDef) =>
  `${projectId}:${ownerSessionId ?? ""}:${fileTabKey(tab)}`;

export interface PlanViewDef {
  kind: "plan";
  sessionId: string;
  promptId: string;
  plan: string;
}

export interface SubagentViewDef {
  kind: "subagent";
  sessionId: string;
  spawnPartId: string;
  label?: string;
}

export interface SideChatViewDef {
  kind: "side";
  sessionId: string | null;
  mountKey?: string;
}

export interface CodeTabDef {
  code: true;
  experimentId: string;
  branch: string;
  view: CodeView;
  toggled: ReadonlySet<string>;
}

export type RightTab =
  | "experiments"
  | "files"
  | "artifacts"
  | "terminal"
  | ExpViewDef
  | FileViewDef
  | PlanViewDef
  | SubagentViewDef
  | SideChatViewDef
  | CodeTabDef;

export interface SwarmTab {
  key: string;
  swarmId: string;
  member: SwarmMember | null;
}

export type StripTab = RightTab | SwarmTab;

export const isCodeTab = (tab: StripTab): tab is CodeTabDef => typeof tab === "object" && "code" in tab;
export const isFileTab = (tab: StripTab): tab is FileViewDef => typeof tab === "object" && "path" in tab;
export const isPlanTab = (tab: StripTab): tab is PlanViewDef => typeof tab === "object" && "promptId" in tab;
export const isSubagentTab = (tab: StripTab): tab is SubagentViewDef => typeof tab === "object" && "spawnPartId" in tab;
export const isSwarmTab = (tab: StripTab): tab is SwarmTab => typeof tab === "object" && "swarmId" in tab;

const SWARM_KEY = "swarm:";
export const SWARM_BOARD_TAB = `${SWARM_KEY}board`;
export const swarmMemberKey = (sessionId: string) => `${SWARM_KEY}member:${sessionId}`;
export const isSwarmKey = (key: string) => key.startsWith(SWARM_KEY);

export const stripTabKey = (tab: StripTab) => isSwarmTab(tab) ? tab.key : rightTabKey(tab);

export function rightTabKey(tab: RightTab): string {
  if (typeof tab === "string") return `home:${tab}`;
  if ("code" in tab) return `code:${tab.branch}`;
  if ("kind" in tab) {
    if (tab.kind === "plan") return `plan:${tab.promptId}`;
    return tab.kind === "side" ? `side:${tab.sessionId ?? "draft"}` : `subagent:${tab.spawnPartId}`;
  }
  if ("path" in tab) return `file:${fileTabKey(tab)}`;
  return `experiment:${tab.id}:${tab.view}`;
}

export interface OpenTabs {
  tabs: RightTab[];
  previewKey: string | null;
  history: string[];
  splitTree: SplitTree;
  splits: Record<string, string>;
}

export const NO_TABS: OpenTabs = { tabs: [], previewKey: null, history: [], splitTree: MAIN_SPLIT, splits: {} };

export function splitOf({ splitTree, splits }: OpenTabs, key: string | undefined): string {
  const ids = splitIds(splitTree);
  const split = key === undefined ? undefined : splits[key];
  return split !== undefined && ids.includes(split) ? split : ids[0];
}

export function touchTab(state: OpenTabs, key: string): OpenTabs {
  return { ...state, history: [...state.history.filter((item) => item !== key), key] };
}

export function shownIn(state: OpenTabs, split: string, keys: string[]): string | undefined {
  const own = keys.filter((key) => splitOf(state, key) === split);
  return [...state.history].reverse().find((key) => own.includes(key)) ?? own.at(-1);
}

function putTab(tabs: RightTab[], tab: RightTab): RightTab[] {
  const key = rightTabKey(tab);
  const open = tabs.find((item) => rightTabKey(item) === key);
  if (!open) return [...tabs, tab];
  if (JSON.stringify(tabPane(open)) === JSON.stringify(tabPane(tab))) return tabs;
  const next = isCodeTab(tab) && isCodeTab(open) ? { ...tab, toggled: open.toggled } : tab;
  return tabs.map((item) => item === open ? next : item);
}

export function openTab(state: OpenTabs, tab: RightTab, intent?: TabOpenIntent): OpenTabs {
  const key = rightTabKey(tab);
  const open = state.tabs.some((item) => rightTabKey(item) === key);
  const replaced = open || intent !== "preview" ? undefined : state.tabs.find((item) => rightTabKey(item) === state.previewKey);
  if (!replaced) {
    const promoted = intent === "keepOpen" && state.previewKey === key;
    const previewKey = !open && intent === "preview" ? key : promoted ? null : state.previewKey;
    const splits = open ? state.splits : { ...state.splits, [key]: splitOf(state, state.history.at(-1)) };
    return touchTab({ ...state, tabs: putTab(state.tabs, tab), previewKey, splits }, key);
  }

  const replacedKey = rightTabKey(replaced);
  const { [replacedKey]: _, ...splits } = state.splits;
  return touchTab({
    ...state,
    tabs: state.tabs.map((item) => item === replaced ? tab : item),
    previewKey: key,
    history: state.history.filter((item) => item !== replacedKey),
    splits: { ...splits, [key]: splitOf(state, replacedKey) },
  }, key);
}

export function closeTabs(state: OpenTabs, closing: ReadonlySet<string>): OpenTabs {
  return {
    ...state,
    tabs: state.tabs.filter((tab) => !closing.has(rightTabKey(tab))),
    previewKey: state.previewKey && closing.has(state.previewKey) ? null : state.previewKey,
    history: state.history.filter((key) => !closing.has(key)),
    splits: Object.fromEntries(Object.entries(state.splits).filter(([key]) => !closing.has(key))),
  };
}

export function placeBefore<T extends StripTab>(tabs: T[], key: string, before: string | undefined): T[] {
  const tab = tabs.find((item) => stripTabKey(item) === key);
  if (!tab) return tabs;
  const rest = tabs.filter((item) => item !== tab);
  const index = rest.findIndex((item) => stripTabKey(item) === before);
  return index < 0 ? [...rest, tab] : [...rest.slice(0, index), tab, ...rest.slice(index)];
}

export function dockTab(state: OpenTabs, key: string, target: DockTarget, before: string | undefined, keys: string[]): OpenTabs {
  const used = new Set(keys.map((item) => splitOf(state, item)));
  const splitTree = pruneSplits(state.splitTree, used) ?? state.splitTree;
  const splits = Object.fromEntries(keys.map((item) => [item, splitOf(state, item)]));
  if ("index" in target) {
    return touchTab({ ...state, tabs: placeBefore(state.tabs, key, before), splitTree, splits: { ...splits, [key]: target.split } }, key);
  }

  const id = crypto.randomUUID();
  return touchTab({ ...state, splitTree: openSplit(splitTree, target, id), splits: { ...splits, [key]: id } }, key);
}

export interface RightPaneSessionState extends OpenTabs {
  rightTab: RightTab;
  terminalId: string | null;
  filesView: WorktreeView;
  filesToggled: ReadonlySet<string>;
  selectedRunId: string | null;
  scope: "agent" | "project";
  panelOpen: boolean;
  panelMax: boolean;
}

export function initialRightPaneSessionState(
  sessionId?: string,
  firstDemoOpen = false,
): RightPaneSessionState {
  const showProgress = sessionId === DEMO_MAIN_SESSION_ID && firstDemoOpen;
  return {
    ...NO_TABS,
    rightTab: "experiments",
    tabs: showProgress ? ["experiments"] : [],
    history: showProgress ? [rightTabKey("experiments")] : [],
    terminalId: null,
    filesView: "files",
    filesToggled: new Set(),
    selectedRunId: null,
    scope: "project",
    panelOpen: showProgress,
    panelMax: false,
  };
}

export function defaultTaskWorkspace(sessionId: string | undefined, firstDemoOpen: boolean): TaskWorkspace | undefined {
  const state = initialRightPaneSessionState(sessionId, firstDemoOpen);
  return state.panelOpen ? rememberWorkspace(state, {}, {}) : undefined;
}

export function applyPane(state: RightPaneSessionState, pane: Pane | undefined): RightPaneSessionState {
  if (!pane) return state;
  const tab = paneTab(pane);
  return {
    ...state,
    ...openTab(state, tab),
    terminalId: tab === "terminal" ? state.terminalId ?? crypto.randomUUID() : state.terminalId,
  };
}
