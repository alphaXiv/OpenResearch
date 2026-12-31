import { createContext, useContext } from "react";
import { createApi } from "@/api/api";
import { createAppRequests } from "@/utils/appRequests";
import { createRequests } from "@/api/requests";
import { createEvents } from "@/api/events";
import { createQueryClient, createWorkspaceClient } from "@/api/client";
import { createInvalidation } from "@/queries/invalidation";
import { createProjectQueries, projectLiveUpdates } from "@/queries/projects";
import { createFileQueries, fileLiveUpdates } from "@/queries/files";
import { createSettingsQueries, settingsLiveUpdates } from "@/queries/settings";
import { chatLiveUpdates, createChatQueries } from "@/queries/chat";
import { createChatStore } from "@/queries/chatStore";
import { createGlobalPersistence } from "@/mutations/workspacePersistence";
import { createProjectPersistence } from "./useProjectWorkspace";
import type { createDialogs } from "@/components/ui/dialogs";
import { createComposerState } from "@/utils/chat/composerStash";
import { createUnreadChats } from "@/utils/chat/unreadChats";

export type CompactionSettingsGuard = { dirty: boolean; saving: boolean; discard?: () => void };

export function createWorkspace(dialogs: ReturnType<typeof createDialogs>, identity: string, basePath = "", queryClient = createQueryClient(), machine = "local") {
  const client = createWorkspaceClient(queryClient, identity, basePath);
  const invalidation = createInvalidation(client);
  const requests = createRequests(client, invalidation);
  const { call } = requests;
  const api = createApi(client, requests, invalidation);
  const events = createEvents(client, machine);
  const queries = {
    ...createProjectQueries(client, api, call),
    ...createFileQueries(client, api, call),
    ...createSettingsQueries(client, api, call),
    ...createChatQueries(client, api, call, events),
  };
  const chat = createChatStore(client, queries);
  const persistence = createGlobalPersistence(client, api, queries);
  const projects = createProjectPersistence(client, api, queries);
  events.listen({
    resync() {
      void invalidation.repairLiveQueries();
      void persistence.globalWorkspaceWriter.resume();
      projects.resumeSaves();
    },
  });
  const composers = createComposerState(machine, api, events);
  client.subscribeReplacement(() => composers.dispose());
  const instructionsDraft: { current: { content: string; base: string } | null } = { current: null };
  const compactionSettings: CompactionSettingsGuard = { dirty: false, saving: false };
  const compactionSettingsGuards = new Set<CompactionSettingsGuard>();
  const workspace = {
    ...client,
    api,
    call,
    queries,
    events,
    requests: createAppRequests(),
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
  for (const liveUpdates of [projectLiveUpdates, fileLiveUpdates, settingsLiveUpdates, chatLiveUpdates]) events.listen(liveUpdates(workspace));
  return workspace;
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
