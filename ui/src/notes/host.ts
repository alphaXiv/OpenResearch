import { routePath } from "../api/apiPath";
import type { ChatSession, HarnessId } from "../api/api";
import type { CreateChatSessionReq, ResolvedPaper, StoredAgentSelection } from "../api/api.gen";
import type { Workspace, WorkspaceEvents } from "../hooks/useWorkspace";

export { fmtTokens } from "../api/api";
export { reasoningFor } from "../api/api";
export { reconcileServiceTier } from "../api/api";
export type { ChatMessage } from "../api/api";
export type { ChatPart } from "../api/api";
export type { ChatSession } from "../api/api";
export type { HarnessId } from "../api/api";
export type { AlphaXivPaper } from "../api/api";
export type { Api } from "../api/api";
export type { Run } from "../api/api";
export type { ContextUsage } from "../api/api.gen";
export type { LocalExperiment } from "../api/api.gen";
export { routePath } from "../api/apiPath";
export { escapeMarkdownText } from "../utils/chat/annotationMarkdown";
export { fencedCodeMarkdown } from "../utils/chat/annotationMarkdown";
export { formatMath } from "../utils/chat/annotationMarkdown";
export { headingMarkdown } from "../utils/chat/annotationMarkdown";
export { inlineCodeMarkdown } from "../utils/chat/annotationMarkdown";
export { listItemMarkdown } from "../utils/chat/annotationMarkdown";
export { tableMarkdown } from "../utils/chat/annotationMarkdown";
export { EscapeScope } from "../components/ui/EscapeScope";
export type { OpenFile } from "../components/files/FileReference";
export { FileViewer } from "../components/files/FileViewer";
export { ImageModal } from "../components/files/ImageModal";
export { LitSourceLogo } from "../components/projects/LitSourceLogo";
export { ChatImageScope } from "../components/files/Md";
export { Md } from "../components/files/Md";
export { MediaToolbarSlot } from "../components/files/mediaToolbar";
export { defaultSelection } from "../utils/chat/modelSelection";
export { ModelPicker } from "../components/chat/ModelPicker";
export type { ModelSelection } from "../utils/chat/modelSelection";
export { MenuItem } from "../components/ui";
export { Button } from "../components/ui";
export { DialogContent } from "../components/ui";
export { DialogDescription } from "../components/ui";
export { DialogFooter } from "../components/ui";
export { DialogHeader } from "../components/ui";
export { DialogTitle } from "../components/ui";
export { Spinner } from "../components/ui";
export { Textarea } from "../components/ui";
export { Dialog } from "../components/ui";
export { IconButton } from "../components/ui";
export { IconButtonLink } from "../components/ui";
export { Tooltip } from "../components/ui";
export { ButtonLink } from "../components/ui";
export { openContextMenuFromKeyboard } from "../components/ui/MenuItem";
export { showAlert } from "../utils/showAlert";
export { fmtMoney } from "../components/settings/Usage";
export { fmtPercent } from "../components/settings/Usage";
export { leftTone } from "../components/settings/Usage";
export { lowestWindow } from "../components/settings/Usage";
export { PLAN_GRID } from "../components/settings/Usage";
export { PlanRows } from "../components/settings/Usage";
export { Ring } from "../components/settings/Usage";
export { UsageGauge } from "../components/settings/Usage";
export { usePlanAgent } from "../components/settings/Usage";
export { useUpdateAgent } from "../components/settings/Usage";
export { windowLabel } from "../components/settings/Usage";
export type { DialogContentProps } from "../components/ui/dialogs";
export { downloadUrl } from "../utils/download";
export { FileBufferSession } from "../utils/files/fileSync";
export { fmtClock } from "../utils/i18n";
export { useMachines } from "../hooks/useMachines";
export { m } from "../paraglide/messages.js";
export { getLocale } from "../paraglide/runtime.js";
export { mutCompactChatSession } from "../mutations/chat";
export { mutPatchChatSession } from "../mutations/chat";
export type { TabOpenIntent } from "../utils/tabPreview";
export { activePath } from "../utils/chat/transcriptTree";
export { useWorkspace } from "../hooks/useWorkspace";
export type { Workspace, WorkspaceEvents } from "../hooks/useWorkspace";
export { WorkspaceDomContext } from "../components/ui/WorkspaceDom";
export { taskLocation } from "../utils/workspaceState";
export const preloadPdf = () => import("../components/files/PdfPreview");

const BACKEND_API_PREFIX = routePath("events", null).replace(/events$/, "");

export function isBackendApiPath(url: string): boolean {
  return url.startsWith(BACKEND_API_PREFIX);
}

export function isLocalWorkspaceHost(workspace: Pick<Workspace, "url">): boolean {
  const probe = routePath("events", null);
  return workspace.url(probe) === probe;
}

export type NoteChatEvent =
  | { type: "busy"; sessionId: string; busy: boolean }
  | { type: "session"; session: ChatSession }
  | { type: "reconnected" };

export function subscribeChatEvents(
  events: Pick<WorkspaceEvents, "listen">,
  listener: (event: NoteChatEvent) => void,
): () => void {
  return events.listen({
    "chat.busy": ({ sessionId, busy }) => listener({ type: "busy", sessionId, busy }),
    "chat.session": ({ session }) => listener({ type: "session", session }),
    resync: () => listener({ type: "reconnected" }),
  });
}

export function createChatSession(
  workspace: Pick<Workspace, "call">,
  projectId: string,
  harness?: HarnessId   | null,
  options: Omit<CreateChatSessionReq, "projectId" | "harness"> = {},
): Promise<ChatSession> {
  return workspace.call("chats.create", null, { projectId, harness: harness ?? undefined, ...options }).then((r) => r.session);
}

export function openSideChat(
  workspace: Pick<Workspace, "call">,
  parentSessionId: string,
  agent?: StoredAgentSelection | null,
): Promise<ChatSession> {
  return workspace.call("chats.openSide", { id: parentSessionId }, agent ? { agent } : {}).then((r) => r.session);
}

export function interruptChat(workspace: Pick<Workspace, "call">, sessionId: string) {
  return workspace.call("chats.interrupt", { id: sessionId }, null);
}

export function getChatSession(workspace: Pick<Workspace, "call">, sessionId: string): Promise<ChatSession> {
  return workspace.call("chats.get", { id: sessionId }, null).then((r) => r.session);
}

export function resolvePaper(workspace: Pick<Workspace, "call">, id: string, signal?: AbortSignal): Promise<ResolvedPaper> {
  return workspace.call("papers.resolve", null, { id }, signal).then((r) => r.paper);
}

export function searchPapers(workspace: Pick<Workspace, "call">, q: string, signal?: AbortSignal) {
  return workspace.call("papers.search", null, { q }, signal).then((r) => r.papers);
}
