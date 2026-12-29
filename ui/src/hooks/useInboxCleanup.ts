import { useRef } from "react";
import { fmtNumber, type ChatSession } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { ltr, pluralMessage } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";
import type { InboxChat, SidebarMachine } from "@/utils/sidebarLayout";
import { useWorkspace } from "./useWorkspace";

export function useInboxCleanup({ inboxChats, setArchived }: {
  inboxChats: () => Promise<InboxChat[]>;
  setArchived: (session: ChatSession, archived: boolean, working: boolean, machine: SidebarMachine | null) => void;
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;
  const markBelowDone = async (session: ChatSession, machine: SidebarMachine | null) => {
    const chats = await inboxChats().catch((error: unknown) => {
      showAlert(m.chat_inbox_mark_below_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }), "error");
      return null;
    });
    if (!chats) return;
    const at = chats.findIndex((chat) => chat.machine?.id === machine?.id && chat.session.id === session.id);
    if (at >= 0) chats.slice(at + 1).forEach((chat) => setArchived(chat.session, true, false, chat.machine));
  };
  const idleChats = async () => {
    const cutoff = Date.now() - 3 * 24 * 60 * 60 * 1000;
    return (await inboxChats()).filter((chat) => chat.session.updatedAt < cutoff);
  };
  const markIdleDone = async () => (await idleChats()).forEach((chat) => setArchived(chat.session, true, false, chat.machine));
  const latestMarkIdleDone = useRef(markIdleDone);
  latestMarkIdleDone.current = markIdleDone;
  const cleanupScanning = useRef(false);
  const offerInboxCleanup = async () => {
    if (cleanupScanning.current) return;
    try {
      if (localStorage.getItem("sidebar-inbox-intro") === "seen") return;
      localStorage.setItem("sidebar-inbox-intro", "pending");
    } catch { return; }
    cleanupScanning.current = true;
    const stale = await idleChats().catch(() => null).finally(() => { cleanupScanning.current = false; });
    if (!stale) return;
    try { localStorage.setItem("sidebar-inbox-intro", "seen"); } catch {}
    if (!stale.length) return;
    const count = fmtNumber(stale.length);
    showConfirmDialog({
      title: m.sidebar_inbox_intro_title(),
      description: pluralMessage(stale.length, m.sidebar_inbox_intro_body_one, m.sidebar_inbox_intro_body_other)({ count }),
      confirmLabel: m.sidebar_inbox_intro_confirm({ count }),
      cancelLabel: m.sidebar_inbox_intro_keep(),
      onCancel: "close",
      onConfirm: () => latestMarkIdleDone.current(),
    });
  };
  return { markBelowDone, markIdleDone, offerInboxCleanup };
}
