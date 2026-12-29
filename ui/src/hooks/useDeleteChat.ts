import type { RefObject } from "react";
import { useNavigate } from "@tanstack/react-router";
import type { ChatSession, Project } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { mutDeleteChatSession } from "@/mutations/chat";
import { autoDir } from "@/utils/i18n";
import { useWorkspace } from "./useWorkspace";

export function useDeleteChat({ activeSessionId, sidebarProjects, onActiveSessionChangeRef }: {
  activeSessionId: string | null;
  sidebarProjects: Project[];
  onActiveSessionChangeRef: RefObject<(sessionId: string | null, options?: { replace?: boolean }) => void>;
}) {
  const workspace = useWorkspace();
  const { queryClient, dialogs: { showConfirmDialog } } = workspace;
  const navigate = useNavigate();

  function removeSession(session: ChatSession) {
    const target = workspace;
    const title = session.title?.trim() || m.chat_untitled();
    const unnamed = sidebarProjects.find((project) => project.id === session.projectId)?.unnamed;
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
        const active = session.id === activeSessionId;
        if (active && !lastOfUnnamed) onActiveSessionChangeRef.current(null, { replace: true });
        mutDeleteChatSession.runWithOptions(target, session, { onSuccessData: () => {
          if (!lastOfUnnamed) return;
          target.setScopedQueryData(target.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          target.invalidation.removeProject(session.projectId);
          if (active) void navigate({ to: "/projects", replace: true });
        } });
      },
    });
  }

  return removeSession;
}
