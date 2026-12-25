import type { ExperimentView } from "./components/DetailDrawer";
import type { CodeView } from "./components/CodeTab";
import type { WorktreeView } from "./components/WorktreeTab";
import { DEMO_MAIN_SESSION_ID, type SwarmMember } from "./api";
import type { TabOpenIntent } from "./tabPreview";
import type { Pane, TaskWorkspace } from "./workspaceState";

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
    ...(state.tabs.includes("terminal") && state.terminalId ? { terminalId: state.terminalId } : {}) };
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
    const open = new Set(state.tabs.map(rightTabKey));
    state.history = saved.history.filter((key) => open.has(key));
    state.previewKey = saved.previewKey && open.has(saved.previewKey) ? saved.previewKey : null;
  }
  state.rightTab = pane ? paneTab(pane) : saved?.active ? paneTab(saved.active) : "experiments";
  state.panelOpen = pane !== undefined;
  state.selectedRunId = pane?.kind === "experiment" ? pane.runId ?? null : null;
  if (state.tabs.includes("terminal")) state.terminalId = saved?.terminalId ?? crypto.randomUUID();
  return applyPane(state, pane);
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
}

function putTab(tabs: RightTab[], tab: RightTab): RightTab[] {
  const key = rightTabKey(tab);
  const open = tabs.find((item) => rightTabKey(item) === key);
  if (!open) return [...tabs, tab];
  if (JSON.stringify(tabPane(open)) === JSON.stringify(tabPane(tab))) return tabs;
  const next = isCodeTab(tab) && isCodeTab(open) ? { ...tab, toggled: open.toggled } : tab;
  return tabs.map((item) => item === open ? next : item);
}

export function openTab(state: OpenTabs, tab: RightTab, intent: TabOpenIntent): OpenTabs {
  const key = rightTabKey(tab);
  if (state.tabs.some((item) => rightTabKey(item) === key)) {
    const promoted = intent === "keepOpen" && state.previewKey === key;
    return { ...state, tabs: putTab(state.tabs, tab), previewKey: promoted ? null : state.previewKey };
  }
  if (intent === "keepOpen") return { ...state, tabs: [...state.tabs, tab] };

  const replaced = state.tabs.find((item) => rightTabKey(item) === state.previewKey);
  return {
    tabs: replaced ? state.tabs.map((item) => item === replaced ? tab : item) : [...state.tabs, tab],
    previewKey: key,
    history: state.history.filter((item) => item !== state.previewKey),
  };
}

export function closeTabs(state: OpenTabs, closing: ReadonlySet<string>): OpenTabs {
  return {
    tabs: state.tabs.filter((tab) => !closing.has(rightTabKey(tab))),
    previewKey: state.previewKey && closing.has(state.previewKey) ? null : state.previewKey,
    history: state.history.filter((key) => !closing.has(key)),
  };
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
    rightTab: "experiments",
    tabs: showProgress ? ["experiments"] : [],
    previewKey: null,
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
  const key = rightTabKey(tab);
  return {
    ...state,
    tabs: putTab(state.tabs, tab),
    history: [...state.history.filter((item) => item !== key), key],
    terminalId: tab === "terminal" ? state.terminalId ?? crypto.randomUUID() : state.terminalId,
  };
}
