import type { ChatSession } from "./api";
import { m } from "./paraglide/messages.js";
import { mutPatchChatSession } from "./queries/chat";
import type { Workspace } from "./workspace";

export function showChatUnlockDialog(workspace: Workspace, session: ChatSession, target = workspace) {
  workspace.dialogs.showConfirmDialog({
    title: m.chat_locked_delete_title(),
    description: m.chat_locked_delete_description(),
    confirmLabel: m.chat_unlock(),
    onCancel: "close",
    onConfirm: async () => {
      await mutPatchChatSession.runAsHeadlessPromise(target, session, { locked: false }, {});
    },
  });
}
