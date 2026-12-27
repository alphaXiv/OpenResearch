import { createContext, useContext } from "react";
import { createApi } from "./api";
import { createEvents } from "./events";
import { createQueryClient, createWorkspaceClient } from "./queries/client";
import { createInvalidation } from "./queries/invalidation";
import { createProjectQueries } from "./queries/projects";
import { createFileQueries } from "./queries/files";
import { createSettingsQueries } from "./queries/settings";
import { createChatQueries } from "./queries/chat";
import { createChatStore } from "./queries/chatStore";
import { createGlobalPersistence } from "./workspacePersistence";
import { createProjectPersistence } from "./useProjectWorkspace";
import { createDialogs } from "./dialog";
import { createComposerState } from "./composerStash";
import { createUnreadChats } from "./unreadChats";

export type CompactionSettingsGuard = { dirty: boolean; saving: boolean; discard?: () => void };

export function createWorkspace(identity: string, basePath = "", queryClient = createQueryClient(), machine = "local") {
  const client = createWorkspaceClient(queryClient, identity, basePath);
  const invalidation = createInvalidation(client);
  const api = createApi(client, invalidation);
  const events = createEvents(client, machine);
  const queries = {
    ...createProjectQueries(client, api),
    ...createFileQueries(client, api),
    ...createSettingsQueries(client, api, events),
    ...createChatQueries(client, api, events),
  };
  const chat = createChatStore(client, queries);
  const persistence = createGlobalPersistence(client, api, queries);
  const projects = createProjectPersistence(client, api, queries);
  const dialogs = createDialogs();
  const composers = createComposerState(machine, api, events);
  client.subscribeReplacement(() => composers.dispose());
  const instructionsDraft: { current: { content: string; base: string } | null } = { current: null };
  const compactionSettings: CompactionSettingsGuard = { dirty: false, saving: false };
  const compactionSettingsGuards = new Set<CompactionSettingsGuard>();
  return {
    ...client,
    api,
    queries,
    events,
    invalidation,
    chat,
    persistence,
    projects,
    dialogs,
    composers,
    unread: createUnreadChats(),
    transcriptRowSizes: new Map<string, { size: number; width: number }>(),
    transcriptDisclosures: new Map<string, Map<string, boolean>>(),
    instructionsDraft,
    compactionSettings,
    compactionSettingsGuards,
  };
}

export type Workspace = ReturnType<typeof createWorkspace>;
export type WorkspaceQueries = ReturnType<typeof createProjectQueries> &
  ReturnType<typeof createFileQueries> &
  ReturnType<typeof createSettingsQueries> &
  ReturnType<typeof createChatQueries>;
export type WorkspaceEvents = ReturnType<typeof createEvents>;
export const WorkspaceContext = createContext<Workspace | null>(null);

export function useWorkspace() {
  const workspace = useContext(WorkspaceContext);
  if (!workspace) throw new Error("Workspace is not connected");
  return workspace;
}
