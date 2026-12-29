import type { ChatSession, Project } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { mutPatchChatSession, mutDeleteChatSession } from "@/mutations/chat";
import { autoDir } from "@/utils/i18n";
import type { SidebarMachine } from "@/utils/sidebarLayout";
import { taskLocation } from "@/utils/workspaceState";
import { useWorkspace } from "./useWorkspace";

export function useSidebarSessionEdits({ sidebarProjects, isOpen, showOn }: {
  sidebarProjects: Project[];
  isOpen: (machine: SidebarMachine | null, sessionId: string) => boolean;
  showOn: (machine: string, href: string, replace?: boolean) => void;
}) {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const { queryClient } = workspace;

  function setArchived(session: ChatSession, archived: boolean, working: boolean, machine: SidebarMachine | null = null) {
    const target = machine?.workspace ?? workspace;
    if (!archived || !working) {
      mutPatchChatSession.run(target, session, { archived });
      return;
    }
    showConfirmDialog({
      title: m.chat_inbox_stop_done_title(),
      description: m.chat_inbox_stop_done_description(),
      confirmLabel: m.chat_inbox_stop_done_confirm(),
      destructive: true,
      onCancel: "close",
      onConfirm: async () => {
        await mutPatchChatSession.runAsHeadlessPromise(target, session, "stop-and-archive", {});
      },
    });
  }

  function rename(session: ChatSession, title: string, machine: SidebarMachine | null = null) {
    mutPatchChatSession.run(machine?.workspace ?? workspace, session, { title });
  }

  function removeSession(session: ChatSession, machine: SidebarMachine | null = null) {
    const target = machine?.workspace ?? workspace;
    const title = session.title?.trim() || m.chat_untitled();
    const unnamed = (machine?.projects ?? sidebarProjects).find((project) => project.id === session.projectId)?.unnamed;
    const siblings = queryClient.getQueryData(target.queries.listChatSessionsQuery(session.projectId).queryKey)?.filter((row) => row.id !== session.id && !row.sideParentSessionId);
    const lastOfUnnamed = unnamed && !siblings?.length;
    showConfirmDialog({
      title: m.chat_delete_forever(),
      description: lastOfUnnamed
        ? m.chat_delete_scratch_session_confirm({ title: autoDir(title) })
        : session.sideParentSessionId
          ? m.side_chat_delete_confirm({ title: autoDir(title) })
          : m.chat_delete_session_confirm({ title: autoDir(title) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => {
        const active = isOpen(machine, session.id);
        const machineId = machine?.id ?? "local";
        if (active && !lastOfUnnamed) showOn(machineId, taskLocation(session.projectId, null), true);
        mutDeleteChatSession.runWithOptions(target, session, { onSuccessData: () => {
          if (!lastOfUnnamed) return;
          target.setScopedQueryData(target.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          target.invalidation.removeProject(session.projectId);
          if (active) showOn(machineId, "/projects", true);
        } });
      },
    });
  }

  return { setArchived, rename, removeSession };
}
