export type NotesTopbarActionId =
  | "copy2ai"
  | "webClip"
  | "components"
  | "fullWidth"
  | "surfaceTheme"
  | "share"
  | "history"
  | "toc"
  | "backlinks"
  | "graph"
  | "smallText"
  | "cover"
  | "copyMd"
  | "duplicate"
  | "toggleAll"
  | "pin"
  | "lock";

export const DEFAULT_TOPBAR_ACTIONS: readonly NotesTopbarActionId[] = [
  "copy2ai",
  "webClip",
  "components",
  "backlinks",
  "fullWidth",
  "surfaceTheme",
  "share",
];

const VALID_TOPBAR_ACTIONS: ReadonlySet<string> = new Set<NotesTopbarActionId>([
  "copy2ai",
  "webClip",
  "components",
  "fullWidth",
  "surfaceTheme",
  "share",
  "history",
  "toc",
  "backlinks",
  "graph",
  "smallText",
  "cover",
  "copyMd",
  "duplicate",
  "toggleAll",
  "pin",
  "lock",
]);

const TOPBAR_STORAGE_KEY = "openresearch-notes-topbar-actions";

function isUnknownArray(value: unknown): value is unknown[] {
  return Array.isArray(value);
}

export function isValidTopbarActionId(raw: string): raw is NotesTopbarActionId {
  return VALID_TOPBAR_ACTIONS.has(raw);
}

export function loadTopbarActions(): NotesTopbarActionId[] {
  try {
    const raw = localStorage.getItem(TOPBAR_STORAGE_KEY);
    if (!raw) return [...DEFAULT_TOPBAR_ACTIONS];
    const parsed: unknown = JSON.parse(raw);
    if (!isUnknownArray(parsed)) return [...DEFAULT_TOPBAR_ACTIONS];
    const clean = Array.from(
      new Set(parsed.filter((x): x is NotesTopbarActionId => typeof x === "string" && isValidTopbarActionId(x))),
    );
    return clean;
  } catch {
    return [...DEFAULT_TOPBAR_ACTIONS];
  }
}

export function saveTopbarActions(actions: readonly NotesTopbarActionId[]): void {
  const clean = Array.from(new Set(actions.filter((x) => VALID_TOPBAR_ACTIONS.has(x))));
  try {
    localStorage.setItem(TOPBAR_STORAGE_KEY, JSON.stringify(clean));
  } catch {
    // Ignore storage errors
  }
}

export function isCustomTopbarActions(actions: readonly NotesTopbarActionId[]): boolean {
  if (actions.length !== DEFAULT_TOPBAR_ACTIONS.length) return true;
  return actions.some((id, idx) => id !== DEFAULT_TOPBAR_ACTIONS[idx]);
}

/**
 * Reorder an existing top-bar action or insert a newly dragged action from the `⋯` menu
 * before/after `targetId` (or at the end when `targetId` is null).
 */
export function reorderTopbarActions(
  current: readonly NotesTopbarActionId[],
  draggedId: NotesTopbarActionId,
  targetId: NotesTopbarActionId | null,
  position: "before" | "after" = "before",
): NotesTopbarActionId[] {
  if (!VALID_TOPBAR_ACTIONS.has(draggedId)) return [...current];
  const without = current.filter((id) => id !== draggedId);
  if (!targetId || targetId === draggedId) {
    if (!targetId) return [...without, draggedId];
    return [...current];
  }
  const idx = without.indexOf(targetId);
  if (idx === -1) return [...without, draggedId];
  const insertAt = position === "after" ? idx + 1 : idx;
  const next = [...without];
  next.splice(insertAt, 0, draggedId);
  return next;
}

export function removeTopbarAction(
  current: readonly NotesTopbarActionId[],
  id: NotesTopbarActionId,
): NotesTopbarActionId[] {
  return current.filter((x) => x !== id);
}

/** Concise copy-link payload: minimal tokens, 100% actionable for any MCP-capable AI agent. */
export function buildCompactCopy2AiText(opts: {
  title: string;
  noteId: string;
  notesStateFile: string;
  mcpServerPath: string;
  mountedRefs?: readonly string[];
}): string {
  const cleanTitle = opts.title.replace(/\s+/g, " ").trim() || "Untitled";
  const lines = [
    `[ORX Note] ${cleanTitle} (id: ${opts.noteId})`,
    `file: ${opts.notesStateFile}`,
    `cli: orx-note read ${opts.noteId} | mcp: node "${opts.mcpServerPath}" --cli`,
  ];
  if (opts.mountedRefs && opts.mountedRefs.length > 0) {
    lines.push(`blocks: ${opts.mountedRefs.join(", ")}`);
  }
  return lines.join("\n");
}
