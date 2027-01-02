import { createContext } from "react";
import type { HarnessId, TabOpenIntent } from "./host";

export type NotesOpenFileHandler = (
  path: string,
  sessionId?: string,
  line?: number,
  exp?: string,
  ref?: string,
  intent?: TabOpenIntent,
) => void;

export interface NotesEmbeddedBranch {
  sessionId: string;
  projectId: string;
  title?: string;
}

export interface WidgetBlockPatch {
  widthPx?: number;
  heightPx?: number;
  collapsed?: boolean;
  caption?: string;
  propsPatch?: Record<string, unknown>;
}

export interface NotesHostContextValue {
  currentProjectId: string | null;
  currentSessionId: string | null;
  currentNoteId?: string | null;
  preferredHarness: HarnessId | null;
  preferredModel: string | null;
  onOpenSession?: (sessionId: string, projectId?: string) => void;
  onOpenFile?: NotesOpenFileHandler;
  publishEmbeddedBranch?: (noteId: string, branch: NotesEmbeddedBranch) => () => void;
  getEmbeddedBranch?: (noteId: string) => NotesEmbeddedBranch | undefined;
  onPatchWidgetBlock?: (blockId: string, patch: WidgetBlockPatch, noteId?: string) => void;
  onTransformWidgetProps?: (blockId: string, transform: (propsJson: string) => string) => void;
  onOpenPluginModal?: (modalId: string, payload?: string) => void;
}

export const NotesHostContext = createContext<NotesHostContextValue>({
  currentProjectId: null,
  currentSessionId: null,
  currentNoteId: null,
  preferredHarness: null,
  preferredModel: null,
});

export interface SidebarFileTarget {
  path: string;
  sessionId?: string;
  line?: number;
  exp?: string;
  ref?: string;
}

export interface ResolvedSidebarFile {
  path: string;
  source: "repo" | "artifacts" | "abs";
  sessionId?: string;
}

export function resolveSidebarFileTarget(
  rawPath: string,
  sessionId?: string,
  hasProject = true,
): ResolvedSidebarFile {
  const trimmed = rawPath.trim();
  if (trimmed.startsWith("artifacts/")) {
    const rel = trimmed.slice("artifacts/".length).replace(/^\/+/, "");
    return { path: rel || trimmed, source: hasProject ? "artifacts" : "abs", sessionId };
  }
  if (
    trimmed.startsWith("/") ||
    trimmed === "~" ||
    trimmed.startsWith("~/") ||
    /^[a-zA-Z]:[\\/]/.test(trimmed)
  ) {
    return { path: trimmed, source: "abs", sessionId };
  }
  return { path: trimmed, source: hasProject ? "repo" : "abs", sessionId };
}
