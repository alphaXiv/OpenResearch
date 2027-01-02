import { useSyncExternalStore } from "react";
import { createSharedEventSource, type SharedEventSourceHandle } from "./sharedEventSource";
import {
  fetchRemoteKnowledgeNotes,
  NOTES_EXTERNAL_UPDATE_EVENT,
  saveKnowledgeNotes,
  saveNoteFolders,
  type NotesExternalUpdateDetail,
} from "./notesStore";
import { subscribeNotePlugins } from "./pluginRegistry";
import { getStarterComponents, type NoteComponentEntry } from "./widgetTypes";

interface RegistrySnapshot {
  components: NoteComponentEntry[];
  stateFile: string;
  componentsDir: string;
  cliCommand: string;
  mcpCommand: string;
  sseConnected: boolean;
  loaded: boolean;
}

let snapshot: RegistrySnapshot = {
  components: [...getStarterComponents()],
  stateFile: "~/.local/share/openresearch/notion-notes-dev.json",
  componentsDir: "~/.local/share/openresearch/notes-components",
  cliCommand: "orx notes",
  mcpCommand: "orx notes mcp",
  sseConnected: false,
  loaded: false,
};

const listeners = new Set<() => void>();
let activeEs: SharedEventSourceHandle | null = null;
let idleCloseTimer: ReturnType<typeof setTimeout> | null = null;
let initialFetchDone = false;
let lastDiskComponents: NoteComponentEntry[] = [];

function mergeWithPluginStarters(diskList: readonly NoteComponentEntry[]): NoteComponentEntry[] {
  const starters = getStarterComponents();
  const existingIds = new Set(diskList.map((c) => c.manifest.id));
  const missingStarters = starters.filter((st) => !existingIds.has(st.manifest.id));
  return [...diskList, ...missingStarters];
}

function emit() {
  for (const l of listeners) l();
}

subscribeNotePlugins(() => {
  snapshot = { ...snapshot, components: mergeWithPluginStarters(lastDiskComponents) };
  emit();
});

let lastNotesRefresh = 0;

async function refreshNotes(): Promise<void> {
  if (typeof window === "undefined") return;
  const remote = await fetchRemoteKnowledgeNotes();
  if (!remote || (remote.requestOrder ?? 0) < lastNotesRefresh) return;
  lastNotesRefresh = remote.requestOrder ?? lastNotesRefresh;
  const unclaimed = window.dispatchEvent(
    new CustomEvent<NotesExternalUpdateDetail>(NOTES_EXTERNAL_UPDATE_EVENT, {
      cancelable: true,
      detail: { ...remote, targetNoteId: "*" },
    }),
  );
  if (unclaimed) {
    saveKnowledgeNotes(remote.notes);
    saveNoteFolders(remote.folders);
  }
}

export function getComponentsSnapshot(): RegistrySnapshot {
  return snapshot;
}

function isNoteComponentEntry(value: unknown): value is NoteComponentEntry {
  if (typeof value !== "object" || value === null) return false;
  if (!("code" in value) || typeof value.code !== "string") return false;
  if (!("manifest" in value) || typeof value.manifest !== "object" || value.manifest === null) return false;
  return "id" in value.manifest && typeof value.manifest.id === "string";
}

function readErrorMessage(body: unknown, fallback: string): string {
  if (typeof body === "object" && body !== null && "error" in body && typeof body.error === "string" && body.error) {
    return body.error;
  }
  return fallback;
}

export async function refreshNoteComponents(): Promise<NoteComponentEntry[]> {
  try {
    const res = await fetch("/__notes/components", { cache: "no-store" });
    if (res.ok && (res.headers.get("content-type") ?? "").includes("application/json")) {
      const data: unknown = await res.json();
      const rawComponents =
        typeof data === "object" && data !== null && "components" in data && Array.isArray(data.components)
          ? data.components.filter(isNoteComponentEntry)
          : null;
      lastDiskComponents = rawComponents ?? [];
      const starters = getStarterComponents();
      const existingIds = new Set(lastDiskComponents.map((c) => c.manifest.id));
      const missingStarters = starters.filter((st) => !existingIds.has(st.manifest.id));
      const merged = [...lastDiskComponents, ...missingStarters];
      const stateFile =
        typeof data === "object" && data !== null && "stateFile" in data && typeof data.stateFile === "string" && data.stateFile
          ? data.stateFile
          : snapshot.stateFile;
      const componentsDir =
        typeof data === "object" && data !== null && "componentsDir" in data && typeof data.componentsDir === "string" && data.componentsDir
          ? data.componentsDir
          : snapshot.componentsDir;
      const runtime =
        typeof data === "object" && data !== null && "runtime" in data && typeof data.runtime === "object" && data.runtime !== null
          ? data.runtime
          : null;
      const cliCommand =
        runtime && "cliCommand" in runtime && typeof runtime.cliCommand === "string" && runtime.cliCommand.trim()
          ? runtime.cliCommand.trim()
          : typeof data === "object" && data !== null && "cliCommand" in data && typeof data.cliCommand === "string" && data.cliCommand.trim()
            ? data.cliCommand.trim()
            : snapshot.cliCommand;
      const mcpCommand =
        runtime && "mcpCommand" in runtime && typeof runtime.mcpCommand === "string" && runtime.mcpCommand.trim()
          ? runtime.mcpCommand.trim()
          : typeof data === "object" && data !== null && "mcpCommand" in data && typeof data.mcpCommand === "string" && data.mcpCommand.trim()
            ? data.mcpCommand.trim()
            : snapshot.mcpCommand;
      snapshot = {
        ...snapshot,
        components: merged,
        stateFile,
        componentsDir,
        cliCommand,
        mcpCommand,
        loaded: true,
      };
      emit();
      for (const item of missingStarters) {
        void fetch(`/__notes/components/${encodeURIComponent(item.manifest.id)}`, {
          method: "PUT",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(item),
        }).catch(() => {});
      }
      return snapshot.components;
    }
  } catch {
  }
  snapshot = { ...snapshot, loaded: true };
  emit();
  return snapshot.components;
}

export async function saveNoteComponent(entry: NoteComponentEntry): Promise<NoteComponentEntry> {
  const res = await fetch(`/__notes/components/${encodeURIComponent(entry.manifest.id)}`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(entry),
  });
  if (!res.ok) {
    const err: unknown = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
    throw new Error(readErrorMessage(err, `Failed to save component (${res.status})`));
  }
  const data: unknown = await res.json();
  const saved =
    typeof data === "object" && data !== null && "component" in data && isNoteComponentEntry(data.component)
      ? data.component
      : entry;
  await refreshNoteComponents();
  return saved;
}

export async function deleteNoteComponent(id: string): Promise<void> {
  const res = await fetch(`/__notes/components/${encodeURIComponent(id)}`, { method: "DELETE" });
  if (!res.ok) {
    const err: unknown = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
    throw new Error(readErrorMessage(err, `Failed to delete component (${res.status})`));
  }
  await refreshNoteComponents();
}

function ensureRegistryConnected() {
  if (typeof window === "undefined") return;
  if (idleCloseTimer !== null) {
    clearTimeout(idleCloseTimer);
    idleCloseTimer = null;
  }
  if (!initialFetchDone) {
    initialFetchDone = true;
    void refreshNoteComponents();
  }
  if (activeEs || typeof EventSource === "undefined") return;

  try {
    activeEs = createSharedEventSource({
      url: "/__notes/events",
      eventNames: ["ready", "components", "plugins", "notes"],
      replayEvents: ["ready"],
      onOpen: () => {
        if (!snapshot.sseConnected) {
          snapshot = { ...snapshot, sseConnected: true };
          emit();
        }
      },
      onError: () => {
        if (snapshot.sseConnected) {
          snapshot = { ...snapshot, sseConnected: false };
          emit();
        }
      },
      onEvent: (type) => {
        if (type === "ready") {
          if (!snapshot.sseConnected) {
            snapshot = { ...snapshot, sseConnected: true };
            emit();
          }
        } else if (type === "components") {
          void refreshNoteComponents();
        } else if (type === "plugins") {
          window.dispatchEvent(new CustomEvent("orx:notes-plugins-sse"));
          void refreshNoteComponents();
        } else if (type === "notes") {
          void refreshNotes();
        }
      },
    });
  } catch {
  }
}

function scheduleIdleDisconnect() {
  if (listeners.size > 0 || idleCloseTimer !== null) return;
  idleCloseTimer = setTimeout(() => {
    idleCloseTimer = null;
    if (listeners.size === 0 && activeEs) {
      activeEs.close();
      activeEs = null;
      snapshot = { ...snapshot, sseConnected: false };
    }
  }, 3000);
}

if (typeof window !== "undefined") {
  window.addEventListener("pagehide", () => {
    if (!activeEs) return;
    activeEs.close();
    activeEs = null;
    if (snapshot.sseConnected) {
      snapshot = { ...snapshot, sseConnected: false };
      emit();
    }
  });
  window.addEventListener("pageshow", (event) => {
    if (!event.persisted) return;
    if (listeners.size > 0) {
      ensureRegistryConnected();
      void refreshNoteComponents();
      void refreshNotes();
    } else {
      initialFetchDone = false;
    }
  });
}

export function useNoteComponents(): RegistrySnapshot {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      ensureRegistryConnected();
      return () => {
        listeners.delete(cb);
        scheduleIdleDisconnect();
      };
    },
    getComponentsSnapshot,
    getComponentsSnapshot,
  );
}
