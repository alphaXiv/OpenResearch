import { routePath } from "./apiPath";
import type { AttachmentRef, TextAnnotation, UploadedAttachment } from "./api.gen";
import type { NativeChat, SidebarChatCursor, SidebarChatPage, TurnOptions } from "./api";
import { ConnectionLostError, type WorkspaceClient } from "./client";
import { RejectedResponseError, UnconfirmedSendError } from "./apiErrors";
import type { Requests } from "./requests";
import { isRecord } from "@/utils/workspaceState";
import { toMessage, toPart, toProject } from "./wire";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";

export function createChatApi(client: WorkspaceClient, { json, call }: Requests) {
  const { url } = client;

  const chatAttachmentUrl = (name: string) =>
    url(routePath("chat.attachments.name", { name }));

  type UploadOptions = { onProgress?: (loaded: number, total: number) => void; signal?: AbortSignal };

  const uploadChatAttachment = async (file: File, opts: UploadOptions = {}) => {
    const path = `${routePath("chat.attachments", null)}?name=${encodeURIComponent(file.name)}`;
    const headers = { "content-type": file.type || "application/octet-stream" };
    const response = await client.uploadToMachine(path, { method: "POST", headers, signal: opts.signal }, { file, onProgress: opts.onProgress });
    return response ? json(response, "chat.attachments") : postAttachment(path, file, opts);
  };

  const postAttachment = (path: string, file: File, opts: UploadOptions) =>
    new Promise<UploadedAttachment>((resolve, reject) => {
      if (opts.signal?.aborted) {
        reject(new DOMException("Upload aborted", "AbortError"));
        return;
      }
      const xhr = new XMLHttpRequest();
      const abort = () => xhr.abort();
      opts.signal?.addEventListener("abort", abort, { once: true });
      const unsubscribe = client.subscribeReplacement(abort);
      const cleanup = () => {
        opts.signal?.removeEventListener("abort", abort);
        unsubscribe();
      };
      xhr.open("POST", url(path));
      xhr.setRequestHeader("Content-Type", file.type || "application/octet-stream");
      xhr.upload.onprogress = (event) => {
        const total = event.lengthComputable && event.total > 0 ? event.total : file.size;
        opts.onProgress?.(Math.min(event.loaded, total), total);
      };
      xhr.onload = () => {
        cleanup();
        if (xhr.status >= 200 && xhr.status < 300) {
          json(new Response(xhr.responseText), "chat.attachments")
            .then(resolve, () => reject(new Error(m.chat_attachment_upload_failed({ name: ltr(file.name) }))));
          return;
        }
        let message = "";
        try {
          const parsed: unknown = JSON.parse(xhr.responseText);
          if (isRecord(parsed) && typeof parsed.error === "string") message = parsed.error;
        } catch {
          message = xhr.responseText.trim();
        }
        const ErrorType = xhr.status >= 400 && xhr.status < 500 ? RejectedResponseError : Error;
        reject(new ErrorType(message || `HTTP ${xhr.status}`));
      };
      xhr.onerror = () => {
        cleanup();
        reject(new ConnectionLostError(m.request_connection_lost()));
      };
      xhr.onabort = () => {
        cleanup();
        reject(new DOMException("Upload aborted", "AbortError"));
      };
      xhr.send(file);
    });

  const moveChatToProject = (sessionId: string, body: { name: string; path: string; project?: string; scratch?: boolean }) =>
    call("chats.moveToProject", { id: sessionId }, body).then((r) => r.pending ? r : { ...r, project: toProject(r.project) });

  const listNativeChats = (signal?: AbortSignal) =>
    call("chats.native.list", null, null, signal).then((r): NativeChat[] => r.chats.map(({ title = null, cwd = null, ...chat }) => ({ ...chat, title, cwd })));

  const listSidebarChatSessions = (filter: "active" | "archived" | "all", before: SidebarChatCursor | null, signal?: AbortSignal): Promise<SidebarChatPage> => {
    const query = {
      scope: "sidebar",
      archived: filter === "all" ? null : filter === "archived",
      beforeUpdatedAt: before?.updatedAt ?? null,
      beforeId: before?.id ?? null,
    };
    return call("chats.list", null, query, signal).then((page) => "next" in page ? page : { ...page, next: null });
  };

  const getChatMessages = (sessionId: string, signal?: AbortSignal) =>
    call("chats.messages", { id: sessionId }, null, signal).then((r) => ({
      messages: r.messages.map(toMessage),
      queued: r.queued,
      activeLeafId: r.activeLeafId ?? null,
    }));

  const sendChatMessage = (
    sessionId: string,
    text: string,
    clientTurnId: string,
    opts: TurnOptions = {},
    attachments?: AttachmentRef[],
    annotations?: TextAnnotation[],
    mode?: "steer" | "queue",
  ) => {
    const message = {
      text,
      clientTurnId,
      model: opts.model,
      serviceTier: opts.serviceTier,
      permissionMode: opts.permissionMode,
      planMode: opts.planMode,
      reasoningLevel: opts.reasoningLevel,
      attachments,
      annotations,
      mode,
    };
    const sent = opts.agent
      ? call("chats.takeOver", { id: sessionId }, { agent: opts.agent, ...message })
      : call("chats.send", { id: sessionId }, message);
    return sent.catch((error: unknown) => {
      if (error instanceof RejectedResponseError) throw error;
      throw new UnconfirmedSendError(error instanceof Error ? error.message : String(error), { cause: error });
    });
  };

  /** A positive result confirms admission; absence does not prove rejection. */
  const getChatSubmission = (sessionId: string, clientTurnId: string) =>
    call("chats.submission", { id: sessionId, client_id: clientTurnId }, null, AbortSignal.timeout(15_000))
      .then((r) => r.accepted)
      .catch((error: unknown) => error instanceof RejectedResponseError ? false : undefined);

  const awaitChatSubmission = async (sessionId: string, clientTurnId: string, active: () => boolean) => {
    let delay = 500;
    while (active()) {
      const accepted = await getChatSubmission(sessionId, clientTurnId);
      if (!active()) return undefined;
      if (accepted !== undefined) return accepted;

      await new Promise((resolve) => setTimeout(resolve, delay));
      delay = Math.min(delay * 2, 5_000);
    }
    return undefined;
  };

  const compactChatSession = (sessionId: string) =>
    call("chats.compact", { id: sessionId }, null).then((r) => ({ message: toMessage(r.message) }));

  const runShellCommand = (sessionId: string, command: string) =>
    call("chats.shell", { id: sessionId }, { command }).then((r) => ({ message: toMessage(r.message) }));

  const recoverChatTurn = (
    sessionId: string,
    turnId: string,
    action: "retry" | "continue",
    opts: TurnOptions = {},
  ) =>
    call("chats.recoverTurn", { id: sessionId, turnId }, { action, ...opts }).then((r) => {
      if (!("turn" in r)) throw new Error("Recovering the turn answered without one");
      return r;
    });
  const getSubagentTranscript = (sessionId: string, partId: string, signal?: AbortSignal) =>
    call("chats.subagent", { id: sessionId }, { partId }, signal).then((part) => part && toPart(part));

  return {
    chatAttachmentUrl,
    uploadChatAttachment,
    moveChatToProject,
    listNativeChats,
    listSidebarChatSessions,
    getChatMessages,
    sendChatMessage,
    getChatSubmission,
    awaitChatSubmission,
    compactChatSession,
    runShellCommand,
    recoverChatTurn,
    getSubagentTranscript,
  };
}
