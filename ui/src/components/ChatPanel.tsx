import type { LogSeek } from "../logWindow";
import { useMachines } from "../machineSelection";
import { downloadFile } from "../download";
import { flushSync } from "react-dom";
import {
  Fragment,
  createContext,
  useContext,
  memo,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type Dispatch,
  type MouseEvent as ReactMouseEvent,
  type SetStateAction,
} from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useWorkspace, WorkspaceContext } from "../workspace";

import { Dialog } from "@base-ui/react/dialog";
import { Menu } from "@base-ui/react/menu";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { EscapeScope } from "./EscapeScope";
import { commandRegion, subscribeCommandRegion } from "../keyboardRegion";
import { ChatSearch } from "./ChatSearch";
import { chatSearchRanges } from "../chatSearch";
import { ComposerProjectPicker, type MachineProjectGroup } from "./ComposerProjectPicker";
import { hasStoredSidebarGrouping, useSidebarGrouping, useWorkingPlace, type SidebarGrouping, type WorkingPlace } from "../sidebarPrefs";
import { LibraryPicker } from "./LibraryPicker";
import { ProjectInfoCard } from "./ProjectInfoCard";
import { PendingProjectMove, projectLabel, showCreateProject } from "./NoProject";
import { mutCreateScratchProject, mutUpdateProject } from "../queries/projects";
import { mutSetChatLitSources, mutClearUsageLimit } from "../queries/settings";
import { sessionNeedsSetup, showRemoteHostDialog } from "./RemoteHostDialog";
import { MachineIcon, useMachineUiState } from "./RemoteIcon";
import { ProjectIconTile, initialsMark } from "./ProjectIcon";
import { AgentIconTile } from "./AgentIcon";
import { CARD_FADE_MS, SessionHoverCard } from "./SessionHoverCard";
import { AgentMessageCard } from "./AgentMessageCard";
import { DelegateCard } from "./DelegateCard";
import { EnvRequestCard } from "./EnvRequestCard";
import { InstructionsProposalCard } from "./InstructionsProposalCard";
import { delegateAncestors, delegateModelLabel, delegateStatus, delegatesOf, type DelegateStatus } from "../delegates";
import { taskLocation } from "../workspaceState";
import { SidebarHostRow } from "./SidebarHostRow";
import { DONE_PREVIEW_HEIGHT, UNNAMED_GROUP, fitSidebarRows, sidebarGroup, sidebarRowHeight, type RailSection, type SidebarMachine, type SidebarRow } from "../sidebarLayout";
import { SidebarProjectFilter } from "./SidebarProjectFilter";
import { useVirtualizer, defaultRangeExtractor, elementScroll, measureElement as measureVirtualElement, type Range as VirtualRange } from "@tanstack/react-virtual";
import { markLiveUpdate } from "../queries/live";
import {
  mutCancelQueuedMessage,
  mutCompactChatSession,
  mutCreateChatSession,
  mutDeleteChatSession,
  mutForkChatTurn,
  mutImportNativeChat,
  mutInterruptChat,
  mutOpenSideChat,
  mutPatchChatSession,
  mutRecoverChatTurn,
  mutRespondChat,
  mutRetryQueuedMessage,
  mutRunShellCommand,
  mutSelectChatBranch,
  mutSetChatConfiguration,
  mutSetChatReportEnabled,
  mutSteerQueuedMessage,
  sortsAfter,
  useSidebarLists,
} from "../queries/chat";
import { useMutate } from "@clo/react-mutation";

import { nativeOptions, sessionAcpHarness } from "../acp";
import { deriveComposerSelection, harnessDisplayName, harnessKey, selectionHarness, withAutoReviewer } from "../modelSelection";
import { useAgentSignIn } from "./HarnessSetupDialog";

import { RemoteConnectionStrip, usable, useRemoteConnection } from "../RemoteRuntime";

import { LOCAL_ERROR_PART_ID, LOCAL_PREFIX, LOCAL_UPLOAD_PREFIX, SHELL_TOOL, optimisticUserMessage } from "../queries/chatState";
import { CancelledError, useQueries, useQuery } from "@tanstack/react-query";
import { useNavigate, useRouter } from "@tanstack/react-router";

import {
  fileMentionContext,
  insertFileMention,
  insertMentionToken,
  matchFileMentions,
  mentionCandidates,
  paperToken,
} from "../fileMentions";
import { m } from "../paraglide/messages.js";
import { matchesKeyboardEvent, useHotkey } from "@tanstack/react-hotkeys";
import { appHotkeys } from "../hotkeys";
import { copyToClipboard } from "../clipboard";
import { readClipboardImage } from "../clipboardImage";
import { autoDir, fmtBytes, fmtClock, ltr } from "../i18n";
import { useLocale } from "../locale";
import {
  ArrowDown,
  ArrowRightLeft,
  ArrowUpRight,
  Bell,
  BookOpen,
  ChartSpline,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CircleX,
  Clock,
  CornerDownLeft,
  Copy,
  Link,
  FileText,
  FlaskConical,
  MessageCircleQuestion,
  FolderPlus,
  Plus,
  SquarePen,
  CircleCheck,
  Gauge,
  Hourglass,
  Undo2,
  HelpCircle,
  Goal,
  LibraryBig,
  Lightbulb,
  LogIn,
  MessageSquareQuote,
  MessagesSquare,
  Minimize2,
  MoreHorizontal,
  NotebookText,
  Paperclip,
  Pencil,
  Play,
  Search,
  SlidersHorizontal,
  Square,
  SquareTerminal,
  TriangleAlert,
  Trash2,
  WifiOff,
  X,
  Server,
  Zap,
} from "lucide-react";

import { BrandMark } from "./Wordmark";
import { chatStatus, chatStatusWorking, type ChatStatus } from "../chatStatus";
import {
  type ChatSessionPatch,
  DEMO_FIGURE_SESSION_ID,
  DEMO_LITERATURE_SESSION_ID,
  DEMO_EXPERIMENT_LABELS,
  DEMO_PROJECT_ID,
  DEMO_RUN_EXPERIMENT_PROMPT,
  DEMO_SEEDED_LEAF_IDS,
  fmtNumber,
  harnessModelLabel,
  reasoningFor,
  fmtDuration,
  timeAgo,
  RejectedResponseError,
  modelLabel,
  type FirstActionSurface,
  type ChatMessage,
  type ChatPart,
  type ChatToolState,
  type ChatSession,
  type SidebarChatCursor,
  type CitedMessage,
  type Harness,
  type HarnessId,
  type Project,
  type RuntimeInfo,
  type Run,
  type NativeChat,
  type SkillInfo,
} from "../api";
import type { ArtifactEntry, AttachmentRef, SearchHit, StarterPrompt, FailureCause, OrxSource, RespondReq } from "../api.gen";
import { getLocale } from "../paraglide/runtime.js";
import { activePath, forkPositions } from "../transcriptTree";
import {
  groupResponseMessages,
  questionsInPlace,
  isParentUpdate,
  parentUpdateText,
  splitResponseParts,
  isUsageLimitPart,
  isModelAccessLimitPart,
  isTurnStatusPart,
  splitResponseTurn,
  partIsVisible,
  questionReplies,
  type QuestionReplies,
  hasPendingInput,
  partsTailToolId,
  streamTailIsText,
  streamTailTool,
  lastResponseText,
  responseText,
  transcriptFileName,
  transcriptMarkdown,
} from "../chatRendering";

import {
  queuedRetryLabel,
  recoveryAction as parseRecoveryAction,
  recoveryTurnOptions,
  retryStatusLabel,
} from "../chatRecovery";
import {
  attachmentToken,
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  PICTURE_FILE,
  VIDEO_FILE,
  AUDIO_FILE,
  PDF_FILE,
  withoutAttachmentTokens,
  citedAttachments,
  composerStashContent,
  mergeFailedComposer,
  EMPTY_COMPOSER_STASH,
  PendingSendCancelled,
  type ComposerAnnotation,
  type ComposerAttachment,
  type ComposerStash,
} from "../composerStash";
import { AttachmentModal } from "./AttachmentModal";
import type { MediaPreviewKind } from "./MediaPreview";
import { mediaUnavailable } from "./MediaUnavailable";
import { LitSourceLogo, parseOrxLit, paperUrl } from "./LitSourceLogo";
import {
  activityInProgress,
  ALPHAXIV_TOOL,
  alphaxivApprovalLabel,
  exactInputStringArray,
  inputString,
  permissionActivityLabel,
  plainActivity,
  toolActivity,
  type ToolActivity,
} from "../worklog/activity";
import { MoreSteps, ToolActivityLabel, type OpenTranscriptFile, type OpenTranscriptTarget } from "../worklog/ActivityLabel";
import { ToolActivityIcon } from "../worklog/glyphs";
import { baseName } from "../worklog/steps";
import { codeSummary, leadActivity, mixedSummary } from "../worklog/summary";
import { FileScopeContext } from "./FileReference";
import { FILE_CARD_CLASS, FileCardContent } from "./FileTypeIcon";
import { FigureReveal, PaperShelf, pluralMessage, ReportCard, RunCard, SourceStrip, type ShelfPaper } from "./ResearchCards";
import { discoveredPapers, linkedPapers, paperKey, type CitedPaper, type PaperMeta } from "../researchActivity";
import { ChatLitSources, useChatLitSources } from "./LitSourcesPicker";
import type { LitSource } from "./LitSourceLogo";
import { ChatImageScope, Md } from "./Md";
import { ImageMenu } from "./ImageMenu";
import { ChatLinksContext, type ChatLinks } from "./ChatLinks";
import { CITED_ID, messageRef } from "../agentMessages";
import { PlanStrip } from "./PlanStrip";
import { useComposerFocus } from "./useComposerFocus";
import { RunBanner } from "./run/RunBanner";
import { BackgroundTaskBanner } from "./BackgroundTaskBanner";
import { StatusReport } from "./StatusReport";
import { LimitBanner } from "./LimitBanner";
import { cardSentence, runModel, sessionLeadRun, sessionRunMark } from "../runMonitor/model";
import { Mark } from "./run/Mark";
import { Sentence } from "./run/Sentence";
import type { ShownRun } from "../runMonitor/types";
import { SettingsHeader, harnessSetupPath, type SettingsTab } from "./SettingsPage";
import { SkillMenu } from "./SkillMenu";
import { MentionMenu, type MentionMatch } from "./MentionMenu";
import { useDebouncedValue } from "./NewProjectForm";
import { MessageWithChips } from "./SkillChips";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "./ComposerEditor";
import { StatusStrip } from "./StatusStrip";
import { SidebarToggle } from "./Header";
import {
  defaultSelection,
  harnessLabel,
  ModelPicker,
  usePopover,
  type ModelSelection,
} from "./ModelPicker";
import { useModelName } from "./pickerAgents";
import { UsageMenu } from "./UsageMenu";
import { renderNote } from "./agentNote";
import {
  canonicalSkillName,
  commandMatchesQuery,
  commandsForHarness,
  effectiveCommandPlanMode,
  insertSlashCommand,
  isComposerCommand,
  parseComposerCommand,
  removeSlashCommand,
  resolveComposerCommand,
  slashCommandContext,
  takesArgument,
  type ComposerCommandName,
  type SlashCommandContext,
} from "../composerCommands";
import { ResumeDialog } from "./ResumeDialog";
import { bashCommand, withoutBashPrefix } from "../bashCommand";
import { loadReadDemoSessions, markDemoSessionRead } from "../demoSessionState";
import { tabOpenGestureHandlers, type TabOpenIntent } from "../tabPreview";
import {
  escapeMarkdownText,
  fencedCodeMarkdown,
  formatMath,
  headingMarkdown,
  isLegacyFingerprintMatch,
  inlineCodeMarkdown,
  listItemMarkdown,
  shouldRecoverLegacyMath,
  tableMarkdown,
} from "./annotationMarkdown";
import { Button, IconButton, LoadingRow, MENU_LABEL, MENU_SEPARATOR, MenuItem, showAlert, Spinner, Tooltip } from "./ui";
import { Boundary } from "./ui/Boundary";
import { QuestionDock, useQuestions } from "./QuestionDock";
import { PaperTitle } from "./PaperTitle";
import type { Swarm, SwarmDetail, SwarmMember, SwarmQuestion } from "../api";
import { AgentShapeMark } from "./swarm/AgentShapeMark";
import { SwarmIcon } from "./swarm/SwarmIcon";
import { SwarmProposalDock, type SwarmLaunchRequest } from "./swarm/SwarmProposalDock";
import { questionsCountLabel } from "./swarm/SwarmDock";
import { asAgentShape, formatRemainingMs, memberToneClasses } from "./swarm/swarmConfig";

const TOOL_LINE_CLASS_NAME = "tool-line flex-1 min-w-0 line-clamp-2 break-words text-base leading-6";
const TOOL_OUTPUT_CLASS_NAME = "tool-output py-1.5 px-2.5 font-mono text-xs text-subtext whitespace-pre-wrap wrap-anywhere max-h-65 overflow-y-auto bg-background border border-border-variant rounded-sm";
const COLD_COMPACT_MIN_TOKENS = 200_000;
const SELECTION_ACTION_GAP_PX = 8;
const CHAT_ANNOTATION_HIGHLIGHT_NAME = "chat-annotations";
const SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME = "side-chat-annotations";

interface SelectionAction {
  text: string;
  range: Range;
  x: number;
  top: number;
}

function elementForNode(node: Node): Element | null {
  return node instanceof Element ? node : node.parentElement;
}

interface DomPoint {
  container: Node;
  offset: number;
}

function pointRange(point: DomPoint): Range {
  const range = document.createRange();
  range.setStart(point.container, point.offset);
  range.collapse(true);
  return range;
}

function pointBefore(left: DomPoint, right: DomPoint): boolean {
  return pointRange(left).compareBoundaryPoints(Range.START_TO_START, pointRange(right)) < 0;
}

function cloneBetween(start: DomPoint, end: DomPoint): DocumentFragment {
  const range = document.createRange();
  range.setStart(start.container, start.offset);
  range.setEnd(end.container, end.offset);
  return range.cloneContents();
}

const INLINE_MARKDOWN_TAGS = new Set(["A", "B", "CODE", "EM", "I", "STRONG"]);

function preservePartialInlineContext(range: Range, container: HTMLElement): void {
  const end = elementForNode(range.endContainer);
  if (Array.from(container.childNodes).every((node) => node.nodeType === Node.TEXT_NODE)) {
    let ancestor = elementForNode(range.startContainer);
    while (ancestor && ancestor.matches(".md *") && ancestor.contains(end)) {
      if (INLINE_MARKDOWN_TAGS.has(ancestor.tagName)) {
        const wrapper = ancestor.cloneNode(false);
        if (wrapper instanceof HTMLElement) {
          wrapper.replaceChildren(...Array.from(container.childNodes));
          container.replaceChildren(wrapper);
        }
      }
      ancestor = ancestor.parentElement;
    }
  }
  const sourcePre = elementForNode(range.startContainer)?.closest("pre");
  if (sourcePre?.contains(end)) {
    const code = sourcePre.querySelector("code")?.cloneNode(false);
    const pre = sourcePre.cloneNode(false);
    if (pre instanceof HTMLElement && code instanceof HTMLElement) {
      code.replaceChildren(...Array.from(container.childNodes));
      pre.replaceChildren(code);
      container.replaceChildren(pre);
    }
  }
}

function pruneAnnotationSelection(container: HTMLElement): void {
  container.querySelectorAll("button").forEach((button) => {
    button.replaceWith(document.createTextNode(button.textContent));
  });
  container
    .querySelectorAll("script, style, iframe, object, embed, input, textarea, select")
    .forEach((element) => element.remove());
  container.querySelectorAll("*").forEach((element) => {
    for (const attribute of Array.from(element.attributes)) {
      if (
        attribute.name.toLowerCase().startsWith("on") ||
        attribute.name === "contenteditable" ||
        attribute.name === "tabindex"
      ) {
        element.removeAttribute(attribute.name);
      }
    }
  });
}

function selectionContent(range: Range, root: HTMLElement): HTMLDivElement {
  const container = document.createElement("div");
  const selectionEnd = { container: range.endContainer, offset: range.endOffset };
  let cursor = { container: range.startContainer, offset: range.startOffset };
  const katexNodes = Array.from(root.querySelectorAll<HTMLElement>(".katex")).filter((katex) =>
    range.intersectsNode(katex),
  );
  for (const katex of katexNodes) {
    const math = katex.closest<HTMLElement>(".katex-display") ?? katex;
    const mathRange = document.createRange();
    mathRange.selectNode(math);
    const mathStart = { container: mathRange.startContainer, offset: mathRange.startOffset };
    const mathEnd = { container: mathRange.endContainer, offset: mathRange.endOffset };
    if (pointBefore(cursor, mathStart)) container.append(cloneBetween(cursor, mathStart));
    container.append(math.cloneNode(true));
    cursor = mathEnd;
    if (!pointBefore(cursor, selectionEnd)) break;
  }
  if (katexNodes.length === 0) {
    container.append(range.cloneContents());
  } else if (pointBefore(cursor, selectionEnd)) {
    container.append(cloneBetween(cursor, selectionEnd));
  }
  preservePartialInlineContext(range, container);
  pruneAnnotationSelection(container);
  return container;
}

function markdownTable(table: HTMLElement): string {
  const rows = Array.from(table.querySelectorAll("tr")).map((row) =>
    Array.from(row.querySelectorAll(":scope > th, :scope > td"))
      .map((cell) => markdownFromSelectionNode(cell).trim().replaceAll("|", "\\|")),
  ).filter((row) => row.length > 0);
  return rows.length > 0
    ? `\n\n${tableMarkdown(rows, Boolean(table.querySelector("tr:first-child th")))}\n\n`
    : "";
}

function markdownList(list: HTMLElement): string {
  const ordered = list.tagName === "OL";
  const startAttribute = list.getAttribute("start");
  const parsedStart = startAttribute === null ? 1 : Number(startAttribute);
  let next = Number.isFinite(parsedStart) ? parsedStart : 1;
  const lines: string[] = [];
  for (const item of Array.from(list.children).filter(
    (child): child is HTMLElement => child instanceof HTMLElement && child.tagName === "LI",
  )) {
    const explicitValue = item.getAttribute("value");
    const parsedValue = explicitValue === null ? next : Number(explicitValue);
    const value = Number.isFinite(parsedValue) ? parsedValue : next;
    next = value + 1;
    const content = Array.from(item.childNodes)
      .map((child) => child instanceof HTMLElement && child.matches("UL, OL")
        ? `\n${markdownList(child).trim()}\n`
        : markdownFromSelectionNode(child))
      .join("")
      .trim();
    lines.push(listItemMarkdown(ordered ? `${value}.` : "-", content));
  }
  return `\n\n${lines.join("\n")}\n\n`;
}

function markdownFromSelectionNode(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return escapeMarkdownText(node.textContent ?? "");
  if (!(node instanceof HTMLElement)) {
    return Array.from(node.childNodes).map(markdownFromSelectionNode).join("");
  }
  if (node.matches(".katex-display")) {
    const tex = node.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    return tex ? formatMath(tex, true) : "";
  }
  if (node.matches(".katex")) {
    const tex = node.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    return tex ? formatMath(tex, false) : "";
  }
  if (node.tagName === "BR") return "\n";
  if (node.tagName === "TABLE") return markdownTable(node);
  if (node.matches("UL, OL")) return markdownList(node);
  if (node.tagName === "CODE" && node.parentElement?.tagName !== "PRE") {
    return inlineCodeMarkdown(node.textContent);
  }
  if (node.tagName === "PRE") return fencedCodeMarkdown(node.textContent);
  const inner = Array.from(node.childNodes).map(markdownFromSelectionNode).join("");
  if (!inner) return "";
  if (node.matches("strong, b")) return `**${inner}**`;
  if (node.matches("em, i")) return `*${inner}*`;
  if (node.tagName === "A") {
    const href = node.getAttribute("href");
    return href ? `[${inner}](${href})` : inner;
  }
  if (node.tagName === "LI") return `${inner.trim()}\n`;
  if (node.matches("TH, TD")) return `${inner.trim()} | `;
  if (node.tagName === "TR") return `${inner.replace(/ \| $/, "")}\n`;
  if (node.tagName === "BLOCKQUOTE") {
    return `\n\n${inner.trim().split("\n").map((line) => `> ${line}`).join("\n")}\n\n`;
  }
  const heading = headingMarkdown(node.tagName, inner);
  if (heading) return `\n\n${heading}\n\n`;
  if (node.matches("P, DIV, UL, OL, TABLE")) {
    return `\n\n${inner.trim()}\n\n`;
  }
  return inner;
}

function semanticSelectionText(content: HTMLElement, fallback: string): string {
  const text = markdownFromSelectionNode(content)
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return text || fallback;
}

function annotationFingerprint(text: string): string {
  return text.normalize("NFKC").replace(/[\s\u200B-\u200D\u2060\uFEFF]/g, "").toLowerCase();
}

function legacyAnnotationMarkdown(text: string, root: HTMLElement): string | undefined {
  if (!shouldRecoverLegacyMath(text)) return undefined;
  const target = annotationFingerprint(text);
  if (target.length < 8) return undefined;
  let best: { markdown: string; delta: number } | undefined;
  for (const katex of root.querySelectorAll<HTMLElement>(".msg-assistant > .md .katex")) {
    const fingerprints = [
      katex.querySelector(".katex-mathml")?.textContent,
      katex.querySelector(".katex-html")?.textContent,
      katex.textContent,
    ]
      .filter((value): value is string => Boolean(value))
      .map(annotationFingerprint);
    const match = fingerprints.find((candidate) => isLegacyFingerprintMatch(candidate, target));
    if (!match) continue;
    const tex = katex.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    if (!tex) continue;
    const display = Boolean(katex.closest(".katex-display"));
    const candidate = {
      markdown: formatMath(tex, display).trim(),
      delta: Math.abs(match.length - target.length),
    };
    if (!best || candidate.delta < best.delta) best = candidate;
  }
  return best?.markdown;
}

const secureClipboard = (): Pick<Clipboard, "read"> | undefined => navigator.clipboard;

function currentTranscriptSelection(root: HTMLElement): SelectionAction | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  const { focusNode } = selection;
  if (!focusNode) return null;
  const commonElement = elementForNode(range.commonAncestorContainer);
  const focusElement = elementForNode(focusNode);
  if (!commonElement || !root.contains(commonElement)) return null;
  if (!focusElement || !root.contains(focusElement)) return null;
  const startElement = elementForNode(range.startContainer);
  const endElement = elementForNode(range.endContainer);
  const startMarkdown = startElement?.closest<HTMLElement>(".md");
  const endMarkdown = endElement?.closest<HTMLElement>(".md");
  const assistant = startMarkdown?.parentElement;
  if (
    !startMarkdown || !endMarkdown || !assistant?.classList.contains("msg-assistant") ||
    endMarkdown.parentElement !== assistant || startMarkdown.dataset.streaming === "true" ||
    endMarkdown.dataset.streaming === "true"
  ) return null;
  const fallbackText = selection
    .toString()
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  if (!fallbackText) return null;
  const content = selectionContent(range, root);

  const selectionRects = Array.from(range.getClientRects()).filter(
    (rect) => rect.width > 0 && rect.height > 0,
  );
  const firstRect = selectionRects[0] ?? range.getBoundingClientRect();
  const firstLineRects = selectionRects.filter(
    (rect) => rect.top < firstRect.bottom && rect.bottom > firstRect.top,
  );
  const lineRects = firstLineRects.length > 0 ? firstLineRects : [firstRect];
  const left = Math.min(...lineRects.map((rect) => rect.left));
  const right = Math.max(...lineRects.map((rect) => rect.right));
  const selectionTop = Math.min(...lineRects.map((rect) => rect.top));
  const selectionBottom = Math.max(...lineRects.map((rect) => rect.bottom));
  const actionHeight = 34;
  const actionHalfWidth = 74;
  const top = selectionTop >= actionHeight + SELECTION_ACTION_GAP_PX
    ? selectionTop - actionHeight - SELECTION_ACTION_GAP_PX
    : selectionBottom + SELECTION_ACTION_GAP_PX;
  return {
    text: semanticSelectionText(content, fallbackText),
    range: range.cloneRange(),
    x: Math.min(window.innerWidth - actionHalfWidth, Math.max(actionHalfWidth, left + (right - left) / 2)),
    top,
  };
}

function useTranscriptSelection(
  rootRef: React.RefObject<HTMLDivElement | null>,
  onAdd: (selection: Pick<SelectionAction, "text" | "range">) => void,
) {
  const [action, setAction] = useState<SelectionAction | null>(null);
  const selectingWithPointer = useRef(false);
  const update = useCallback(() => {
    const root = rootRef.current;
    setAction(root ? currentTranscriptSelection(root) : null);
  }, [rootRef]);

  useEffect(() => {
    let updateFrame: number | null = null;
    const selectionChanged = () => {
      if (!selectingWithPointer.current) update();
    };
    const pointerDown = (event: PointerEvent) => {
      const root = rootRef.current;
      const { target } = event;
      if (
        !event.isPrimary ||
        event.button !== 0 ||
        !root ||
        !(target instanceof Node) ||
        !root.contains(target)
      ) {
        return;
      }
      selectingWithPointer.current = true;
      setAction(null);
    };
    const pointerFinished = (event: PointerEvent) => {
      if (!event.isPrimary || !selectingWithPointer.current) return;
      selectingWithPointer.current = false;
      updateFrame = window.requestAnimationFrame(update);
    };

    document.addEventListener("selectionchange", selectionChanged);
    document.addEventListener("pointerdown", pointerDown, true);
    window.addEventListener("pointerup", pointerFinished, true);
    window.addEventListener("pointercancel", pointerFinished, true);
    return () => {
      document.removeEventListener("selectionchange", selectionChanged);
      document.removeEventListener("pointerdown", pointerDown, true);
      window.removeEventListener("pointerup", pointerFinished, true);
      window.removeEventListener("pointercancel", pointerFinished, true);
      if (updateFrame !== null) window.cancelAnimationFrame(updateFrame);
      selectingWithPointer.current = false;
    };
  }, [update, rootRef]);

  useEffect(() => {
    if (!action) return;
    const dismiss = (event: MouseEvent) => {
      const { target } = event;
      if (target instanceof Element && target.closest(".chat-selection-action")) return;
      setAction(null);
    };
    document.addEventListener("mousedown", dismiss, true);
    window.addEventListener("resize", update);
    return () => {
      document.removeEventListener("mousedown", dismiss, true);
      window.removeEventListener("resize", update);
    };
  }, [action, update]);

  const add = useCallback(() => {
    if (!action) return;
    onAdd({ text: action.text, range: action.range });
    setAction(null);
    window.getSelection()?.removeAllRanges();
  }, [action, onAdd]);
  const dismiss = useCallback(() => setAction(null), []);

  return { action, add, dismiss };
}

function useAnnotationHighlights(annotations: ComposerAnnotation[], name: string) {
  useLayoutEffect(() => {
    if (!("highlights" in CSS) || typeof Highlight === "undefined") return;
    const ranges = annotations.flatMap((annotation) =>
      annotation.range ? [annotation.range] : [],
    );
    if (ranges.length === 0) {
      CSS.highlights.delete(name);
      return;
    }

    const highlight = new Highlight(...ranges);
    CSS.highlights.set(name, highlight);
    return () => {
      if (CSS.highlights.get(name) === highlight) {
        CSS.highlights.delete(name);
      }
    };
  }, [annotations, name]);
}

function AnnotationPreview({ annotation }: { annotation: ComposerAnnotation }) {
  const ref = useRef<HTMLDivElement>(null);
  const [legacyMarkdown, setLegacyMarkdown] = useState<string>();
  useLayoutEffect(() => {
    const root = ref.current?.closest<HTMLElement>(".chat-thread-inner");
    setLegacyMarkdown(root ? legacyAnnotationMarkdown(annotation.text, root) : undefined);
  }, [annotation.id, annotation.text]);
  return <div ref={ref}><Md text={legacyMarkdown ?? annotation.text} /></div>;
}

function AnnotationEntries({
  annotations,
  onRemove,
}: {
  annotations: ComposerAnnotation[];
  onRemove?: (id: string) => void;
}) {
  return annotations.map((annotation, index) => (
    <div
      key={annotation.id}
      className={`annotation-item grid gap-2 py-2 px-1 [&+&]:border-t [&+&]:border-border-variant ${onRemove ? "grid-cols-[24px_minmax(0,_1fr)_28px]" : "grid-cols-[24px_minmax(0,_1fr)]"}`}
    >
      <span className="text-sm text-muted text-end">{index + 1}.</span>
      <div className="min-w-0">
        <div className="text-sm text-muted mb-1">{m.chat_panel_selected_text()}</div>
        <AnnotationPreview annotation={annotation} />
      </div>
      {onRemove && (
        <Tooltip interactive content={m.chat_panel_remove_annotation()}>
          <IconButton
            type="button"
            size="small"
            data-annotation-remove
            aria-label={m.a11y_remove_annotation({ number: fmtNumber(index + 1) })}
            onClick={() => onRemove(annotation.id)}
          >
            <X size={14} />
          </IconButton>
        </Tooltip>
      )}
    </div>
  ));
}

function AnnotationsPopover({
  annotations,
  variant,
  onClear,
  onRemove,
}: {
  annotations: ComposerAnnotation[];
  variant: "composer" | "sent";
  onClear?: () => void;
  onRemove?: (id: string) => void;
}) {
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const popover = usePopover(triggerRef);
  const sent = variant === "sent";
  const closeTimer = useRef<number | null>(null);
  const openSent = () => {
    if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    closeTimer.current = null;
    popover.setOpen(true);
  };
  const closeSent = () => {
    closeTimer.current = window.setTimeout(() => {
      if (!dialogRef.current?.contains(document.activeElement)) popover.setOpen(false);
    }, 160);
  };
  const toggleFromTrigger = () => {
    const opening = sent || !popover.open;
    popover.setOpen(opening);
    if (opening) window.requestAnimationFrame(() => dialogRef.current?.focus());
  };
  const removeAnnotation = (id: string) => {
    onRemove?.(id);
    window.requestAnimationFrame(() => {
      const next = dialogRef.current?.querySelector<HTMLButtonElement>("button[data-annotation-remove]");
      (next ?? dialogRef.current ?? triggerRef.current)?.focus();
    });
  };
  useEffect(
    () => () => {
      if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    },
    [],
  );
  return (
    <div
      className={sent ? "sent-annotations relative flex w-fit" : "composer-annotations relative flex w-fit pt-2 px-3 pb-0"}
      ref={popover.ref}
      onMouseEnter={sent ? openSent : undefined}
      onMouseLeave={sent ? closeSent : undefined}
    >
      <div className={`inline-flex items-center border border-border bg-background overflow-hidden ${sent ? "rounded-full" : "rounded-sm"}`}>
        <button
          ref={triggerRef}
          type="button"
          className={`inline-flex items-center gap-1.5 py-1 text-sm font-medium text-text [&:hover]:bg-surface ${sent ? "px-2.5" : "ps-2 pe-1.5"}`}
          aria-expanded={popover.open}
          aria-haspopup="dialog"
          aria-controls={dialogId}
          onClick={toggleFromTrigger}
        >
          <MessageSquareQuote size={sent ? 13 : 14} className="text-muted" />
          {annotations.length === 1 ? m.chat_one_annotation() : m.chat_annotation_count({ count: fmtNumber(annotations.length) })}
        </button>
        {onClear && (
          <button
            type="button"
            className="inline-flex items-center justify-center self-stretch w-6.5 text-muted border-s border-border [&:hover]:bg-surface [&:hover]:text-text"
            title={m.chat_panel_clear_annotations()}
            aria-label={m.chat_panel_clear_annotations()}
            onClick={onClear}
          >
            <X size={14} />
          </button>
        )}
      </div>
      {popover.open && (
        <div
          id={dialogId}
          ref={dialogRef}
          tabIndex={-1}
          className={`annotation-menu absolute bottom-[calc(100%_+_8px)] z-50 w-[min(440px,_calc(100vw_-_48px))] max-h-80 overflow-y-auto overscroll-contain bg-background border border-border rounded-lg shadow-popover p-2 text-start ${sent ? "end-0 after:absolute after:top-full after:start-0 after:end-0 after:h-2 after:content-['']" : "start-3"}`}
          role="dialog"
          aria-label={m.chat_panel_selected_chat_text()}
        >
          <AnnotationEntries annotations={annotations} onRemove={onRemove ? removeAnnotation : undefined} />
        </div>
      )}
      <EscapeScope enabled={popover.open} onEscape={() => { popover.setOpen(false); triggerRef.current?.focus(); }} />
    </div>
  );
}

function ComposerAnnotations(props: Omit<React.ComponentProps<typeof AnnotationsPopover>, "variant">) {
  return <AnnotationsPopover {...props} variant="composer" />;
}

const PROMPT_COLLAPSED_BODY_CLASS_NAME = [
  "prompt-collapsed-body mt-1.5 ps-3 border-s-2 border-s-border",
  "text-sm text-subtext",
].join(" ");

const PLAN_RESOLVED_CLASS_NAME = [
  "prompt-collapsed plan-resolved text-subtext my-3.5 mx-0",
  "[&_summary]:flex [&_summary]:items-center [&_summary]:gap-2 [&_summary]:w-fit [&_summary]:max-w-full",
  "[&_summary]:py-1 [&_summary]:px-1 [&_summary]:cursor-pointer [&_summary]:rounded-sm",
  "[&_summary]:list-none [&_summary]:select-none [&_summary:hover]:bg-surface",
  "[&_summary::-webkit-details-marker]:hidden",
  "[&_summary_.plan-chevron]:transition-transform [&_summary_.plan-chevron]:duration-120",
  "[&_summary_.plan-chevron]:ease-standard [&[open]_summary_.plan-chevron]:rotate-90",
].join(" ");

const USER_MESSAGE_BUBBLE_CLASS_NAME = "bg-panel rounded-2xl py-2.5 px-4 text-base leading-normal whitespace-pre-wrap wrap-anywhere";

function riseIntoPlace(
  threadRef: React.RefObject<HTMLElement | null>,
  innerRef: React.RefObject<HTMLElement | null>,
  arrived: (started: boolean) => { rising: HTMLElement[]; fading?: Element | null } | null,
  waitMs: number,
) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;

  const userScroll = ["wheel", "touchmove", "pointerdown", "keydown"] as const;
  const giveUpAt = performance.now() + waitMs;
  const raised = new Map<HTMLElement, number>();
  let tail: { rising: HTMLElement[] } | null = null;
  let from = innerRef.current?.getBoundingClientRect().top;
  let listening: HTMLElement | null = null;
  let start: number | null = null;
  let pushed = 0;
  let frame = 0;

  const stop = () => {
    cancelAnimationFrame(frame);
    innerRef.current?.style.removeProperty("transform");
    for (const element of raised.keys()) element.style.removeProperty("transform");
    for (const type of userScroll) listening?.removeEventListener(type, stop);
  };
  const step = (now: number) => {
    const thread = threadRef.current;
    const inner = innerRef.current;
    if (thread && listening !== thread) {
      for (const type of userScroll) listening?.removeEventListener(type, stop);
      for (const type of userScroll) thread.addEventListener(type, stop, { passive: true });
      listening = thread;
    }

    const settled = inner ? inner.getBoundingClientRect().top - pushed : undefined;
    const found = thread && inner ? arrived(start !== null) : null;
    if (start === null) {
      if (!found) {
        from = settled;
        if (now < giveUpAt) frame = requestAnimationFrame(step);
        else stop();
        return;
      }
      start = now;
      found.fading?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 250, delay: 350, easing: "ease", fill: "backwards" });
    }
    if (found) tail = found;
    const risen = tail?.rising ?? [];
    const lead = risen.at(0);
    const others = risen.slice(1);
    if (!thread || !inner || !lead?.isConnected || settled === undefined) { stop(); return; }
    const rising = [lead, ...others.filter((element) => element.isConnected)];

    const progress = Math.min(1, (now - start) / 600);
    const remaining = 2 ** (-10 * progress);
    const leadSettled = lead.getBoundingClientRect().top - pushed - (raised.get(lead) ?? 0);
    const glide = Math.min(300, Math.max(0, (from ?? settled) - settled));
    const rise = Math.min(300, Math.max(glide, thread.getBoundingClientRect().bottom - leadSettled));

    pushed = glide * remaining;
    inner.style.transform = `translateY(${pushed}px)`;
    for (const element of raised.keys()) {
      if (!rising.includes(element)) element.style.removeProperty("transform");
    }
    raised.clear();
    const lift = (rise - glide) * remaining;
    for (const element of rising) {
      raised.set(element, lift);
      element.style.transform = `translateY(${lift}px)`;
    }

    if (progress < 1) frame = requestAnimationFrame(step);
    else stop();
  };

  frame = requestAnimationFrame(step);
}

const PROMPT_ACTIONS_CLASS_NAME = "prompt-actions flex flex-wrap gap-2";

const NO_MESSAGES: ChatMessage[] = [];
const EMPTY_SESSIONS: ChatSession[] = [];
const EMPTY_RUNS: ShownRun[] = [];
const EMPTY_PROJECTS: Project[] = [];
const runsIndexes = new WeakMap<readonly ShownRun[], Map<string, ShownRun[]>>();
function runsBySessionOf(shownRuns: readonly ShownRun[]) {
  let bySession = runsIndexes.get(shownRuns);
  if (bySession) return bySession;
  bySession = new Map<string, ShownRun[]>();
  for (const item of shownRuns) bySession.set(item.sessionId, [...bySession.get(item.sessionId) ?? [], item]);
  runsIndexes.set(shownRuns, bySession);
  return bySession;
}
type DelegateRow = { session: ChatSession; status: DelegateStatus };
const EMPTY_DELEGATES: DelegateRow[] = [];
const EMPTY_RECOVERY_OVERRIDES = {};

type OpenSubagent = (
  spawnPartId: string,
  label: string | undefined,
  intent: TabOpenIntent,
) => void;

function cleanToolError(value: string): string {
  return value
    .replace(/^Exit code \d+\s*/i, "")
    .split("\n")
    .filter((line) => !/^\s*\[orx-(?:run|experiment):[^\]]+\]\s*$/.test(line))
    .join("\n")
    .trim();
}

function AlphaXivApproval({ tool, input }: { tool: string; input: Record<string, unknown> }) {
  const { useAlphaXivFolders } = useMachines().owner.queries;
  const { resolvePaperQuery } = useWorkspace().queries;
  const folders = useAlphaXivFolders().data;
  const papers = tool === "save_papers_to_folder" ? exactInputStringArray(input, "paper_ids_or_urls") ?? [] : [];
  const resolved = useQueries({ queries: papers.map((paper) => resolvePaperQuery(paper)) });

  return (
    <>
      <div className="prompt-sub text-base font-normal leading-normal text-text wrap-anywhere" dir="auto">
        {alphaxivApprovalLabel(tool, input, folders)}
      </div>
      {papers.length > 0 && (
        <ul className="m-0 max-h-40 list-none overflow-auto rounded-md border border-border-variant bg-surface px-3 py-1.5">
          {papers.map((paper, index) => {
            const title = resolved[index]?.data?.title?.trim();
            return (
              <li key={paper} className="flex h-6 items-center gap-2 text-sm text-text">
                <LitSourceLogo source="alphaxiv" size={14} className="shrink-0" />
                <span className="flex min-w-0 items-center">
                  <span className="min-w-0 truncate" dir="auto" title={title}>
                    <a className="tool-target" href={paperUrl("alphaxiv", paper)} target="_blank" rel="noopener noreferrer">{title || ltr(paper)}</a>
                  </span>
                  <ArrowUpRight className="ms-1 shrink-0 opacity-50" size={14} aria-hidden="true" />
                </span>
                {title && <span className="shrink-0 text-xs text-subtext">{ltr(paper)}</span>}
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}

function emptyToolInput(input: unknown): boolean {
  if (input == null) return true;
  return typeof input === "object" && !Array.isArray(input) && Object.keys(input).length === 0;
}

const TOOL_LABEL_DWELL_MS = 250;

function useDwelledActivity(activity: ToolActivity | null, provisional: boolean): ToolActivity | null {
  const [shown, setShown] = useState<ToolActivity | null>(activity);
  const shownAt = useRef(Date.now());
  const latest = useRef(activity);
  useEffect(() => {
    latest.current = activity;
    if (activity?.label === shown?.label) return;
    if (provisional && activity != null && shown != null) return;
    if (activity == null || shown == null) {
      shownAt.current = Date.now();
      setShown(activity);
      return;
    }
    const remaining = TOOL_LABEL_DWELL_MS - (Date.now() - shownAt.current);
    if (remaining <= 0) {
      shownAt.current = Date.now();
      setShown(activity);
      return;
    }
    const timeout = window.setTimeout(() => {
      shownAt.current = Date.now();
      setShown(latest.current);
    }, remaining);
    return () => window.clearTimeout(timeout);
  }, [activity, shown, provisional]);
  return activity != null && activity.label === shown?.label ? activity : shown;
}

const TOOL_TAIL_SHIMMER_DELAY_MS = 160;
function useDelayedToolShimmer(active: boolean): boolean {
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    if (!active) {
      setVisible(false);
      return;
    }
    const timeout = window.setTimeout(
      () => setVisible(true),
      TOOL_TAIL_SHIMMER_DELAY_MS,
    );
    return () => window.clearTimeout(timeout);
  }, [active]);

  return active && visible;
}

interface SquashedToolPart {
  part: ChatPart;
  activity: ToolActivity;
  count: number;
}

function squashableToolPartKey(part: ChatPart, activity: ToolActivity): string | null {
  if (isSubagentPart(part) || part.state?.status !== "completed") return null;
  return JSON.stringify([
    activity.kind,
    activity.label,
    activity.files ?? null,
    activity.more ?? null,
    activity.command ?? null,
    activity.litCall?.kind === "paper" ? activity.litCall.id ?? null : null,
    activity.runIds ?? null,
    activity.experimentIds ?? null,
    activity.spawnedSessionIds ?? null,
    activity.queries ?? null,
  ]);
}

function squashToolParts(parts: ChatPart[]): SquashedToolPart[] {
  const squashed: SquashedToolPart[] = [];
  let previousKey: string | null = null;
  for (const part of parts) {
    const activity = toolActivity(part);
    const key = squashableToolPartKey(part, activity);
    const previous = squashed.at(-1);
    if (key && previous && previousKey === key) {
      previous.count++;
    } else {
      squashed.push({ part, activity, count: 1 });
    }
    previousKey = key;
  }
  return squashed;
}

type FailureInput = NonNullable<ChatToolState["input"]>;

export interface FailureActions {
  agent: (input: FailureInput) => Harness | undefined;
  fix: (cause: FailureCause, input: FailureInput) => (() => void) | undefined;
}

const FAILURE_LABEL: Record<FailureCause, (agent?: string) => string> = {
  sign_in: (agent) => agent ? m.chat_failure_signed_out({ name: autoDir(agent) }) : m.onboarding_not_signed_in(),
  usage_limit: () => m.chat_session_limit_reached(),
  credits: () => m.chat_failure_credits(),
  model_unavailable: () => m.chat_model_unavailable(),
  context_full: () => m.chat_failure_context_full(),
  overloaded: () => m.chat_failure_overloaded(),
  network: () => m.chat_panel_temporary_api_error(),
};

const FIX_LABEL: Partial<Record<FailureCause, () => string>> = {
  sign_in: () => m.harness_setup_login(),
  model_unavailable: () => m.model_picker_choose_model(),
  usage_limit: () => m.model_picker_choose_model(),
  context_full: () => m.usage_compact(),
};

function isSignInFailure(part: ChatPart) {
  return part.state?.input?.cause === "sign_in";
}

function TurnStatusRow({
  part,
  busy,
  recovering,
  onRecover,
  failure,
  usageLimited = false,
  temporaryApiError = false,
}: {
  part: ChatPart;
  usageLimited?: boolean;
  temporaryApiError?: boolean;
  busy: boolean;
  recovering: boolean;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
}) {
  const input = part.state?.input;
  const nextRetryAt = input?.nextRetryAt ?? null;
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (typeof nextRetryAt !== "number") return;
    setNow(Date.now());
    if (nextRetryAt <= Date.now()) return;
    const timer = window.setInterval(() => {
      const current = Date.now();
      setNow(current);
      if (current >= nextRetryAt) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [nextRetryAt]);
  if (part.id === "turn-retry") {
    const label = retryStatusLabel(input ?? {}, now);
    return (
      <div className="turn-retry-row mt-4 flex items-center gap-2 py-1 px-1 text-sm text-subtext">
        <Spinner />
        <span>{label}</span>
      </div>
    );
  }
  const action = parseRecoveryAction(input?.recoveryAction);
  const turnId = input?.turnId;
  const reportedCause = input?.cause;
  const cause = isSignInFailure(part) ? "sign_in"
    : reportedCause && Object.hasOwn(FAILURE_LABEL, reportedCause) ? reportedCause
    : isModelAccessLimitPart(part) ? "model_unavailable" : usageLimited ? "usage_limit" : temporaryApiError ? "network" : undefined;
  const agent = input && failure?.agent(input);
  const errorMessage = cleanToolError(part.state?.error || "");
  const errorHeadline = errorMessage.split("\n", 1)[0].trim();
  const modelError = input?.errorKind === "claude_model_limit" || input?.errorKind === "claude_model_credits";
  const label = modelError && errorHeadline ? errorHeadline
    : cause ? FAILURE_LABEL[cause](agent && (agent.profile?.name ?? harnessDisplayName(agent)))
    : errorHeadline || m.chat_turn_incomplete();
  const Icon = cause === "network" ? WifiOff : cause === "overloaded" ? Hourglass : cause === "sign_in" ? LogIn : cause === "usage_limit" ? Gauge : TriangleAlert;
  const quiet = cause === "network" || cause === "overloaded";
  const fixLabel = cause && FIX_LABEL[cause];
  const fix = fixLabel && input && failure?.fix(cause, input);
  const waitsForSignIn = cause === "sign_in" && agent?.authState === "needsLogin";
  const recover = onRecover && turnId && (action === "retry" || action === "continue") && !waitsForSignIn
    ? action
    : undefined;
  return (
    <div className="turn-failure mt-4 text-base text-subtext">
      <div className="flex items-center justify-between gap-3">
        <p className="m-0 flex items-center gap-2">
          <Icon size={18} className={quiet ? "shrink-0 text-subtext" : "shrink-0 text-accent-red"} aria-hidden="true" />
          <span>{label}</span>
        </p>
        {cause === "sign_in" && fix && (
          <Button type="button" size="small" variant="primary" className="shrink-0" disabled={busy || recovering} onClick={fix} aria-haspopup="dialog">
            {m.harness_setup_login()}
          </Button>
        )}
      </div>
      {((fix && cause !== "sign_in") || recover) && (
        <div className="mt-2 flex flex-wrap items-center gap-2">
          {fix && cause !== "sign_in" && (
            <Button type="button" size="small" variant="primary" disabled={busy || recovering} onClick={fix}>
              {fixLabel()}
            </Button>
          )}
          {recover && turnId && (
            <Button type="button" size="small" disabled={busy || recovering} onClick={() => onRecover?.(turnId, recover)}>
              {recovering ? m.chat_starting() : cause === "usage_limit" ? m.chat_try_again() : recover === "retry" ? m.app_retry() : m.chat_continue()}
            </Button>
          )}
        </div>
      )}
      {errorMessage && errorMessage !== label && (
        <Disclosure id={`${part.id}:${turnId ?? ""}`} className="group/limit mt-2">
          <summary className="flex w-fit max-w-full items-center gap-1.5 cursor-pointer list-none rounded-sm text-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
            <ChevronRight size={14} className="shrink-0 text-text transition-transform duration-120 ease-standard group-open/limit:rotate-90 motion-reduce:transition-none" aria-hidden="true" />
            <span>{m.onboarding_error_details()}</span>
          </summary>
          <pre className="mt-2 rounded-md bg-surface p-2 text-sm font-mono whitespace-pre-wrap wrap-anywhere">
            {errorMessage}
          </pre>
        </Disclosure>
      )}
    </div>
  );
}

function PlainToolRun({ parts }: { parts: ChatPart[] }) {
  return parts.map((part) => {
    const activity = plainActivity(part);
    const label = part.state?.status === "running" ? activity.progressLabel ?? activity.label : activity.label;
    return (
      <div key={part.id} data-part-id={part.id} className="tool-row flex items-start gap-2 min-w-0 py-1 px-1">
        <ToolActivityIcon activity={activity} className="text-muted" />
        <span className={`${TOOL_LINE_CLASS_NAME} text-subtext`} title={activity.command}>{label}</span>
      </div>
    );
  });
}

function ToolRow({
  part,
  expansionState,
  revealNonce,
  revealPartId,
  activity,
  repeatCount = 1,
  quiet = false,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
}: {
  part: ChatPart;
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  revealPartId?: string;
  activity: ToolActivity;
  repeatCount?: number;
  quiet?: boolean;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const { state } = part;
  const failed = state?.status === "error";
  const errorMessage = cleanToolError(state?.error || state?.output || "");
  const hasDetail = failed && Boolean(errorMessage);
  const key = `error:${part.id}`;
  const [detailOpen, setDetailOpen] = useState(() => expansionState?.get(key) ?? false);
  useLayoutEffect(() => {
    if (revealNonce === undefined || !hasDetail || part.id !== revealPartId) return;
    expansionState?.set(key, true);
    setDetailOpen(true);
  }, [revealNonce, revealPartId, hasDetail, expansionState, key, part.id]);
  const detailId = elementId(`tool-error-${part.id.replace(/[^A-Za-z0-9_-]/g, "-")}`);
  if (part.id === LOCAL_ERROR_PART_ID) {
    return (
      <div className="local-error mt-4 flex items-start gap-2 text-base text-subtext">
        <TriangleAlert size={18} className="mt-0.5 shrink-0 text-accent-red" aria-hidden="true" />
        <span className="wrap-anywhere">{errorMessage}</span>
      </div>
    );
  }
  if (part.tool === "error") {
    return <TurnStatusRow part={part} busy={false} recovering={false} usageLimited={isUsageLimitPart(part)} />;
  }
  const line = (
    <>
      {failed && <span className="sr-only">{m.chat_panel_failed()} </span>}
      {failed ? (
        <span className="flex h-6 shrink-0 items-center text-accent-red">
          <CircleX size={16} strokeWidth={1.5} className="tool-kind-icon" aria-hidden="true" />
        </span>
      ) : (
        <ToolActivityIcon activity={activity} className="text-muted" />
      )}
      <span className={`${TOOL_LINE_CLASS_NAME} ${failed ? "text-accent-red group-hover/detail:text-text" : quiet ? "text-muted" : "text-subtext"}`} title={activity.command}>
        <ToolActivityLabel
          activity={activity}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          onOpenSpawnedSession={onOpenSpawnedSession}
          runExperimentName={runExperimentName}
          onOpenExperiment={onOpenExperiment}
          experimentName={experimentName}
        />
        {repeatCount > 1 && (
          <span className="tool-repeat-count ms-1 text-muted font-normal" title={m.a11y_identical_calls({ count: fmtNumber(repeatCount) })}>
            ×{repeatCount}
          </span>
        )}
      </span>
    </>
  );

  if (!hasDetail) {
    return <div data-part-id={part.id} className="tool-row flex items-start gap-2 min-w-0 py-1 px-1">{line}</div>;
  }

  return (
    <div data-part-id={part.id} className="tool-row tool-row-error flex flex-col min-w-0">
      <div
        className="group/detail flex items-start gap-2 w-fit max-w-full py-1 px-1 min-w-0 rounded-sm cursor-pointer hover:bg-surface"
        onClick={toggleUnlessControl(() => { expansionState?.set(key, !detailOpen); setDetailOpen(!detailOpen); })}
      >
        {line}
        <button
          type="button"
          data-row-toggle
          className="tool-row-detail-toggle inline-flex h-6 shrink-0 items-center justify-center p-0.5 rounded-sm cursor-pointer"
          aria-expanded={detailOpen}
          aria-controls={detailId}
          aria-label={detailOpen ? m.a11y_hide_error_details({ activity: activity.label }) : m.a11y_show_error_details({ activity: activity.label })}
        >
          <ChevronRight size={16} className={`text-accent-red transition-transform duration-120 ease-standard ${detailOpen ? "rotate-90" : ""}`} />
        </button>
      </div>
      {detailOpen && (
        <div className="tool-detail mt-1 me-0 mb-1 ms-6" id={detailId}>
          <div className={TOOL_OUTPUT_CLASS_NAME}>
            {errorMessage.slice(0, 20000)}
          </div>
        </div>
      )}
    </div>
  );
}

function toggleUnlessControl(toggle: () => void) {
  return (event: React.MouseEvent<HTMLElement>) => {
    const control = (event.target as Element).closest("a, button, [role='button']");
    if (control && !control.hasAttribute("data-row-toggle")) return;
    toggle();
  };
}

function ToolGroup({
  parts,
  expansionState,
  revealNonce,
  revealPartId,
  pendingTail,
  streaming = false,
  summary,
  summaryMore,
  quiet = false,
  onOpenSubagent,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
}: {
  parts: ChatPart[];
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  revealPartId?: string;
  pendingTail?: boolean;
  streaming?: boolean;
  summary?: string;
  summaryMore?: string[];
  quiet?: boolean;
  onOpenSubagent?: OpenSubagent;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
}) {
  const key = `tool:${parts[0].id}`;
  const [open, setOpen] = useState(() => expansionState?.get(key) ?? false);
  const [hasOpened, setHasOpened] = useState(open);
  const holdsRevealedPart = revealPartId !== undefined && findPartById(parts, revealPartId) !== null;
  useLayoutEffect(() => {
    if (revealNonce === undefined || !holdsRevealedPart) return;
    expansionState?.set(key, true);
    setOpen(true);
    setHasOpened(true);
  }, [revealNonce, holdsRevealedPart, expansionState, key]);
  const toggle = () => {
    setHasOpened(true);
    expansionState?.set(key, !open);
    setOpen(!open);
  };
  const displayParts = squashToolParts(parts);
  const activities = displayParts.map(({ activity }) => activity);
  const tail = pendingTail ? displayParts.at(-1) : streaming
    ? [...displayParts].reverse().find(({ part }) => isSubagentPart(part) && part.state?.status === "running")
    : undefined;
  const tailPart = tail?.part;
  const tailActivity = tail?.activity;
  const rawPending = tailPart?.state?.status !== "error"
    ? (tailActivity && activityInProgress(tailActivity)) ?? null
    : null;
  const tailUnclassified = !!tailPart && tailPart.state?.status === "running" &&
    !rawPending?.progressLabel &&
    (emptyToolInput(tailPart.state.input) || (rawPending?.kind === "command" && !inputString(tailPart.state.input ?? {}, "command", "cmd")));
  const pendingActivity = useDwelledActivity(rawPending, tailUnclassified);
  const shimmering = useDelayedToolShimmer(pendingActivity != null);
  const iconActivity = pendingActivity ?? leadActivity(activities) ?? { kind: "command", label: m.chat_panel_used_tools() };
  const summaryLabel = pendingActivity
    ? pendingActivity.label
    : summary ?? m.chat_panel_used_tools();
  if (parts.length === 1) {
    if (isSubagentPart(parts[0])) {
      return (
        <div className="tool-group my-3.5 mx-0">
          <SubagentBlock
            part={parts[0]}
            pendingTail={pendingTail || (streaming && parts[0].state?.status === "running")}
            onOpenSubagent={onOpenSubagent}
          />
        </div>
      );
    }
    if (pendingActivity) {
      return (
        <div className="tool-group my-3.5 mx-0">
          <div className="tool-row flex items-start gap-2 min-w-0 py-1 px-1 text-base leading-6 text-subtext">
            <ToolActivityIcon activity={pendingActivity} className={shimmering ? "tool-running-shimmer-icon" : "text-muted"} />
            <span
              className={`${shimmering ? "tool-running-shimmer" : ""} min-w-0 line-clamp-2 break-words`}
              title={pendingActivity.command ?? summaryLabel}
            >
              <ToolActivityLabel
                activity={pendingActivity}
                onOpenFile={onOpenFile}
                onOpenRun={onOpenRun}
                onOpenSpawnedSession={onOpenSpawnedSession}
                runExperimentName={runExperimentName}
                onOpenExperiment={onOpenExperiment}
                experimentName={experimentName}
              />
            </span>
          </div>
        </div>
      );
    }
    return (
      <div className="tool-group my-3.5 mx-0">
        <ToolRow
          part={parts[0]}
          activity={displayParts[0].activity}
          quiet={quiet}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          onOpenSpawnedSession={onOpenSpawnedSession}
          runExperimentName={runExperimentName}
          onOpenExperiment={onOpenExperiment}
          experimentName={experimentName}
        />
      </div>
    );
  }

  return (
    <div className="tool-group my-3.5 mx-0">
      <div
        className={`tool-group-summary flex items-start gap-2 w-fit max-w-full py-1 px-1 text-base leading-6 text-start cursor-pointer ${quiet && !pendingActivity ? "text-muted" : "text-subtext"}`}
        onClick={toggleUnlessControl(toggle)}
      >
        <ToolActivityIcon activity={iconActivity} className={shimmering ? "tool-running-shimmer-icon" : "text-muted"} />
        {pendingActivity ? (
          <span
            className={`tool-group-label min-w-0 line-clamp-2 break-words ${shimmering ? "tool-running-shimmer" : ""}`}
            title={pendingActivity.command ?? summaryLabel}
          >
            <ToolActivityLabel
              activity={pendingActivity}
              onOpenFile={onOpenFile}
              onOpenRun={onOpenRun}
              onOpenSpawnedSession={onOpenSpawnedSession}
              runExperimentName={runExperimentName}
              onOpenExperiment={onOpenExperiment}
              experimentName={experimentName}
            />
          </span>
        ) : (
          <button
            type="button"
            className="tool-group-label min-w-0 whitespace-normal break-words cursor-pointer text-start"
            data-row-toggle
            aria-expanded={open}
          >
            {summaryLabel}
          </button>
        )}
        {!pendingActivity && summaryMore?.length ? <MoreSteps steps={summaryMore} className="h-6 items-center" /> : null}
        <button
          type="button"
          className="tool-group-chevron-button inline-flex h-6 shrink-0 items-center justify-center p-px cursor-pointer rounded-sm"
          data-row-toggle
          aria-expanded={open}
          aria-label={open ? m.chat_collapse_tool_activity() : m.chat_expand_tool_activity()}
        >
          <ChevronRight size={16} className={`tool-chevron text-muted transition-[transform,color] duration-120 ease-standard [&.open]:rotate-90 ${open ? "open" : ""}`} />
        </button>
      </div>
      <div
        className={`tool-group-disclosure ${open ? "open" : ""}`}
        aria-hidden={!open}
        inert={!open}
      >
        <div className="tool-group-disclosure-inner">
          <div className="tool-group-rows flex flex-col gap-px mt-0.5 me-0 mb-1 ms-6">
            {hasOpened && displayParts.map(({ part, count, activity }) => isSubagentPart(part) ? (
              <SubagentBlock
                key={part.id}
                part={part}
                pendingTail={(streaming && part.state?.status === "running") || (pendingTail && part.id === tailPart?.id)}
                onOpenSubagent={onOpenSubagent}
              />
            ) : (
              <ToolRow
                key={part.id}
                part={part}
                expansionState={expansionState}
                revealNonce={revealNonce}
                revealPartId={revealPartId}
                repeatCount={count}
                activity={activity}
                quiet={quiet}
                onOpenFile={onOpenFile}
                onOpenRun={onOpenRun}
                onOpenSpawnedSession={onOpenSpawnedSession}
                runExperimentName={runExperimentName}
                onOpenExperiment={onOpenExperiment}
                experimentName={experimentName}
              />
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

type ToolFacet = "literature" | "runs" | "experiments" | "guides" | "reports" | "code" | "other";

function toolFacet(part: ChatPart, activity: ToolActivity): ToolFacet {
  if (isSubagentPart(part) || activity.aside) return "other";
  if (activity.litCall) return "literature";
  switch (activity.kind) {
    case "run":
    case "log":
      return "runs";
    case "project":
      return "experiments";
    case "skill":
      return "guides";
    case "edit":
      return reportPaths(activity).length > 0 ? "reports" : "code";
    case "read":
    case "search":
    case "command":
      return "code";
    default:
      return "other";
  }
}

function reportPaths(activity: ToolActivity): string[] {
  if (activity.kind !== "edit") return [];
  return (activity.files ?? []).flatMap((file) => /(?:^|[\\/])artifacts[\\/].+\.md$/i.test(file.path) ? [file.path] : []);
}

function shelvedPapers(part: ChatPart, activity: ToolActivity): ShelfPaper[] {
  const lit = activity.litCall;
  if (lit?.kind !== "paper" || part.state?.status !== "completed") return [];
  const ids = activity.paperIds ?? (lit.id ? [lit.id] : []);
  return ids.map((id) => ({
    source: ids.length === 1 ? lit.source : parseOrxLit(["orx", "paper", id])?.source ?? lit.source,
    id,
    output: ids.length === 1 ? part.state?.output : undefined,
  }));
}

function literatureSearches(activity: ToolActivity): number {
  return activity.litCall && activity.kind === "search" ? Math.max(1, activity.queries?.length ?? 0) : 0;
}

function knownRunIds(activity: ToolActivity, runExperimentName?: (runId: string) => string): string[] {
  if (activity.kind !== "run" && activity.kind !== "log") return [];
  return (activity.runIds ?? []).filter((runId) => !runExperimentName || Boolean(runExperimentName(runId)));
}

function reportTitle(parts: ChatPart[], path: string): { title: string; lines: number | null } {
  for (const part of [...parts].reverse()) {
    const input = part.state?.input ?? {};
    const content = typeof input.content === "string" ? input.content : null;
    if (!content || !toolActivity(part).files?.some((file) => file.path === path)) continue;
    const heading = /^#\s+(.+)$/m.exec(content)?.[1]?.trim();
    return { title: heading || baseName(path), lines: content.replace(/\n$/, "").split("\n").length };
  }
  return { title: baseName(path), lines: null };
}

type ToolGroupProps = React.ComponentProps<typeof ToolGroup>;

function ResearchToolRun({ parts, pendingTail, discovered, ...props }: ToolGroupProps & {
  discovered: () => Map<string, PaperMeta>;
}) {
  const pendingId = pendingTail ? parts.at(-1)?.id : undefined;
  const facets = new Map<ToolFacet, ChatPart[]>();
  for (const part of parts) {
    const facet = toolFacet(part, toolActivity(part));
    facets.set(facet, [...(facets.get(facet) ?? []), part]);
  }
  const ordered = [...facets].sort(([, a], [, b]) =>
    Number(a.some((part) => part.id === pendingId)) - Number(b.some((part) => part.id === pendingId)));
  const group = (groupParts: ChatPart[], extra: Partial<ToolGroupProps> = {}) => (
    <ToolGroup
      key={`tg-${groupParts[0].id}`}
      {...props}
      {...extra}
      parts={groupParts}
      pendingTail={groupParts.some((part) => part.id === pendingId)}
    />
  );

  return ordered.map(([facet, facetParts]) => {
    const activities = facetParts.map(toolActivity);
    switch (facet) {
      case "literature": {
        const shelf = new Map<string, ShelfPaper>();
        const rows: ChatPart[] = [];
        for (const part of facetParts) {
          const papers = shelvedPapers(part, toolActivity(part));
          for (const paper of papers) {
            const key = `${paper.source}:${paper.id}`;
            const shelved = shelf.get(key) ?? { ...paper, partIds: [] };
            shelved.partIds?.push(part.id);
            shelf.set(key, shelved);
          }
          if (papers.length === 0) rows.push(part);
        }
        const searches = rows.reduce((total, part) => total + literatureSearches(toolActivity(part)), 0);
        const summary = searches > 0
          ? pluralMessage(searches, m.activity_surveyed_literature_one, m.activity_surveyed_literature_other)({ count: fmtNumber(searches) })
          : m.activity_checked_literature();
        return (
          <Fragment key={`literature-${facetParts[0].id}`}>
            {rows.length > 0 && group(rows, { summary })}
            {shelf.size > 0 && <PaperShelf papers={[...shelf.values()]} discovered={discovered()} />}
          </Fragment>
        );
      }
      case "runs": {
        const cards = new Map<string, ChatPart[]>();
        const rows: ChatPart[] = [];
        for (const part of facetParts) {
          const runIds = part.state?.status === "error" || toolActivity(part).more ? [] : knownRunIds(toolActivity(part), props.runExperimentName);
          for (const runId of runIds) cards.set(runId, [...(cards.get(runId) ?? []), part]);
          if (runIds.length === 0) rows.push(part);
        }
        return (
          <Fragment key={`runs-${facetParts[0].id}`}>
            {rows.length > 0 && group(rows, {
              quiet: true,
              summary: rows.every((part) => toolActivity(part).kind === "log") ? m.activity_reviewed_run_logs() : m.activity_checked_experiments(),
            })}
            {[...cards].map(([runId, runParts]) => {
              const part = runParts.at(-1)!;
              const pending = part.id === pendingId && part.state?.status === "running";
              const activity = pending ? activityInProgress(toolActivity(part)) : toolActivity(part);
              const name = props.runExperimentName?.(runId) || m.tree_experiment();
              return (
                <RunCard
                  key={runId}
                  runId={runId}
                  label={activity.runLabel?.(autoDir(name)) ?? activity.label}
                  pending={pending}
                  partIds={runParts.map((runPart) => runPart.id)}
                  onOpenRun={props.onOpenRun}
                />
              );
            })}
          </Fragment>
        );
      }
      case "experiments":
        return group(facetParts, { quiet: true, summary: m.activity_checked_experiments() });
      case "guides": {
        const count = fmtNumber(facetParts.length);
        const summary = activities.every((activity) => activity.guide)
          ? pluralMessage(facetParts.length, m.activity_loaded_research_guides_one, m.activity_loaded_research_guides_other)({ count })
          : pluralMessage(facetParts.length, m.activity_loaded_skills_one, m.activity_loaded_skills_other)({ count });
        return group(facetParts, { quiet: true, summary });
      }
      case "reports": {
        const reports = new Set<string>();
        const rows: ChatPart[] = [];
        for (const part of facetParts) {
          const activity = toolActivity(part);
          const paths = reportPaths(activity);
          const completed = part.state?.status === "completed";
          if (completed) for (const path of paths) reports.add(path);
          if (!completed || paths.length < (activity.files?.length ?? 0) || activity.more) rows.push(part);
        }
        return (
          <Fragment key={`reports-${facetParts[0].id}`}>
            {rows.length > 0 && group(rows)}
            {[...reports].map((path) => (
              <ReportCard
                key={path}
                path={path}
                {...reportTitle(facetParts, path)}
                partIds={facetParts.filter((part) => toolActivity(part).files?.some((file) => file.path === path)).map((part) => part.id)}
                onOpen={props.onOpenFile && ((target, intent) => props.onOpenFile?.(target, undefined, undefined, undefined, intent))}
              />
            ))}
          </Fragment>
        );
      }
      case "code":
        return group(facetParts, { quiet: true, summary: codeSummary(activities) });
      case "other":
        return group(facetParts, mixedSummary(activities));
    }
  });
}

function PromptCard({
  part,
  questionText = part.prompt?.question,
  answerInTranscript = false,
  onRespond,
  onOpenFile,
  onOpenPlan,
}: {
  part: ChatPart;
  questionText?: string;
  answerInTranscript?: boolean;
  onRespond?: (answer: RespondReq) => Promise<boolean>;
  onOpenFile?: OpenTranscriptFile;
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const p = part.prompt;
  const [submitting, setSubmitting] = useState(false);
  const allowRef = useRef<HTMLButtonElement>(null);
  if (!p) return null;
  const done = !onRespond || submitting;

  const respond = async (answer: Omit<RespondReq, "promptId">) => {
    if (!onRespond || submitting) return false;
    setSubmitting(true);
    try {
      return await onRespond({ promptId: part.id, ...answer });
    } finally {
      setSubmitting(false);
    }
  };

  if (p.kind === "env") return <EnvRequestCard part={part} done={done} respond={respond} />;
  if (p.kind === "instructions") return <InstructionsProposalCard part={part} done={done} respond={respond} />;
  if (p.kind === "swarm_setup") {
    if (!p.resolved) return null;
    return (
      <div className="flex items-center gap-2 py-1 text-sm text-subtext">
        <SwarmIcon size={15} className="shrink-0 text-accent-teal" />
        {p.approved ? m.swarm_proposal_started() : m.swarm_proposal_dismissed()}
      </div>
    );
  }

  if (p.resolved) {
    if (p.kind === "permission") return null;
    if (p.kind === "plan") {
      const outcome = p.approved === true
        ? { label: m.chat_panel_plan_approved(), icon: Check, iconClass: "text-accent-green" }
        : p.approved === false && p.note
          ? { label: m.chat_panel_plan_revision_requested(), icon: Pencil, iconClass: "text-accent-amber" }
          : p.approved === false
            ? { label: m.chat_panel_plan_rejected(), icon: X, iconClass: "text-accent-red" }
            : { label: m.chat_panel_plan_resolved(), icon: FileText, iconClass: "text-muted" };
      const OutcomeIcon = outcome.icon;
      return (
        <Disclosure id={part.id} className={PLAN_RESOLVED_CLASS_NAME}>
          <summary>
            <span className="plan-resolved-label text-base font-normal wrap-anywhere">
              {p.synthesized ? m.chat_plan() : m.chat_proposed_plan()}
            </span>
            <OutcomeIcon size={16} strokeWidth={1.5} className={`shrink-0 ${outcome.iconClass}`} />
            <span className="plan-resolved-label prompt-outcome text-base font-normal wrap-anywhere">{outcome.label}</span>
            <ChevronRight size={12} className="plan-chevron shrink-0 text-muted" />
          </summary>
          <div className={`${PROMPT_COLLAPSED_BODY_CLASS_NAME} ms-6`}>
            <Md text={p.plan ?? ""} onOpenFile={onOpenFile} />
            {p.note && <div className="prompt-collapsed-note mt-1.5 italic">{p.note}</div>}
          </div>
        </Disclosure>
      );
    }
    const chosen = [(p.answers ?? []).join(", "), p.note].filter(Boolean).join("\n\n");
    if (p.approved === false && !chosen) {
      return (
        <Disclosure id={part.id} className="group/question py-1 text-base text-subtext">
          <summary className="flex w-fit max-w-full items-center gap-2 cursor-pointer list-none rounded-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
            <span>{m.chat_question()} — {m.chat_question_skipped()}</span>
            <ChevronRight size={16} className="shrink-0 text-text transition-transform duration-120 ease-standard group-open/question:rotate-90 motion-reduce:transition-none" aria-hidden="true" />
          </summary>
          <div className="mt-1 leading-normal text-subtext whitespace-pre-line wrap-anywhere">{questionText}</div>
        </Disclosure>
      );
    }
    const annotations: ComposerAnnotation[] = (p.annotations ?? []).map((annotation, index) => ({
      id: `${part.id}-annotation-${index}`,
      text: annotation.text,
    }));
    if (!chosen) return annotations.length > 0 ? <AnnotationsPopover annotations={annotations} variant="sent" /> : null;
    return (
      <div className="flex flex-col gap-3 py-1">
        {questionText && <div className="text-base text-text leading-normal whitespace-pre-line wrap-anywhere">{questionText}</div>}
        {!answerInTranscript && (p.answeredBy ? (
          <AgentMessageCard part={{ id: part.id, type: "text", text: chosen, orx: { kind: "message", from: p.answeredBy } }} onOpenFile={onOpenFile} />
        ) : (
          <div className="ms-auto max-w-[88%] rounded-2xl bg-panel px-4 py-3 text-base text-text whitespace-pre-wrap wrap-anywhere">
            {questionText && <div className="mb-1 truncate text-subtext">{questionText}</div>}
            {chosen}
          </div>
        ))}
        {annotations.length > 0 && <AnnotationsPopover annotations={annotations} variant="sent" />}
      </div>
    );
  }

  if (p.kind === "plan") {
    const docked = !!onOpenPlan;
    return (
      <div className={`prompt-card my-2 mx-0 py-3 px-3.5 border border-accent-blue-border rounded-lg bg-accent-blue-subtle flex flex-col gap-2 [&.readonly]:opacity-60 plan ${done ? "readonly" : ""}`}>
        <div className="prompt-head text-base font-semibold text-text">
          {p.synthesized ? m.chat_plan_ready() : m.chat_proposed_plan()}
        </div>
        <div className={`prompt-plan text-base leading-relaxed text-text max-h-85 overflow-y-auto [&.clamped]:max-h-[9.5em] [&.clamped]:overflow-hidden [&.clamped]:relative [&.clamped::after]:content-[''] [&.clamped::after]:absolute [&.clamped::after]:inset-x-0 [&.clamped::after]:bottom-0 [&.clamped::after]:top-auto [&.clamped::after]:h-8.5 [&.clamped::after]:bg-[linear-gradient(to_bottom,_transparent,_var(--accent-blue-subtle))] [&.clamped::after]:pointer-events-none ${docked ? "clamped" : ""}`}>
          <Md text={p.plan ?? ""} onOpenFile={onOpenFile} />
        </div>
        {docked && (
          <button
            className="prompt-plan-open self-start border-0 bg-transparent text-accent-blue text-sm p-0 cursor-pointer [&:hover]:underline"
            {...tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
              onOpenPlan(p.plan ?? "", part.id, intent),
            )}
          >
            {m.chat_panel_view_full_plan()}
          </button>
        )}
        {/* Strip-less fallback (unreachable in the main app — App always
            provides onOpenPlan): same action semantics as the strip. */}
        {!done && !docked && (
          <div className={PROMPT_ACTIONS_CLASS_NAME}>
            <Button size="small" variant="primary" onClick={() => { void respond({ approve: true, resumeMode: "auto" }); }}>
              {m.chat_panel_accept_and_auto_mode()}
            </Button>
            <Button size="small" onClick={() => { void respond({ approve: true, resumeMode: "bypassPermissions" }); }}>
              {m.chat_panel_accept_and_bypass_all()}
            </Button>
            <Button size="small" onClick={() => { void respond({ approve: false }); }}>
              {m.chat_panel_reject()}
            </Button>
          </div>
        )}
      </div>
    );
  }

  if (p.kind === "permission") {
    const toolInput = p.toolInput ?? {};
    const summary =
      inputString(toolInput, "command", "cmd", "filePath", "file_path", "path") ||
      "";
    const reason =
      (typeof p.toolInput?.reason === "string" && p.toolInput.reason) || "";
    const description = inputString(toolInput, "description") || "";
    const explanation = p.header || reason || description || (summary ? "" : permissionActivityLabel(p.tool, toolInput));
    const headingId = elementId(`permission-heading-${part.id}`);
    const alphaxivTool = p.tool?.match(ALPHAXIV_TOOL)?.[1]?.toLowerCase();
    const alphaxivWrite = alphaxivTool === "save_papers_to_folder" || alphaxivTool === "create_folder" ? alphaxivTool : null;
    return (
      <div
        className={`prompt-card permission my-3 w-full max-w-2xl overflow-hidden rounded-lg border border-border bg-background [&.readonly]:opacity-60 ${done ? "readonly" : ""}`}
        role="group"
        aria-labelledby={headingId}
      >
        <div className="flex items-center gap-2.5 px-3.5 pt-3 pb-0">
          <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-accent-amber-subtle text-accent-amber">
            <TriangleAlert size={16} strokeWidth={1.5} aria-hidden="true" />
          </span>
          <span id={headingId} className="text-base font-semibold text-text">{m.chat_panel_approval_required()}</span>
        </div>
        <div className="flex flex-col gap-3 px-3.5 py-3">
          {alphaxivWrite
            ? <AlphaXivApproval tool={alphaxivWrite} input={toolInput} />
            : explanation && <div className="prompt-sub text-base font-normal leading-normal text-text wrap-anywhere">{explanation}</div>}
          {summary && !alphaxivWrite && (
            <code className="prompt-command block max-h-36 overflow-auto whitespace-pre-wrap wrap-anywhere rounded-md border border-border-variant bg-surface px-3 py-2 font-mono text-sm leading-relaxed text-text">
              {summary}
            </code>
          )}
          {!done && p.nativeChoices?.length ? (
            <div className="prompt-actions flex flex-wrap items-center justify-end gap-2 pt-0.5">
              {p.nativeChoices.map((choice) => (
                <Button key={choice.id} size="small" onClick={() => { void respond({ answers: [choice.id], approve: choice.kind.startsWith("allow") }); }}>
                  {choice.label}
                </Button>
              ))}
            </div>
          ) : !done && (
            // No resumeMode: the harness picks the right one for an approval.
            // Claude resumes under `bypassPermissions` (the only mode that grants a
            // blocked tool — acceptEdits would re-deny Bash); inline harnesses
            // (opencode) reply once/reject keyed off `approve`. Deny denies either way.
            <div className="prompt-actions flex items-center justify-end gap-2 pt-0.5">
              <Button
                size="small"
                variant="ghost"
                onClick={() => { void respond({ approve: false }); }}
              >
                {m.chat_panel_deny()}
              </Button>
              <Button
                ref={allowRef}
                size="small"
                variant="primary"
                onClick={() => void respond({ approve: true }).then((delivered) => {
                  if (!delivered) requestAnimationFrame(() => {
                    if (document.activeElement === document.body) allowRef.current?.focus();
                  });
                })}
              >
                {m.chat_panel_allow()}
              </Button>
            </div>
          )}
        </div>
      </div>
    );
  }

  return null;
}

function messageHasVisibleContent(m: ChatMessage, activePermissionId?: string | null): boolean {
  if (m.role === "user") return true;
  return m.parts.some((part) => partIsVisible(part, activePermissionId));
}

type SentAttachmentView = {
  src: string;
  kind: MediaPreviewKind | "file";
  name: string;
};

function attachmentPartView(p: ChatPart, chatAttachmentUrl: (name: string) => string): SentAttachmentView {
  const raw = p.text ?? "";
  const isInline = raw.startsWith("data:") || raw.startsWith("blob:");
  const src = isInline ? raw : chatAttachmentUrl(raw);
  const leaf = raw.slice(raw.lastIndexOf("/") + 1);
  const derived = isInline
    ? ""
    : raw.includes("/") || !leaf.includes("__")
      ? leaf
      : leaf.slice(leaf.indexOf("__") + 2);
  const name = p.name || derived || "attachment";
  const mime = p.mediaType
    ?? (raw.startsWith("data:") ? raw.slice("data:".length, raw.indexOf(";")) : "");
  const kind: MediaPreviewKind | "file" =
    (mime ? isPictureType(mime) : false) || PICTURE_FILE.test(name) || (!isInline && PICTURE_FILE.test(raw))
      ? "image"
      : isVideoType(mime, name) || (!isInline && VIDEO_FILE.test(raw))
        ? "video"
        : isAudioType(mime, name) || (!isInline && AUDIO_FILE.test(raw))
          ? "audio"
          : isPdfType(mime, name) || (!isInline && PDF_FILE.test(raw))
            ? "pdf"
            : "file";
  return { src, kind, name };
}

function PendingUploadBar({ uploadIds }: { uploadIds: number[] }) {
  const { uploads } = useWorkspace().composers;
  useSyncExternalStore(uploads.subscribe, uploads.version, uploads.version);
  const status = uploads.summary(uploadIds);
  if (!status.uploading) return <div aria-hidden="true" className="h-7" />;
  const progressText = status.finishing
    ? m.chat_upload_finishing()
    : status.count > 1
      ? m.chat_upload_progress_files({
          count: fmtNumber(status.count),
          percent: fmtNumber(status.percent),
          loaded: fmtBytes(status.loaded),
          total: fmtBytes(status.total),
        })
      : m.chat_upload_progress({
          percent: fmtNumber(status.percent),
          loaded: fmtBytes(status.loaded),
          total: fmtBytes(status.total),
        });
  return (
    <div className="flex h-7 items-start justify-end pt-1 pe-1">
      <Tooltip interactive content={progressText}>
        <div
          role="progressbar"
          tabIndex={0}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={status.percent}
          aria-label={progressText}
          data-upload-progress-bar=""
          className="flex min-h-6 cursor-default items-center rounded-sm px-0.5 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
        >
          <div className="h-1.5 w-18 overflow-hidden rounded-full bg-border">
            <div
              className="h-full rounded-full bg-accent-blue motion-safe:transition-[width] motion-safe:duration-120 motion-safe:ease-standard"
              style={{ width: `${Math.max(8, status.percent)}%` }}
            />
          </div>
        </div>
      </Tooltip>
    </div>
  );
}

function SwitchNotice({ part }: { part: ChatPart }) {
  const modelName = useModelName();
  const input = part.state?.input ?? {};
  const harness = inputString(input, "harness") ?? "";
  const name = inputString(input, "name") ?? harness;
  const model = inputString(input, "model");
  const label = model && (modelName({ harness: harness as HarnessId, profile: inputString(input, "profile"), model }) ?? modelLabel(model));
  return (
    <div role="status" data-provider-switch className="flex items-center gap-2 py-2 text-sm text-subtext">
      <ArrowRightLeft size={16} className="shrink-0" aria-hidden="true" />
      <span className="min-w-0 wrap-anywhere">{label ? m.chat_switched_agent({ agent: name, model: label }) : m.chat_switched_agent_only({ agent: name })}</span>
    </div>
  );
}

function ForkControls({
  text,
  createdAt,
  count,
  index,
  prevId,
  nextId,
  onSelect,
  pagerDisabled,
  onEdit,
  editDisabled,
  citeRef,
}: {
  text: string;
  createdAt: number;
  count: number;
  index: number;
  prevId?: string;
  nextId?: string;
  onSelect: (leafId: string) => void;
  pagerDisabled: boolean;
  onEdit: () => void;
  editDisabled: boolean;
  citeRef?: string;
}) {
  const many = count > 1;
  const sentAt = new Date(createdAt);
  const copy = () => { void copyToClipboard(text); };
  return (
    <div
      className={`fork-controls flex items-center gap-0.5 transition-opacity duration-80 ease-standard ${
        many ? "opacity-100" : "opacity-0 group-hover/turn:opacity-100 group-focus-within/turn:opacity-100"
        }`}
    >
      {many && (
        <>
          <Tooltip interactive content={m.chat_panel_previous_version()}>
            <IconButton size="small"
              aria-label={m.chat_panel_previous_version()}
              disabled={pagerDisabled || !prevId}
              onClick={() => prevId && onSelect(prevId)}
            >
              <ChevronLeft size={14} />
            </IconButton>
          </Tooltip>
          <span className="fork-count text-xs text-subtext tabular-nums select-none">
            {index + 1}/{count}
          </span>
          <Tooltip interactive content={m.chat_panel_next_version()}>
            <IconButton size="small"
              aria-label={m.chat_panel_next_version()}
              disabled={pagerDisabled || !nextId}
              onClick={() => nextId && onSelect(nextId)}
            >
              <ChevronRight size={14} />
            </IconButton>
          </Tooltip>
        </>
      )}
      <div className="flex items-center gap-0.5 opacity-0 group-hover/turn:opacity-100 group-focus-within/turn:opacity-100 transition-opacity duration-80 ease-standard">
        <time dateTime={sentAt.toISOString()} className="text-xs text-subtext tabular-nums me-2">
          {sentAt.toLocaleTimeString(getLocale(), { hour: "numeric", minute: "2-digit" })}
        </time>
        <IconButton size="small" aria-label={m.md_copy()} disabled={!text} onClick={copy}>
          <Copy size={14} />
        </IconButton>
        {citeRef && (
          <Tooltip interactive content={m.chat_copy_message_link()}>
            <IconButton size="small" aria-label={m.chat_copy_message_link()} onClick={() => void copyToClipboard(citeRef)}>
              <Link size={14} />
            </IconButton>
          </Tooltip>
        )}
      </div>
      <Tooltip interactive content={m.chat_panel_edit_and_re_send()}>
        <IconButton size="small"
          aria-label={m.chat_panel_edit_and_re_send()}
          disabled={editDisabled}
          onClick={onEdit}
        >
          <Pencil size={14} />
        </IconButton>
      </Tooltip>
    </div>
  );
}

export const Message = memo(({
  message,
  responseMessages,
  replies,
  activePermissionId,
  pendingTailToolId,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
  onRespond,
  onOpenPlan,
  onOpenSubagent,
  busy = false,
  recoveringTurnId,
  onRecover,
  failure,
  skills,
  predictTextTail = false,
  forkCount,
  forkIndex = 0,
  forkPrevId,
  forkNextId,
  forkDisabled,
  branchDisabled,
  onFork,
  onSelectFork,
  expansionState,
  revealNonce,
  revealPartId,
  checkinAt,
  latestCheckin,
}: {
  message: ChatMessage;
  responseMessages?: ChatMessage[];
  replies?: QuestionReplies;
  activePermissionId: string | null;
  pendingTailToolId?: string | null;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onRespond?: (answer: RespondReq) => Promise<boolean>;
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
  onOpenSubagent?: OpenSubagent;
  busy?: boolean;
  recoveringTurnId?: string | null;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
  skills?: SkillInfo[];
  predictTextTail?: boolean;
  forkCount?: number;
  forkIndex?: number;
  forkPrevId?: string;
  forkNextId?: string;
  forkDisabled: boolean;
  branchDisabled: boolean;
  onFork: (messageId: string, text: string) => void;
  onSelectFork: (leafId: string) => void;
  expansionState?: Map<string, boolean>;
  revealNonce?: number;
  revealPartId?: string;
  checkinAt?: number;
  latestCheckin?: boolean;
}) => {
  const { chatAttachmentUrl } = useWorkspace().api;
  useLocale();
  const [editDraft, setEditDraft] = useState<string | null>(null);
  const [previewingAttachment, setPreviewingAttachment] = useState<{
    src: string;
    name: string;
    kind: "image" | "video" | "audio" | "pdf";
  } | null>(null);
  const shell = shellExchangePart(message);
  if (shell) return <ShellExchangeCard part={shell} />;
  const providerSwitch = message.parts.find((part) => part.tool === "provider_switch");
  if (providerSwitch) return <SwitchNotice part={providerSwitch} />;
  if (message.role === "user") {
    const sent = message.parts.filter((part): part is ChatPart & { orx: OrxSource } => Boolean(part.orx));
    if (sent.length > 0) {
      return (
        <div className="msg-agent-group flex flex-col items-start gap-2">
          {sent.map((part) => (
            <AgentMessageCard
              key={part.id}
              part={part}
              messageCreatedAt={message.createdAt}
              runExperimentName={runExperimentName}
              onOpenFile={onOpenFile}
              onOpenRun={onOpenRun}
            />
          ))}
        </div>
      );
    }
    const text = replies?.textById.get(message.id) ?? message.parts
      .filter((p) => p.type === "text")
      .map((p) => p.text ?? "")
      .join("\n");
    const isCommand = (name: string) => !!skills?.some((s) => s.name === canonicalSkillName(name));
    const attachments = message.parts
      .filter((p) => p.type === "image" && p.text)
      .map((part) => attachmentPartView(part, chatAttachmentUrl));
    const shownText = attachments.length > 0 ? withoutAttachmentTokens(text) : text;
    const images = attachments.filter((a) => a.kind === "image");
    const videos = attachments.filter((a) => a.kind === "video" && !mediaUnavailable());
    const files = attachments.filter((a) => a.kind !== "image" && !(a.kind === "video" && !mediaUnavailable()));
    const annotations: ComposerAnnotation[] = message.parts
      .filter((part) => part.type === "annotation" && part.text)
      .map((part) => ({
        id: part.id,
        text: part.text ?? "",
      }));
    if (editDraft !== null) {
      const submit = () => {
        const next = editDraft.trim();
        if (!next || forkDisabled) return;
        setEditDraft(null);
        onFork(message.id, next);
      };
      return (
        <div className="msg-user-group ms-auto self-end flex w-full max-w-[88%] flex-col items-end gap-1.5">
          <div className="msg-user-edit w-full flex flex-col rounded-lg border border-border bg-background shadow-control-subtle focus-within:border-focus-border">
            <textarea
              dir="auto"
              {...{ writingsuggestions: "false" }}
              className="w-full border-0 rounded-none bg-transparent pt-2.5 px-3 pb-1 text-base text-text resize-none outline-none field-sizing-content min-h-16 max-h-60"
              aria-label={m.chat_panel_edit_message()}
              value={editDraft}
              autoFocus
              onChange={(e) => setEditDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) {
                  e.stopPropagation();
                  return;
                }
                if (e.key === "Escape") {
                  e.stopPropagation();
                  e.preventDefault();
                  setEditDraft(null);
                } else if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  submit();
                }
              }}
            />
            <div className={`${PROMPT_ACTIONS_CLASS_NAME} justify-end pt-1.5 px-2 pb-2`}>
              <Button size="small" variant="ghost" onClick={() => setEditDraft(null)}>
                {m.chat_panel_cancel()}
              </Button>
              <Button
                size="small"
                variant="primary"
                onClick={submit}
                disabled={forkDisabled || !editDraft.trim()}
              >
                {m.chat_panel_send()}
              </Button>
            </div>
          </div>
        </div>
      );
    }
    return (
      <div className="msg-user-group group/turn ms-auto self-end flex max-w-[88%] flex-col items-end gap-1.5">
        {annotations.length > 0 && (
          <AnnotationsPopover annotations={annotations} variant="sent" />
        )}
        <div dir="auto" className={`msg-user max-w-full ${USER_MESSAGE_BUBBLE_CLASS_NAME} [&_.skill-chip]:align-baseline [&_.context-pill]:border-border [&_.context-pill]:bg-highlight [&_.context-pill:hover]:bg-border`}>
          {replies?.questionById.has(message.id) && <div className="mb-1 truncate text-subtext">{replies.questionById.get(message.id)}</div>}
          {shownText && <MessageWithChips text={shownText} isCommand={isCommand} />}
          {images.length > 0 && (
            <div className="msg-images flex flex-wrap gap-1.5 mt-2 first:mt-0 [&_img]:max-w-55 [&_img]:max-h-40 [&_img]:border [&_img]:border-border-variant [&_img]:rounded-xs [&_img]:block">
              {images.map((a, i) => (
                <ImageMenu key={i} src={a.src} name={a.name}>
                  <a href={a.src} target="_blank" rel="noreferrer">
                    <img src={a.src} alt={a.name} />
                  </a>
                </ImageMenu>
              ))}
            </div>
          )}
          {videos.length > 0 && (
            <div className="msg-videos flex flex-wrap gap-1.5 mt-2 first:mt-0">
              {videos.map((a, i) => (
                <button
                  key={i}
                  type="button"
                  aria-label={m.run_media_open({ name: ltr(a.name) })}
                  onClick={() => setPreviewingAttachment({ src: a.src, name: a.name, kind: "video" })}
                  className="group relative block max-w-72 cursor-pointer overflow-hidden rounded-xs border border-border-variant bg-canvas p-0 text-start focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
                >
                  <video
                    src={a.src}
                    preload="metadata"
                    muted
                    playsInline
                    className="block max-h-48 max-w-72 object-contain"
                  />
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-0 flex items-center justify-center bg-modal-backdrop-light opacity-90 motion-safe:transition-opacity motion-safe:duration-120 motion-safe:ease-standard group-hover:opacity-100"
                  >
                    <span className="flex size-9 items-center justify-center rounded-full bg-background/90 text-text shadow-control">
                      <Play size={16} className="ms-0.5 fill-current" />
                    </span>
                  </span>
                </button>
              ))}
            </div>
          )}
          {files.length > 0 && (
            <div className="msg-files flex flex-wrap gap-1.5 mt-2 first:mt-0">
              {files.map((a, i) => {
                const { kind } = a;
                return kind === "file" ? (
                  <a
                    key={i}
                    href={a.src}
                    target="_blank"
                    rel="noreferrer"
                    className={`msg-file text-inherit no-underline [&:hover]:border-border-hover-strong ${FILE_CARD_CLASS}`}
                    title={a.name}
                  >
                    <FileCardContent name={a.name} />
                  </a>
                ) : (
                  <button
                    key={i}
                    type="button"
                    className={`msg-file cursor-pointer text-start [&:hover]:border-border-hover-strong focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2 ${FILE_CARD_CLASS}`}
                    title={a.name}
                    aria-label={m.run_media_open({ name: ltr(a.name) })}
                    onClick={() => setPreviewingAttachment({ src: a.src, name: a.name, kind })}
                  >
                    <FileCardContent name={a.name} />
                  </button>
                );
              })}
            </div>
          )}
        </div>
        {previewingAttachment && (
          <AttachmentModal
            sent={{
              url: previewingAttachment.src,
              name: previewingAttachment.name,
              mediaKind: previewingAttachment.kind,
            }}
            onClose={() => setPreviewingAttachment(null)}
          />
        )}
        {forkCount === undefined ? message.id.startsWith(LOCAL_PREFIX) && (
          message.uploadIds?.length
            ? <PendingUploadBar uploadIds={message.uploadIds} />
            : <div aria-hidden="true" className="h-7" />
        ) : (
          <ForkControls
            text={text}
            createdAt={message.createdAt}
            count={forkCount}
            index={forkIndex}
            prevId={forkPrevId}
            nextId={forkNextId}
            onSelect={onSelectFork}
            pagerDisabled={branchDisabled}
            onEdit={() => setEditDraft(text)}
            editDisabled={forkDisabled}
            citeRef={messageRef(message.id)}
          />
        )}
      </div>
    );
  }
  const responses = responseMessages ?? [message];
  const localErrors = responses.filter((turn) => turn.id.startsWith(`${LOCAL_PREFIX}senderr-`));
  const sent = responses.filter((turn) => !turn.id.startsWith(`${LOCAL_PREFIX}senderr-`));
  const responseTurns = sent.map(splitResponseTurn);
  const latestResponse = latestTurnIndex(sent);
  const turns = responseTurns.map((turn) => turn.message);
  const response = splitResponseParts(turns, predictTextTail, replies);
  const asking = response.answer.some((part) => part.type === "prompt" && !part.prompt?.resolved);
  const steered = turns.some((turn) => turn.parts.some((part) => part.type === "steer" && !part.orx));
  const foldAnswer = checkinAt !== undefined && !asking && !steered && response.answer.some((part) => partIsVisible(part, activePermissionId));
  const predictingAnswer = predictTextTail && response.answerMessageId === message.id;
  const copyText = predictingAnswer && !message.completedAt ? "" : responseText({ ...message, parts: response.answer });
  const answerRef = messageRef(response.answerMessageId ?? message.id);
  const copyRow = copyText && (
    <div className="mt-2 flex justify-end opacity-0 transition-opacity duration-80 ease-standard group-hover/turn:opacity-100 group-focus-within/turn:opacity-100">
      <Tooltip interactive content={m.chat_copy_response()}>
        <IconButton
          size="small"
          aria-label={m.chat_copy_response()}
          onClick={() => void copyToClipboard(copyText)}
        >
          <Copy size={14} />
        </IconButton>
      </Tooltip>
      {answerRef && (
        <Tooltip interactive content={m.chat_copy_message_link()}>
          <IconButton
            size="small"
            aria-label={m.chat_copy_message_link()}
            onClick={() => void copyToClipboard(answerRef)}
          >
            <Link size={14} />
          </IconButton>
        </Tooltip>
      )}
    </div>
  );

  return (
    <div className="msg-assistant group/turn text-base leading-relaxed text-text min-w-0">
      {turns.length > 0 && <AssistantTurn messages={turns} response={response} checkinAt={checkinAt} latestCheckin={latestCheckin} foldAnswer={foldAnswer} footer={foldAnswer ? copyRow : null} options={{
        replies,
        expansionState,
        revealNonce,
        revealPartId,
        activePermissionId,
        pendingTailToolId,
        onOpenFile,
        onOpenRun,
        onOpenSpawnedSession,
        runExperimentName,
        onOpenExperiment,
        experimentName,
        onRespond,
        onOpenPlan,
        onOpenSubagent,
        predictTextTail,
      }} />}
      {responseTurns.map(({ message: turn, turnStatus, usageLimit, temporaryApiError }, index) => turnStatus && (
        <TurnStatusRow
          key={turn.id}
          part={turnStatus}
          usageLimited={Boolean(usageLimit)}
          temporaryApiError={temporaryApiError}
          busy={busy}
          recovering={recoveringTurnId === turnStatus.state?.input?.turnId}
          onRecover={index === latestResponse ? onRecover : undefined}
          failure={index === latestResponse ? failure : undefined}
        />
      ))}
      {localErrors.map((turn) => (
        <div key={turn.id} role="alert" className="mt-4 whitespace-pre-wrap text-base text-accent-red">
          {cleanToolError(turn.parts[0]?.state?.error ?? "")}
        </div>
      ))}
      {!foldAnswer && copyRow}
    </div>
  );
});

interface ReceiptItem {
  icon: React.ReactNode;
  label: string;
}

function turnReceipt(parts: ChatPart[], figures: number, runExperimentName?: (runId: string) => string): ReceiptItem[] {
  const papers = new Map<string, ShelfPaper>();
  const runs = new Set<string>();
  const reports = new Set<string>();
  let searches = 0;
  let searchSource: ShelfPaper["source"] | null = null;
  for (const part of parts) {
    if (part.type !== "tool") continue;
    const activity = toolActivity(part);
    for (const paper of shelvedPapers(part, activity)) papers.set(`${paper.source}:${paper.id}`, paper);
    searches += literatureSearches(activity);
    if (literatureSearches(activity) > 0) searchSource ??= activity.litCall?.source ?? null;
    if (part.state?.status !== "error") for (const runId of knownRunIds(activity, runExperimentName)) runs.add(runId);
    if (part.state?.status === "completed") for (const report of reportPaths(activity)) reports.add(report);
  }

  const icon = (Icon: typeof FlaskConical) => <Icon size={16} strokeWidth={1.75} aria-hidden="true" className="shrink-0 text-muted" />;
  const logo = (source: ShelfPaper["source"]) => <LitSourceLogo source={source} size={16} decorative />;
  const count = (value: number, one: (params: { count: string }) => string, other: (params: { count: string }) => string) =>
    pluralMessage(value, one, other)({ count: fmtNumber(value) });
  const items: ReceiptItem[] = [];
  const firstPaper = papers.values().next().value;
  if (firstPaper) items.push({ icon: logo(firstPaper.source), label: count(papers.size, m.chat_receipt_papers_one, m.chat_receipt_papers_other) });
  else if (searches > 0 && searchSource) items.push({ icon: logo(searchSource), label: count(searches, m.chat_receipt_searches_one, m.chat_receipt_searches_other) });
  if (runs.size > 0) items.push({ icon: icon(FlaskConical), label: count(runs.size, m.chat_receipt_runs_one, m.chat_receipt_runs_other) });
  if (reports.size > 0) items.push({ icon: icon(NotebookText), label: count(reports.size, m.chat_receipt_reports_one, m.chat_receipt_reports_other) });
  if (figures > 0) items.push({ icon: icon(ChartSpline), label: count(figures, m.chat_receipt_figures_one, m.chat_receipt_figures_other) });
  return items;
}

function answerSources(answer: ChatPart[], turnParts: ChatPart[]): CitedPaper[] {
  const read = new Map<string, ShelfPaper>();
  for (const part of turnParts) {
    if (part.type !== "tool") continue;
    for (const paper of shelvedPapers(part, toolActivity(part))) read.set(paperKey(paper.source, paper.id), paper);
  }
  const text = answer.flatMap((part) => part.type === "text" && part.text ? [part.text] : []).join("\n");
  return linkedPapers(text).map((paper) => {
    const fetched = read.get(paperKey(paper.source, paper.id));
    return { ...paper, read: Boolean(fetched), output: fetched?.output };
  });
}

const TURN_FIGURE_PATH = /\bartifacts\/[^\s"'`)<>]+\.(?:svg|png|jpe?g|gif|webp)\b/i;

function useTurnFigures(messages: ChatMessage[], finished: boolean): string[] {
  const projectId = useContext(FileScopeContext)?.projectId ?? "";
  const text = useMemo(() => finished
    ? messages.flatMap((message) => message.parts).map((part) => [
      part.text,
      part.state?.output,
      JSON.stringify(part.state?.input ?? ""),
    ].join("\n")).join("\n")
    : "", [messages, finished]);
  const mentioned = TURN_FIGURE_PATH.test(text);
  const { getArtifactsQuery } = useWorkspace().queries;
  const artifacts = useQuery({ ...getArtifactsQuery(projectId), enabled: Boolean(projectId) && mentioned }).data;
  return useMemo(() => {
    if (!artifacts || !mentioned) return [];
    const start = messages[0].createdAt - 1_000;
    const end = (messages.at(-1)?.completedAt ?? Date.now()) + 5_000;
    const files: string[] = [];
    const visit = (entries: ArtifactEntry[]) => {
      for (const entry of entries) {
        if (entry.children) visit(entry.children);
        if (!entry.isDir && entry.presentation === "image" && entry.modifiedAt >= start && entry.modifiedAt <= end && text.includes(entry.path)) files.push(entry.path);
      }
    };
    visit(artifacts.entries);
    return files;
  }, [artifacts, mentioned, messages, text]);
}

function AssistantTurn({ messages, response, checkinAt, latestCheckin, foldAnswer, footer, options }: {
  messages: ChatMessage[];
  response: ReturnType<typeof splitResponseParts>;
  checkinAt?: number;
  latestCheckin?: boolean;
  foldAnswer: boolean;
  footer: React.ReactNode;
  options: Parameters<typeof renderParts>[1];
}) {
  const streaming = options.predictTextTail ?? false;
  const { work, answer, answerMessageId } = response;
  const message = messages[messages.length - 1];
  const answerOptions = { ...options, predictTextTail: streaming && answerMessageId === message.id };
  const key = messages[0].id;
  const [chosen, setChosen] = useState(() => options.expansionState?.get(key));
  const expanded = chosen ?? latestCheckin === true;
  const [opened, setOpened] = useState(false);
  const hasOpened = opened || expanded;
  useLayoutEffect(() => {
    if (options.revealNonce === undefined) return;
    options.expansionState?.set(key, true);
    setOpened(true);
    setChosen(true);
  }, [options.revealNonce, options.expansionState, key]);
  const [, tick] = useState(0);
  const finished = !streaming || message.completedAt != null;
  const figures = useTurnFigures(messages, finished && work.length > 0);
  const { artifactUrl } = useWorkspace().api;
  const projectId = useContext(FileScopeContext)?.projectId;
  useEffect(() => {
    if (!streaming || message.completedAt != null || work.length === 0 || checkinAt !== undefined) return;
    const timer = window.setInterval(() => tick((value) => value + 1), 1000);
    return () => window.clearInterval(timer);
  }, [streaming, message.completedAt, work.length, checkinAt]);
  if (work.length === 0 && checkinAt === undefined) return <>{renderParts(answer, answerOptions)}</>;
  const elapsed = messages.reduce<number | null>((total, turn) => {
    const end = turn.completedAt ?? (streaming && turn.id === message.id ? Date.now() : null);
    return end === null ? total : (total ?? 0) + Math.max(0, end - turn.createdAt);
  }, null);
  const duration = elapsed === null ? null : elapsed < 60_000 || elapsed >= 3_600_000
    ? fmtDuration(elapsed)
    : m.chat_work_duration({ minutes: fmtNumber(Math.floor(elapsed / 60_000)), seconds: fmtNumber(Math.floor(elapsed / 1000) % 60) });
  const turnParts = [...work.flatMap((turn) => turn.parts), ...answer];
  const receipt = turnReceipt(work.flatMap((turn) => turn.parts), figures.length, options.runExperimentName);
  const sources = finished ? answerSources(answer, turnParts) : [];
  const openFigure = (path: string, intent: TabOpenIntent) => options.onOpenFile?.(`artifacts/${path}`, undefined, undefined, undefined, intent);
  const answerBlock = (
    <div className="turn-answer">
      {renderParts(answer, answerOptions)}
      {sources.length > 0 && (
        <SourceStrip
          papers={sources}
          discovered={discoveredPapers(turnParts.flatMap((part) => part.type === "tool" && part.state?.output ? [part.state.output] : []))}
        />
      )}
    </div>
  );

  const toggle = () => { setOpened(true); options.expansionState?.set(key, !expanded); setChosen(!expanded); };
  const update = checkinAt === undefined ? null : m.chat_director_update({ time: fmtClock(checkinAt) });
  const updateLabel = (
    <>
      <SwarmIcon size={16} className="shrink-0 text-accent-teal" />
      <span className="min-w-0 truncate">{update}</span>
    </>
  );

  return (
    <>
      <div className={`turn-work ${foldAnswer ? "" : "mb-4"}`}>
        {update !== null ? (work.length > 0 || foldAnswer ? (
          <button
            type="button"
            className="flex w-fit max-w-full items-center gap-2 rounded-full bg-panel py-1.5 ps-3 pe-2.5 text-start text-base text-subtext cursor-pointer hover:bg-surface hover:text-text focus-visible:outline-2 focus-visible:outline-focus"
            aria-expanded={expanded}
            data-work-toggle
            onClick={toggle}
          >
            {updateLabel}
            <ChevronDown size={14} aria-hidden="true" className={`shrink-0 text-muted transition-transform duration-200 ease-standard motion-reduce:transition-none ${expanded ? "rotate-180" : ""}`} />
          </button>
        ) : (
          <div className="flex w-fit max-w-full items-center gap-2 rounded-full bg-panel py-1.5 ps-3 pe-3.5 text-base text-subtext">{updateLabel}</div>
        )) : (
        <button
          type="button"
          className="flex w-full items-center gap-1.5 border-b border-border/50 pb-2 text-start text-base text-subtext cursor-pointer hover:text-text focus-visible:outline-2 focus-visible:outline-focus"
          aria-expanded={expanded}
          data-work-toggle
          onClick={toggle}
        >
          {receipt.length > 0 ? (
            <span className="min-w-0">
              {[...receipt, ...(duration === null ? [] : [{ icon: null, label: duration }])].map((item, index) => (
                <Fragment key={item.label}>
                  {index > 0 && <span className="text-muted"> · </span>}
                  <span className="inline-flex items-center gap-1.5 align-top">{item.icon}{item.label}</span>
                </Fragment>
              ))}
            </span>
          ) : (
            <span>{duration === null ? m.chat_work_details() : m.chat_worked_for({ duration })}</span>
          )}
          <ChevronRight size={16} className={`shrink-0 text-muted transition-transform duration-200 ease-standard motion-reduce:transition-none ${expanded ? "rotate-90" : ""}`} />
        </button>
        )}
        <div className={`tool-group-disclosure ${expanded ? "open" : ""}`} aria-hidden={!expanded} inert={!expanded}>
          <div className="tool-group-disclosure-inner">
            <div className="turn-work-content flex flex-col gap-4 pt-4">
              {hasOpened && work.map((turn) => (
                <div key={turn.id}>{renderParts(turn.parts, { ...options, predictTextTail: false, pendingTailToolId: turn.id === message.id ? options.pendingTailToolId : null })}</div>
              ))}
              {hasOpened && projectId && figures.length > 0 && (
                <FigureReveal
                  figures={figures}
                  src={(path) => artifactUrl(projectId, path)}
                  onOpen={options.onOpenFile && openFigure}
                  expansionState={options.expansionState}
                  expansionKey={`figures:${key}`}
                />
              )}
              {hasOpened && foldAnswer && <div>{answerBlock}{footer}</div>}
            </div>
          </div>
        </div>
      </div>
      {!foldAnswer && answerBlock}
    </>
  );
}

const TURN_MARKER_TOOLS = new Set(["provider_switch", "compacted"]);

function latestTurnIndex(messages: ChatMessage[]) {
  let index = messages.length - 1;
  while (index > 0 && !startsTurn(messages[index])) index--;
  return index;
}

function startsTurn(message: ChatMessage) {
  if (message.id.startsWith(LOCAL_PREFIX)) return false;
  if (message.role === "user") return !shellExchangePart(message);
  return !message.parts.every((part) => (part.tool && TURN_MARKER_TOOLS.has(part.tool))
    || (part.type === "prompt" && part.prompt?.kind === "permission"));
}

function shellExchangePart(message: ChatMessage): ChatPart | null {
  const part = message.parts.length === 1 ? message.parts[0] : undefined;
  return message.role === "user" && part?.type === "tool" && part.tool === SHELL_TOOL ? part : null;
}

function ShellExchangeCard({ part }: { part: ChatPart }) {
  const { state } = part;
  const command = inputString(state?.input ?? {}, "command") ?? "";
  const running = state?.status === "running";
  const failed = state?.status === "error";
  const exitCode = typeof state?.input?.exitCode === "number" ? state.input.exitCode : null;
  const output = [state?.output, state?.error].filter(Boolean).join("\n");
  const footer = running
    ? m.activity_running()
    : failed && exitCode !== null
      ? m.chat_bash_exit_code({ code: fmtNumber(exitCode) })
      : null;
  return (
    <div className="msg-shell ms-auto self-end flex w-full max-w-[88%] flex-col items-stretch gap-1.5">
      <div dir="ltr" className="max-w-full bg-panel rounded-2xl py-2.5 px-4 text-base">
        <div className="flex items-start gap-2 font-mono text-sm text-text whitespace-pre-wrap wrap-anywhere">
          <span className="sr-only">{m.chat_panel_bash()} </span>
          <SquareTerminal
            size={16}
            strokeWidth={1.5}
            className={`mt-0.5 shrink-0 ${failed ? "text-accent-red" : "text-muted"}`}
            aria-hidden="true"
          />
          <span>{command}</span>
        </div>
        {output && (
          <div className={`${TOOL_OUTPUT_CLASS_NAME} mt-2`}>
            {output.slice(0, 20000)}
          </div>
        )}
        {footer && (
          <div className={`mt-1.5 text-xs ${failed ? "text-accent-red" : "text-muted"}`}>{footer}</div>
        )}
      </div>
    </div>
  );
}

function renderParts(
  parts: ChatPart[],
  opts: {
    replies?: QuestionReplies;
    expansionState?: Map<string, boolean>;
    revealNonce?: number;
    revealPartId?: string;
    activePermissionId?: string | null;
    pendingTailToolId?: string | null;
    onOpenFile?: OpenTranscriptFile;
    onOpenRun?: OpenTranscriptTarget;
    onOpenSpawnedSession?: (sessionId: string) => void;
    runExperimentName?: (runId: string) => string;
    onOpenExperiment?: OpenTranscriptTarget;
    experimentName?: (experimentId: string) => string;
    onRespond?: (answer: RespondReq) => Promise<boolean>;
    onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
    onOpenSubagent?: OpenSubagent;
    predictTextTail?: boolean;
  },
): React.ReactNode[] {
  const {
    replies,
    expansionState,
    revealNonce,
    revealPartId,
    activePermissionId,
    pendingTailToolId,
    onOpenFile,
    onOpenRun,
    onOpenSpawnedSession,
    runExperimentName,
    onOpenExperiment,
    experimentName,
    onRespond,
    onOpenPlan,
    onOpenSubagent,
    predictTextTail = false,
  } = opts;
  const visibleTail = parts
    .filter((part) => part.type !== "steer" && partIsVisible(part, activePermissionId))
    .at(-1);
  const rendered: React.ReactNode[] = [];
  let toolRun: ChatPart[] = [];
  let discoveredCache: Map<string, PaperMeta> | null = null;
  const discovered = () => discoveredCache ??= discoveredPapers(
    parts.flatMap((part) => part.type === "tool" && part.state?.output ? [part.state.output] : []),
  );
  const flushTools = () => {
    if (toolRun.length === 0) return;
    rendered.push(
      <Boundary key={`tg-${toolRun[0].id}`} name="work log" rev={toolRun.at(-1)} fallback={<PlainToolRun parts={toolRun} />}>
        <ResearchToolRun
          parts={toolRun}
          discovered={discovered}
          expansionState={expansionState}
          revealNonce={revealNonce}
          revealPartId={revealPartId}
          pendingTail={toolRun.some((part) => part.id === pendingTailToolId)}
          streaming={predictTextTail}
          onOpenSubagent={onOpenSubagent}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          onOpenSpawnedSession={onOpenSpawnedSession}
          runExperimentName={runExperimentName}
          onOpenExperiment={onOpenExperiment}
          experimentName={experimentName}
        />
      </Boundary>,
    );
    toolRun = [];
  };
  for (const part of parts) {
    if (!partIsVisible(part, activePermissionId)) continue;
    if (part.type === "tool" && part.tool === "api_error") {
      flushTools();
      rendered.push(<TurnStatusRow key={part.id} part={part} busy={false} recovering={false} temporaryApiError />);
      continue;
    }
    if (part.type === "tool") {
      toolRun.push(part);
      continue;
    }
    flushTools();
    if (part.type === "text")
      rendered.push(
        <Md
          key={part.id}
          partId={part.id}
          text={part.text!}
          onOpenFile={onOpenFile}
          onOpenRun={onOpenRun}
          predict={predictTextTail && part.id === visibleTail?.id}
        />,
      );
    else if (part.type === "steer") {
      const { orx } = part;
      rendered.push(orx ? (
        <div key={part.id} className="my-2">
          <AgentMessageCard
            part={{ ...part, orx }}
            runExperimentName={runExperimentName}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
          />
        </div>
      ) : (
        <div
          key={part.id}
          dir="auto"
          role="note"
          aria-label={m.chat_panel_you_mid_task()}
          className={`msg-steer my-4 first:mt-0 last:mb-0 ms-auto w-fit max-w-[88%] ${USER_MESSAGE_BUBBLE_CLASS_NAME}`}
        >
          {replies?.questionById.has(part.id) && <div className="mb-1 truncate text-subtext">{replies.questionById.get(part.id)}</div>}
          {replies?.textById.get(part.id) ?? part.text}
        </div>
      ));
    }
    else if (part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved)
      continue;
    else if (part.type === "prompt" && part.prompt)
      rendered.push(
        <PromptCard
          key={part.id}
          part={part}
          questionText={replies?.questionById.get(part.id)}
          answerInTranscript={replies?.prompts.has(part.id)}
          onRespond={onRespond}
          onOpenFile={onOpenFile}
          onOpenPlan={onOpenPlan}
        />,
      );
  }
  flushTools();
  return rendered;
}

export function spawnRowTitle(part: ChatPart): string {
  return toolActivity(part).label;
}

function isSpawnTool(tool: string | undefined): boolean {
  const name = (tool ?? "").toLowerCase();
  return name === "subagent" || name === "task" || name === "agent";
}

function isSubagentPart(part: ChatPart): boolean {
  return part.type === "tool" && (isParentUpdate(part) || isSpawnTool(part.tool) || part.state?.title === "subagent" || (part.children?.length ?? 0) > 0);
}

function spawnFinalReport(part: ChatPart): string {
  const output = part.state?.status === "completed" ? (part.state.output ?? "") : "";
  return output.startsWith("Async agent launched") || output.startsWith("The subagent is working in the background") ? "" : output;
}

export function findPartById(parts: ChatPart[], id: string): ChatPart | null {
  for (const part of parts) {
    if (part.id === id) return part;
    const nested = part.children && findPartById(part.children, id);
    if (nested) return nested;
  }
  return null;
}

export function SubagentTranscript({
  spawn,
  expansionState,
  searchQuery,
  searchNonce,
  searchPartId,
  onOpenFile,
  onOpenRun,
  runExperimentName,
  onOpenExperiment,
  experimentName,
  onOpenSubagent,
}: {
  spawn: ChatPart;
  expansionState?: Map<string, boolean>;
  searchQuery?: string;
  searchNonce?: number;
  searchPartId?: string;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onOpenSubagent?: OpenSubagent;
}) {
  if (isParentUpdate(spawn)) return <AgentUpdateRow part={spawn} />;
  const parts = spawn.children ?? [];
  const running = spawn.state?.status === "running";
  const errored = spawn.state?.status === "error";
  const errorMessage = errored
    ? cleanToolError(spawn.state?.error || spawn.state?.output || "")
    : "";
  const rendered = renderParts(parts, {
    expansionState,
    revealNonce: searchQuery ? searchNonce : undefined,
    revealPartId: searchPartId,
    onOpenFile,
    onOpenRun,
    runExperimentName,
    onOpenExperiment,
    experimentName,
    onOpenSubagent,
    predictTextTail: running,
    pendingTailToolId: running ? partsTailToolId(parts) : null,
  });
  // Claude Code forwards a sub-agent's tool activity but never its text/thinking
  // blocks — the final report only exists as the spawn tool's result. When the
  // streamed transcript carries no prose of its own, close it with that report.
  const hasProseChild = parts.some((p) => p.type === "text" && !!p.text);
  const finalReport = hasProseChild ? "" : spawnFinalReport(spawn);
  return (
    <div className="msg-assistant text-base leading-relaxed text-text min-w-0">
      {errored && <span className="sr-only">{m.chat_panel_failed()} </span>}
      {errorMessage && (
        <div className={TOOL_OUTPUT_CLASS_NAME}>
          {errorMessage.slice(0, 20000)}
        </div>
      )}
      {rendered.length === 0 && !finalReport && !errorMessage ? (
        <div className="subagent-empty py-1 px-1 text-sm text-muted">{running ? m.chat_working() : m.chat_no_activity()}</div>
      ) : (
        <>
          {rendered}
          {finalReport && <Md text={finalReport} partId={spawn.id} onOpenFile={onOpenFile} onOpenRun={onOpenRun} />}
        </>
      )}
    </div>
  );
}

const DisclosureState = createContext<Map<string, boolean> | undefined>(undefined);

function Disclosure({ id, ...props }: React.ComponentProps<"details"> & { id: string }) {
  const state = useContext(DisclosureState);
  const [open] = useState(() => state?.get(`details:${id}`) ?? false);
  return <details {...props} open={open} onToggle={(event) => state?.set(`details:${id}`, event.currentTarget.open)} />;
}

function AgentUpdateRow({ part }: { part: ChatPart }) {
  const text = parentUpdateText(part);
  const label = <><ToolActivityIcon activity={{ kind: "agent", label: m.activity_sent_update_to_parent() }} className="text-muted" /><span className={`${TOOL_LINE_CLASS_NAME} text-subtext`}>{m.activity_sent_update_to_parent()}</span></>;
  if (!text) return <div className="tool-row flex items-start gap-2 min-w-0 py-1 px-1">{label}</div>;
  return (
    <Disclosure id={part.id} className="min-w-0 [&[open]_.update-chevron]:rotate-90">
      <summary className="tool-row flex cursor-pointer list-none items-center gap-2 min-w-0 py-1 px-1 rounded-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
        {label}<ChevronRight size={12} className="update-chevron text-muted" aria-hidden="true" />
      </summary>
      <div className="ps-7 py-2 text-sm"><Md text={text} /></div>
    </Disclosure>
  );
}

function SubagentBlock({
  part,
  pendingTail,
  onOpenSubagent,
}: {
  part: ChatPart;
  pendingTail?: boolean;
  onOpenSubagent?: OpenSubagent;
}) {
  const errored = part.state?.status === "error";
  const errorMessage = cleanToolError(part.state?.error || part.state?.output || "");
  const activity = pendingTail && !errored
    ? activityInProgress(toolActivity(part))
    : toolActivity(part);
  const shimmering = useDelayedToolShimmer(Boolean(pendingTail && !errored));
  if (isParentUpdate(part)) return <AgentUpdateRow part={part} />;
  const line = (
    <>
      {errored && <span className="sr-only">{m.chat_panel_failed()} </span>}
      {errored ? (
        <span className="flex h-6 shrink-0 items-center text-accent-red">
          <CircleX size={16} strokeWidth={1.5} className="subagent-icon" aria-hidden="true" />
        </span>
      ) : (
        <ToolActivityIcon activity={activity} className={`subagent-icon ${shimmering ? "tool-running-shimmer-icon" : "text-muted"}`} />
      )}
      {/* Spawn rows read as activity, not prose — gray like the tool rows
          around them. */}
      <span className={`${TOOL_LINE_CLASS_NAME} ${shimmering ? "tool-running-shimmer" : errored ? "text-accent-red" : "text-subtext"}`}>{activity.label}</span>
    </>
  );
  return (
    <button
      className="subagent-row flex items-start gap-2 w-full py-1 px-1 cursor-pointer text-text text-base text-start rounded-sm [&:hover:not(:disabled)]:bg-surface [&:disabled]:cursor-default"
      data-part-id={part.id}
      title={errored && errorMessage ? errorMessage : m.chat_open_subagent_transcript()}
      {...tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
        onOpenSubagent?.(part.id, activity.label, intent),
      )}
      disabled={!onOpenSubagent}
    >
      {line}
      <span className="subagent-row-chevron flex h-6 shrink-0 items-center text-muted">
        <ChevronRight size={12} />
      </span>
    </button>
  );
}

interface AnnouncedToolState {
  status: string;
  part: ChatPart;
}

function latestToolStates(messages: ChatMessage[]): { messageId: string; states: Map<string, AnnouncedToolState> } {
  const states = new Map<string, AnnouncedToolState>();
  let message: ChatMessage | undefined;
  for (let index = messages.length - 1; index >= 0; index--) {
    if (messages[index].role !== "assistant") continue;
    message = messages[index];
    break;
  }
  if (!message) return { messageId: "", states };
  const visit = (parts: ChatPart[], parent: string) => {
    for (const part of parts) {
      const path = `${parent}/${part.id}`;
      if (part.type === "tool" && part.state?.status) {
        states.set(path, { status: part.state.status, part });
      }
      if (part.children?.length) visit(part.children, path);
    }
  };
  visit(message.parts, message.id);
  return { messageId: message.id, states };
}

function firstPendingPermission(messages: ChatMessage[]): { id: string; path: string; label: string } | null {
  const visit = (parts: ChatPart[], parent: string): { id: string; path: string; label: string } | null => {
    for (const part of parts) {
      const { prompt } = part;
      if (part.type === "prompt" && prompt?.kind === "permission" && !prompt.resolved) {
        const toolInput = prompt.toolInput ?? {};
        const reason = inputString(toolInput, "reason", "description");
        const label = reason || permissionActivityLabel(prompt.tool, toolInput);
        return { id: part.id, path: `${parent}/${part.id}`, label };
      }
      if (part.children?.length) {
        const nested = visit(part.children, `${parent}/${part.id}`);
        if (nested) return nested;
      }
    }
    return null;
  };
  for (const message of messages) {
    if (message.role !== "assistant") continue;
    const pending = visit(message.parts, message.id);
    if (pending) return pending;
  }
  return null;
}

interface TranscriptAnnouncement {
  text: string;
  sequence: number;
}

function useTranscriptAnnouncement(messages: ChatMessage[]): TranscriptAnnouncement {
  const [announcement, setAnnouncement] = useState<TranscriptAnnouncement>({ text: "", sequence: 0 });
  const previous = useRef<{
    transcript: string;
    messageId: string;
    states: Map<string, AnnouncedToolState>;
    permissionPath: string | null;
  } | null>(null);
  useEffect(() => {
    const transcript = messages[0]?.id ?? "";
    const { messageId, states } = latestToolStates(messages);
    const pendingPermission = firstPendingPermission(messages);
    if (!previous.current || previous.current.transcript !== transcript) {
      previous.current = { transcript, messageId, states, permissionPath: pendingPermission?.path ?? null };
      setAnnouncement((current) => ({
        text: pendingPermission ? m.announcement_approval_required({ label: autoDir(pendingPermission.label) }) : "",
        sequence: current.sequence + 1,
      }));
      return;
    }
    const previousStates = previous.current.messageId === messageId ? previous.current.states : new Map<string, AnnouncedToolState>();
    const previousPermissionPath = previous.current.permissionPath;
    const changes = [...states].filter(([path, state]) => previousStates.get(path)?.status !== state.status);
    previous.current = { transcript, messageId, states, permissionPath: pendingPermission?.path ?? null };
    if (pendingPermission && pendingPermission.path !== previousPermissionPath) {
      setAnnouncement((current) => ({
        text: m.announcement_approval_required({ label: autoDir(pendingPermission.label) }),
        sequence: current.sequence + 1,
      }));
      return;
    }
    const turnStatus = changes.find(([, state]) => isTurnStatusPart(state.part))?.[1].part;
    if (turnStatus?.id === "turn-recovery") {
      const action = parseRecoveryAction(turnStatus.state?.input?.recoveryAction);
      setAnnouncement((current) => ({
        text: `${m.announcement_turn_incomplete()}${action ? ` ${action === "retry" ? m.announcement_retry_available() : m.announcement_continue_available()}` : ""}`,
        sequence: current.sequence + 1,
      }));
      return;
    }
    if (turnStatus?.id === "turn-retry") {
      setAnnouncement((current) => ({
        text: m.announcement_cli_retrying(),
        sequence: current.sequence + 1,
      }));
      return;
    }
    const failures = changes.filter(([, state]) => state.status === "error");
    if (failures.length > 0) {
      const labels = failures.slice(0, 2).map(([, state]) => toolActivity(state.part).label).join(", ");
      setAnnouncement((current) => ({
        text: failures.length === 1
          ? m.announcement_tool_failed({ labels })
          : m.announcement_tools_failed({ count: fmtNumber(failures.length), labels }),
        sequence: current.sequence + 1,
      }));
      return;
    }
    const running = changes.filter(([, state]) => state.status === "running");
    if (running.length > 0) {
      const part = running.at(-1)?.[1].part;
      setAnnouncement((current) => ({
        text: part ? activityInProgress(toolActivity(part)).label : m.announcement_running_tool(),
        sequence: current.sequence + 1,
      }));
      return;
    }
    if (changes.some(([, state]) => state.status === "completed")) {
      setAnnouncement((current) => ({ text: m.announcement_tool_completed(), sequence: current.sequence + 1 }));
    }
  }, [messages]);
  return announcement;
}

const TRANSCRIPT_ROW_SIZES_LIMIT = 5_000;

export type FocusedMessage = { sessionId: string; messageId: string; nonce: number; query?: string; partId?: string; spawnPartId?: string };

let handledFocusNonce: number | undefined;
let openedSearchNonce: number | undefined;
let handedOffSearchNonce: number | undefined;

const Transcript = memo(({
  messages: branch,
  scrollRef,
  scrollToEndRef,
  stickToBottom,
  onPinToBottom,
  allMessages,
  canFork,
  onFork,
  onSelectFork,
  busy,
  onOpenFile,
  onOpenRun,
  onOpenSpawnedSession,
  runExperimentName,
  onOpenExperiment,
  experimentName,
  onRespond,
  onOpenPlan,
  onOpenSubagent,
  recoveringTurnId,
  onRecover,
  failure,
  skills,
  delegates,
  onOpenDelegate,
  focusedMessageId,
  focusedPartId,
  focusNonce,
  searchQuery,
  programmaticScroll,
  highlightName,
  assistantLabel,
  onLeaveFeed,
  checkinFrom,
}: {
  messages: ChatMessage[];
  scrollRef: React.RefObject<HTMLDivElement | null>;
  scrollToEndRef: React.RefObject<(() => void) | null>;
  stickToBottom: React.RefObject<boolean>;
  onPinToBottom: () => void;
  allMessages: ChatMessage[];
  canFork: boolean;
  onFork: (messageId: string, text: string) => void;
  onSelectFork: (leafId: string) => void;
  busy: boolean;
  onOpenFile?: OpenTranscriptFile;
  onOpenRun?: OpenTranscriptTarget;
  onOpenSpawnedSession?: (sessionId: string) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onRespond?: (answer: RespondReq) => Promise<boolean>;
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
  onOpenSubagent?: OpenSubagent;
  recoveringTurnId?: string | null;
  onRecover?: (turnId: string, action: "retry" | "continue") => void;
  failure?: FailureActions;
  skills?: SkillInfo[];
  delegates: DelegateRow[];
  onOpenDelegate?: (sessionId: string) => void;
  focusedMessageId?: string | null;
  focusedPartId?: string;
  focusNonce?: number;
  searchQuery?: string;
  programmaticScroll: React.RefObject<number | null>;
  highlightName: string;
  assistantLabel: string;
  onLeaveFeed: (forward: boolean) => void;
  checkinFrom?: string | null;
}) => {
  const { transcriptRowSizes, transcriptDisclosures: disclosures } = useWorkspace();
  useLocale();
  const messages = useMemo(() => questionsInPlace(branch), [branch]);
  const focusedRowId = useMemo(() => {
    if (messages.some((message) => message.id === focusedMessageId)) return focusedMessageId;
    const card = branch.find((message) => message.id === focusedMessageId);
    return card && messages.find((message) => message.parts.includes(card.parts[0]))?.id;
  }, [branch, messages, focusedMessageId]);
  const replies = useMemo(() => questionReplies(messages), [messages]);
  const activePermissionId = firstPendingPermission(messages)?.id ?? null;
  const responseGroups = useRef<ChatMessage[][]>([]);
  const { visibleMessages, rowIds, checkinTimes } = useMemo(
    () => {
      responseGroups.current = groupResponseMessages(messages, responseGroups.current);
      const visible = responseGroups.current.filter((group) =>
        group.some((message) => messageHasVisibleContent(message, activePermissionId)));
      const times = new Map<string, number>();
      const promptIds = new Map<string, string>();
      const rows = visible.filter((group, index) => {
        const prompt = group[0];
        const isCheckin = Boolean(checkinFrom) && prompt.role === "user"
          && prompt.parts.some((part) => part.orx?.kind === "task" && part.orx.from === checkinFrom);
        const reply = index + 1 < visible.length && visible[index + 1][0].role === "assistant" ? visible[index + 1][0] : undefined;
        if (!isCheckin || !reply || !startsTurn(reply)) return true;
        times.set(reply.id, prompt.createdAt);
        promptIds.set(reply.id, prompt.id);
        return false;
      });
      return {
        visibleMessages: rows,
        rowIds: rows.map((group) => promptIds.get(group[0].id) ?? group[0].id),
        checkinTimes: times,
      };
    },
    [messages, activePermissionId, checkinFrom],
  );
  const delegatesByRow = useMemo(() => {
    const rows = new Map<number, DelegateRow[]>();
    for (const delegate of delegates) {
      const { session } = delegate;
      let index = -1;
      visibleMessages.forEach((group, row) => {
        if (group[0].createdAt <= session.createdAt) index = row;
      });
      if (index >= 0) rows.set(index, [...(rows.get(index) ?? []), delegate]);
    }
    return rows;
  }, [visibleMessages, delegates]);
  const positions = useMemo(() => {
    const bearers = visibleMessages.filter(
      (group) => group[0].role === "user" && !group[0].id.startsWith(LOCAL_PREFIX),
    );
    return forkPositions(allMessages, messages, bearers.map((group) => group[0]), (id) => id.startsWith(LOCAL_PREFIX));
  }, [messages, visibleMessages, allMessages]);
  const draftRows = useRef(new Set<string>());
  const [selectedRows, setSelectedRows] = useState<Set<string>>(() => new Set());
  const [focusedRow, setFocusedRow] = useState<string | null>(null);
  const [jumping, setJumping] = useState(false);
  const feedRef = useRef<HTMLDivElement>(null);
  const rowIndexes = useMemo(() => new Map(visibleMessages.flatMap((group, index) =>
    [rowIds[index], ...group.map((message) => message.id)].map((id) => [id, index] as const))), [visibleMessages, rowIds]);
  const targetIndex = focusedRowId ? rowIndexes.get(focusedRowId) : undefined;
  const getItemKey = useCallback((index: number) => rowIds[index], [rowIds]);
  const rangeExtractor = useCallback((range: VirtualRange) => {
    const indexes = new Set(defaultRangeExtractor(range));
    for (const id of [...selectedRows, ...(focusedRow ? [focusedRow] : [])]) {
      const index = rowIndexes.get(id);
      if (index !== undefined) indexes.add(index);
    }
    for (const id of draftRows.current) {
      const row = scrollRef.current?.querySelector(`[data-message-id="${CSS.escape(id)}"]`);
      const index = rowIndexes.get(id);
      if (index !== undefined && row?.querySelector("input, textarea, [contenteditable=true]")) indexes.add(index);
      else draftRows.current.delete(id);
    }
    if (jumping && targetIndex !== undefined) indexes.add(targetIndex);
    return [...indexes].sort((a, b) => a - b);
  }, [rowIndexes, focusedRow, selectedRows, jumping, targetIndex, scrollRef]);
  const estimates = useRef(new WeakMap<ChatMessage[], number>());
  const estimateSize = useCallback((index: number) => {
    const group = visibleMessages[index];
    const cached = estimates.current.get(group);
    if (cached !== undefined) return cached;
    const user = group[0].role === "user";
    const response = user ? null : splitResponseParts(group, false);
    const parts = response?.answer ?? group[0].parts;
    const text = parts.filter((part) => part.type === "text" || part.type === "steer").map((part) => part.text ?? "").join("\n");
    const width = scrollRef.current?.querySelector(".chat-thread-inner")?.clientWidth ?? 760;
    const columns = Math.max(20, Math.floor((width - 32) / 8));
    const lines = text.split("\n").reduce((total, line) => total + Math.max(1, Math.ceil(line.length / columns)), 0);

    const size = (user ? 56 : response?.work.length ? 72 : 32) + lines * 26;
    estimates.current.set(group, size);
    return size;
  }, [visibleMessages, scrollRef]);
  const [initialMeasurementsCache] = useState(() => rowIds.flatMap((rowId, index) => {
    const remembered = transcriptRowSizes.get(rowId);
    if (!remembered || remembered.width !== scrollRef.current?.offsetWidth) return [];
    const { size } = remembered;
    return [{ key: rowId, index, start: 0, end: size, size, lane: 0 }];
  }));
  const measuredWidths = useRef(new Map<string, number>());
  const transcriptColumn = scrollRef.current?.querySelector(".chat-thread-inner");
  const virtualizer = useVirtualizer({
    useFlushSync: false,
    count: visibleMessages.length,
    getScrollElement: () => scrollRef.current,
    getItemKey,
    estimateSize,
    directDomUpdates: true,
    directDomUpdatesMode: "position",
    scrollMargin: Number.parseFloat(transcriptColumn ? getComputedStyle(transcriptColumn).paddingTop : "0") || 0,
    initialMeasurementsCache,
    measureElement: (element, entry, instance) => {
      const id = element.getAttribute("data-message-id");
      if (id && (entry || !instance.itemSizeCache.has(id))) measuredWidths.current.set(id, instance.scrollElement?.offsetWidth ?? 0);
      return measureVirtualElement(element, entry, instance);
    },
    overscan: 4,
    initialRect: { width: scrollRef.current?.clientWidth ?? 0, height: scrollRef.current?.clientHeight ?? 0 },
    initialOffset: () => {
      const remembered = new Map(initialMeasurementsCache.map((item) => [item.key, item.size]));
      const estimated = rowIds.reduce((total, rowId, index) => total + (remembered.get(rowId) ?? estimateSize(index)), 0);
      return Math.max(0, estimated - (scrollRef.current?.clientHeight ?? 0));
    },
    anchorTo: stickToBottom.current ? "end" : "start",
    followOnAppend: true,
    scrollEndThreshold: 60,
    rangeExtractor,
    scrollToFn: (offset, options, instance) => {
      // virtual-core passes size corrections with the last scroll event's offset; apply them to the live scrollTop so a scroll since isn't undone.
      const element = instance.scrollElement;
      const target = options.adjustments === undefined ? offset : (element?.scrollTop ?? offset) + options.adjustments;
      const landing = element ? Math.max(0, Math.min(target, element.scrollHeight - element.clientHeight)) : target;
      programmaticScroll.current = element && Math.abs(landing - element.scrollTop) < 0.5 ? null : landing;
      elementScroll(target, { behavior: options.behavior }, instance);
    },
  });
  const setFeed = useCallback((node: HTMLDivElement | null) => { feedRef.current = node; virtualizer.containerRef(node); }, [virtualizer]);
  useLayoutEffect(() => {
    const scroll = () => virtualizer.scrollToOffset(scrollRef.current?.scrollHeight ?? 0);
    scrollToEndRef.current = scroll;
    onPinToBottom();
    return () => { scrollToEndRef.current = null; };
  }, [virtualizer, scrollToEndRef, onPinToBottom, scrollRef]);
  useLayoutEffect(() => () => {
    for (const [key, size] of virtualizer.itemSizeCache) {
      const id = String(key);
      const width = measuredWidths.current.get(id) ?? transcriptRowSizes.get(id)?.width;
      transcriptRowSizes.delete(id);
      if (width !== undefined) transcriptRowSizes.set(id, { size, width });
    }
    for (const id of transcriptRowSizes.keys()) {
      if (transcriptRowSizes.size <= TRANSCRIPT_ROW_SIZES_LIMIT) break;
      transcriptRowSizes.delete(id);
    }
  }, [virtualizer, transcriptRowSizes]);
  useEffect(() => {
    const retainSelection = () => {
      const selection = window.getSelection();
      const next = new Set<string>();
      if (selection && !selection.isCollapsed && selection.rangeCount) {
        const range = selection.getRangeAt(0);
        for (const row of scrollRef.current?.querySelectorAll<HTMLElement>("[data-message-id]") ?? []) {
          if (range.intersectsNode(row) && row.dataset.messageId) next.add(row.dataset.messageId);
        }
      }
      setSelectedRows((current) => current.size === next.size && [...next].every((id) => current.has(id)) ? current : next);
    };
    document.addEventListener("selectionchange", retainSelection);
    return () => document.removeEventListener("selectionchange", retainSelection);
  }, [scrollRef]);
  const [markedRowId, setMarkedRowId] = useState<string | null>(null);
  useLayoutEffect(() => {
    const scroll = scrollRef.current;
    const feed = feedRef.current;
    if (!scroll || !feed || targetIndex === undefined || focusNonce === undefined || handledFocusNonce === focusNonce) return;
    handledFocusNonce = focusNonce;
    const rowId = virtualizer.options.getItemKey(targetIndex);
    const selector = `[data-message-id="${CSS.escape(String(rowId))}"]`;
    const current = feed.querySelector<HTMLElement>(selector);
    const requestedPart = focusedPartId ? current?.querySelector(`[data-part-id="${CSS.escape(focusedPartId)}"]`) : null;
    if (!current || focusedPartId && (!requestedPart || requestedPart.closest("[inert], [aria-hidden=true]")) || Math.abs(current.getBoundingClientRect().top - scroll.getBoundingClientRect().top) > scroll.clientHeight * 2) feed.style.visibility = "hidden";
    stickToBottom.current = false;
    virtualizer.setOptions({ ...virtualizer.options, anchorTo: "start" });
    setMarkedRowId(String(rowId));
    setJumping(true);
    let frame = 0, stable = 0, attempts = 0;
    let observer: ResizeObserver | undefined;
    let stopped = false;
    const finish = () => { feed.style.visibility = ""; setJumping(false); };
    const cancel = () => { stopped = true; cancelAnimationFrame(frame); observer?.disconnect(); finish(); };
    const step = () => {
      if (stopped) return;
      const row = feed.querySelector<HTMLElement>(selector);
      if (!row) { if (attempts++ < 12) frame = requestAnimationFrame(step); else finish(); return; }
      virtualizer.resizeItem(targetIndex, row.getBoundingClientRect().height);
      const anchor = () => {
        const part = focusedPartId ? row.querySelector<HTMLElement>(`[data-part-id="${CSS.escape(focusedPartId)}"]`) : null;
        const range = searchQuery ? chatSearchRanges(part ?? row, searchQuery)[0] : undefined;
        return range?.getBoundingClientRect() ?? part?.getBoundingClientRect() ?? row.getBoundingClientRect();
      };
      const desired = Math.min(160, scroll.clientHeight / 3);
      const offset = Math.max(0, Math.min(scroll.scrollHeight - scroll.clientHeight, scroll.scrollTop + anchor().top - scroll.getBoundingClientRect().top - desired));
      const delta = offset - scroll.scrollTop;
      if (Math.abs(delta) > 0.5) { stable = 0; virtualizer.scrollToOffset(offset); }
      else stable++;
      if (stable < 2 && attempts++ < 12) { frame = requestAnimationFrame(step); return; }
      finish();
      if (!document.activeElement?.closest("[role=search]")) row.focus({ preventScroll: true });
      const anchoredAt = anchor().top - scroll.getBoundingClientRect().top;
      observer = new ResizeObserver(() => {
        const delta = anchor().top - scroll.getBoundingClientRect().top - anchoredAt;
        if (!stopped && !stickToBottom.current && Math.abs(delta) > 0.5) virtualizer.scrollToOffset(scroll.scrollTop + delta);
      });
      observer.observe(row);
    };
    frame = requestAnimationFrame(step);
    scroll.addEventListener("wheel", cancel, { passive: true });
    scroll.addEventListener("touchstart", cancel, { passive: true });
    scroll.addEventListener("pointerdown", cancel);
    scroll.addEventListener("keydown", cancel);
    return () => {
      cancel();
      scroll.removeEventListener("wheel", cancel);
      scroll.removeEventListener("touchstart", cancel);
      scroll.removeEventListener("pointerdown", cancel);
      scroll.removeEventListener("keydown", cancel);
    };
  }, [focusedRowId, focusedPartId, focusNonce, targetIndex, searchQuery, scrollRef, virtualizer, stickToBottom]);
  const virtualItems = virtualizer.getVirtualItems();
  useLayoutEffect(() => {
    if (!("highlights" in CSS) || typeof Highlight === "undefined") return;
    const row = focusedRowId ? feedRef.current?.querySelector<HTMLElement>("[data-search-target=true]") : null;
    if (!row || !searchQuery) { CSS.highlights.delete(highlightName); return; }
    const part = focusedPartId ? row.querySelector<HTMLElement>(`[data-part-id="${CSS.escape(focusedPartId)}"]`) : null;
    const highlight = new Highlight(...chatSearchRanges(part ?? row, searchQuery));
    CSS.highlights.set(highlightName, highlight);
    return () => { if (CSS.highlights.get(highlightName) === highlight) CSS.highlights.delete(highlightName); };
  }, [focusedRowId, focusedPartId, searchQuery, highlightName, virtualItems]);
  useEffect(() => {
    if (!markedRowId) return;
    const timer = window.setTimeout(() => setMarkedRowId(null), 1600);
    return () => window.clearTimeout(timer);
  }, [markedRowId]);
  useLayoutEffect(() => {
    const scroll = scrollRef.current;
    const row = focusedRow ? scroll?.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(focusedRow)}"]`) : null;
    if (!scroll || !row || row.contains(document.activeElement) || !scroll.contains(document.activeElement)) return;
    row.focus({ preventScroll: true });
    const viewport = scroll.getBoundingClientRect();
    const bounds = row.getBoundingClientRect();
    if (bounds.top >= viewport.top && bounds.bottom <= viewport.bottom) return;
    virtualizer.scrollToIndex(Number(row.dataset.index), { align: bounds.height > viewport.height ? "start" : "auto" });
  }, [focusedRow, scrollRef, virtualizer]);
  const activeMessage = messages.at(-1);
  const transcriptAnnouncement = useTranscriptAnnouncement(messages);
  const pendingTailTool = busy ? streamTailTool(messages) : null;
  const userLabel = m.chat_export_you();
  const headingPrefix = useId();
  let latestTurnRow = visibleMessages.length - 1;
  while (latestTurnRow > 0 && !visibleMessages[latestTurnRow].some(startsTurn)) latestTurnRow--;
  const latestCheckinId = [...checkinTimes.keys()].pop();
  return (
    <>
      <span className="sr-only" role="status" aria-live="polite">
        <span key={transcriptAnnouncement.sequence}>{transcriptAnnouncement.text}</span>
      </span>
      {/* The WAI-ARIA feed pattern: assistive technology moves focus between articles, and the virtualizer mounts around it. */}
      <div
        role="feed"
        aria-label={m.chat_messages_feed()}
        aria-busy={jumping}
        className="relative"
        ref={setFeed}
        onKeyDown={(event) => {
          const { target } = event;
          if (!(target instanceof HTMLElement) || target.isContentEditable || target.matches("input, textarea, select")) return;
          if (event.altKey || event.metaKey || event.shiftKey) return;
          if (event.ctrlKey && (event.key === "Home" || event.key === "End")) {
            event.preventDefault();
            onLeaveFeed(event.key === "End");
            return;
          }
          const step = event.ctrlKey ? 0 : event.key === "PageDown" ? 1 : event.key === "PageUp" ? -1 : 0;
          const article = target.closest<HTMLElement>("[role=article]");
          const nextIndex = Number(article?.dataset.index) + step;
          const next = step && article && nextIndex >= 0 && nextIndex < rowIds.length ? rowIds[nextIndex] : undefined;
          if (!next) return;
          event.preventDefault();
          setFocusedRow(next);
        }}
      >
      {virtualItems.map((item) => {
        const group = visibleMessages[item.index];
        const m = group[group.length - 1];
        const rowId = rowIds[item.index];
        const headingId = `${headingPrefix}${rowId}`;
        let expansionState = disclosures.get(rowId);
        if (!expansionState) { expansionState = new Map(); disclosures.set(rowId, expansionState); }
        const isTarget = rowId === focusedRowId || group.some((message) => message.id === focusedRowId);
        const checkinAt = checkinTimes.get(group[0].id);
        const answerText = isTarget && searchQuery && checkinAt === undefined ?splitResponseParts(group, false).answer.map((part) => part.text ?? "").join("\n").toLowerCase() : "";
        const revealWork = isTarget && (jumping || handledFocusNonce !== focusNonce) && ((focusedPartId && splitResponseParts(group, false).work.some((turn) => findPartById(turn.parts, focusedPartId)))
          || searchQuery && !searchQuery.toLowerCase().split(/\s+/u).every((term) => answerText.includes(term)));

        const recoveryDisabled = busy || recoveringTurnId !== null;
        const latest = item.index === latestTurnRow;
        return (
          <div
            key={rowId}
            role="article"
            tabIndex={0}
            aria-labelledby={headingId}
            aria-posinset={item.index + 1}
            aria-setsize={visibleMessages.length}
            data-index={item.index}
            data-message-id={rowId}
            data-search-target={isTarget || undefined}
            ref={virtualizer.measureElement}
            className={`absolute left-0 w-full isolate outline-none before:-z-10 before:pointer-events-none before:absolute before:-inset-x-2 before:-top-2 before:bottom-2 before:rounded-lg before:bg-highlight before:transition-opacity before:duration-700 motion-reduce:before:transition-none after:pointer-events-none after:absolute after:-inset-x-2 after:-top-2 after:bottom-2 after:rounded-lg focus-visible:after:outline-2 focus-visible:after:outline-focus ${rowId === markedRowId ? "before:opacity-60" : "before:opacity-0"}`}
            onClickCapture={(event) => {
              if (!(event.target instanceof Element) || !event.target.closest("[data-work-toggle]")) return;
              stickToBottom.current = false;
              virtualizer.setOptions({ ...virtualizer.options, anchorTo: "start" });
            }}
            onInputCapture={() => draftRows.current.add(rowId)}
            onFocusCapture={() => setFocusedRow(rowId)}
            onBlur={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget)) setFocusedRow((current) => current === rowId ? null : current);
            }}
          >
          {/* Bleeds to the pane edges: WebKit anchors a press beside an absolutely positioned row at the feed's first character. */}
          <div className="-mx-[100vw] px-[100vw] pb-4">
          {/* NVDA leaves article names unspoken by default, so a hidden heading names the author. A reply nests under its prompt. */}
          {group[0].role === "user"
            ? <h5 id={headingId} className="sr-only select-none">{userLabel}</h5>
            : <h6 id={headingId} className="sr-only select-none">{assistantLabel}</h6>}
          <DisclosureState value={expansionState}>
          <Message
            message={m}
            expansionState={expansionState}
            revealNonce={revealWork ? focusNonce : undefined}
            revealPartId={focusedPartId}
            checkinAt={checkinAt}
            latestCheckin={group[0].id === latestCheckinId}
            responseMessages={group}
            replies={replies}
            forkCount={positions.get(m.id)?.count}
            forkIndex={positions.get(m.id)?.index}
            forkPrevId={positions.get(m.id)?.prevId}
            forkNextId={positions.get(m.id)?.nextId}
            forkDisabled={!canFork}
            branchDisabled={busy}
            onFork={onFork}
            onSelectFork={onSelectFork}
            activePermissionId={activePermissionId}
            pendingTailToolId={pendingTailTool?.messageId === m.id ? pendingTailTool.toolId : null}
            onOpenFile={onOpenFile}
            onOpenRun={onOpenRun}
            onOpenSpawnedSession={onOpenSpawnedSession}
            runExperimentName={runExperimentName}
            onOpenExperiment={onOpenExperiment}
            experimentName={experimentName}
            onRespond={onRespond}
            onOpenPlan={onOpenPlan}
            onOpenSubagent={onOpenSubagent}
            busy={recoveryDisabled}
            recoveringTurnId={recoveringTurnId}
            onRecover={latest ? onRecover : undefined}
            failure={latest ? failure : undefined}
            skills={skills}
            predictTextTail={busy && m === activeMessage && m.role === "assistant"}
          />
          </DisclosureState>
          {onOpenDelegate && delegatesByRow.has(item.index) && (
            <div className="mt-3 flex flex-col gap-2">
              {delegatesByRow.get(item.index)?.map(({ session, status }) => (
                <DelegateCard key={session.id} session={session} status={status} onOpen={onOpenDelegate} />
              ))}
            </div>
          )}
          </div>
          </div>
        );
      })}
      </div>
    </>
  );
});

type SessionFilter = "active" | "archived" | "all";

type InboxChat = { machine: SidebarMachine | null; project: Project; session: ChatSession };

const SIDEBAR_GROUPINGS = ["projects", "inbox"] as const;

const WORKING_PLACES = ["above", "below", "bottom"] as const;

const matchesFilter = (filter: SessionFilter, archived: boolean) =>
  filter === "all" ? true : filter === "archived" ? archived : !archived;

const SESSION_FILTERS: { id: SessionFilter; label: () => string; railLabel: () => string }[] = [
  { id: "archived", label: m.chat_panel_archived, railLabel: m.chat_panel_archived },
  { id: "active", label: m.chat_panel_active, railLabel: m.chat_recents },
  { id: "all", label: m.chat_panel_all, railLabel: m.chat_all_sessions },
];

function SidebarViewMenu({
  value,
  onChange,
  grouping,
  onGroupingChange,
  workingPlace,
  onWorkingPlaceChange,
}: {
  value: SessionFilter;
  onChange: (next: SessionFilter) => void;
  grouping: SidebarGrouping;
  onGroupingChange: (next: SidebarGrouping) => void;
  workingPlace: WorkingPlace;
  onWorkingPlaceChange: (next: WorkingPlace) => void;
}) {
  const { open, setOpen, ref } = usePopover();
  return (
    <div className="rail-filter relative inline-flex" ref={ref}>
      <Tooltip interactive content={m.sidebar_customize_view()}>
        <IconButton size="small"
          className="rail-filter-btn text-subtext"
          active={grouping === "projects" && value !== "active"}
          aria-label={m.sidebar_customize_view()}
          onClick={() => setOpen((v) => !v)}
        >
          <SlidersHorizontal size={16} className="text-subtext" />
        </IconButton>
      </Tooltip>
      {open && (
        <div className="option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-40 p-1 [&.align-right]:start-auto [&.align-right]:end-0 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] [&.session-menu]:start-auto [&.session-menu]:end-1.5 [&.session-menu]:top-[calc(100%_-_2px)] [&.session-menu]:min-w-35 drop-down align-right">
          <div className={MENU_LABEL}>{m.sidebar_group_by()}</div>
          {SIDEBAR_GROUPINGS.map((mode) => (
            <MenuItem key={mode} onClick={() => { onGroupingChange(mode); setOpen(false); }}>
              <span>{mode === "projects" ? m.projects_home_projects() : m.sidebar_one_list()}</span>
              {grouping === mode && <Check size={14} />}
            </MenuItem>
          ))}
          <div className={MENU_SEPARATOR} />
          {grouping === "inbox" ? <>
            <div className={MENU_LABEL}>{m.sidebar_working_section()}</div>
            {WORKING_PLACES.map((place) => {
              const item = (
                <MenuItem key={place} onClick={() => { onWorkingPlaceChange(place); setOpen(false); }}>
                  <span>{place === "above" ? m.sidebar_working_above() : place === "below" ? m.sidebar_working_below() : m.sidebar_working_bottom()}</span>
                  {workingPlace === place && <Check size={14} />}
                </MenuItem>
              );
              return place === "bottom"
                ? <Tooltip key={place} interactive side="end" content={m.sidebar_working_bottom_hint()} className="flex w-full rounded-sm [&>*]:flex-1">{item}</Tooltip>
                : item;
            })}
          </> : <>
            <div className={MENU_LABEL}>{m.sidebar_filter()}</div>
            {SESSION_FILTERS.map((f) => (
              <MenuItem
                key={f.id}

                onClick={() => {
                  onChange(f.id);
                  setOpen(false);
                }}
              >
                <span>{f.label()}</span>
                {value === f.id && <Check size={14} />}
              </MenuItem>
            ))}
          </>}
        </div>
      )}
      <EscapeScope enabled={open} onEscape={() => setOpen(false)} />
    </div>
  );
}

const TITLE_REVEAL_CLEAR_MS = 1000;
const CARD_AIM_MS = 150;

type Point = { x: number; y: number };

interface CardHover {
  warmUntil: number;
  aim: { owner: string; until: number; stop: () => void } | null;
}

function inTriangle(p: Point, a: Point, b: Point, c: Point): boolean {
  const side = (u: Point, v: Point) => (v.x - u.x) * (p.y - u.y) - (v.y - u.y) * (p.x - u.x);
  const signs = [side(a, b), side(b, c), side(c, a)];
  return !(signs.some((sign) => sign < 0) && signs.some((sign) => sign > 0));
}

function TitleReveal({ title, animate }: { title: string; animate: boolean }) {
  if (!animate) return <>{title}</>;
  return <span className="title-reveal">{title}</span>;
}

function InboxStatus({ status, unread }: { status: ChatStatus; unread: boolean }) {
  const timed = status.kind === "running" || status.kind === "queued" || status.kind === "background" || (status.kind === "working" && status.since !== null);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), timed ? 1000 : 30_000);
    return () => window.clearInterval(timer);
  }, [timed]);

  const elapsed = "since" in status && status.since !== null ? fmtDuration(now - status.since) : "";
  const [icon, label, tone, tip] = (() => {
    switch (status.kind) {
      case "input":
        return [<HelpCircle key="icon" size={12} />, m.chat_status_input(), "text-accent-purple", null];
      case "swarm": {
        const swarmIcon = <SwarmIcon key="icon" size={13} live={status.running} />;
        if (status.running) {
          const left = status.endsAt !== null ? m.swarm_time_left({ time: formatRemainingMs(status.endsAt - now) }) : null;
          return [
            swarmIcon,
            left ? `${m.swarm_mode_label()} ${left}` : m.swarm_mode_label(),
            "text-accent-teal",
            null,
          ];
        }
        return [
          swarmIcon,
          m.swarm_mode_label(),
          unread ? "text-accent-teal" : "text-muted",
          timeAgo(status.since),
        ];
      }
      case "running":
        return [
          <FlaskConical key="icon" size={12} className="motion-safe:animate-[or-experiment-pulse_3s_ease-in-out_infinite]" />,
          m.chat_status_running({ duration: elapsed }), "text-accent-green",
          status.runs > 1 ? m.chat_status_experiments_running({ count: fmtNumber(status.runs) }) : m.chat_experiment_running(),
        ];
      case "queued":
        return [<Clock key="icon" size={12} />, m.chat_status_queued({ duration: elapsed }), "text-subtext", m.chat_status_waiting_compute()];
      case "working":
        return [<span key="icon" className="busy-dot" />, elapsed ? m.chat_status_working_for({ duration: elapsed }) : m.chat_status_working(), "text-subtext", null];
      case "background":
        return [
          <Hourglass key="icon" size={12} />, m.chat_status_background({ duration: elapsed }), "text-accent-blue",
          status.tasks > 1 ? m.chat_status_background_tasks({ count: fmtNumber(status.tasks) }) : m.chat_status_background_task(),
        ];
      case "limited":
        return [<Gauge key="icon" size={12} />, m.chat_status_limited(), "text-accent-amber", null];
      case "failed":
        return [<TriangleAlert key="icon" size={12} />, m.chat_status_failed(), "text-accent-red", status.error && cleanToolError(status.error)];
      case "done":
        return unread
          ? [<CircleCheck key="icon" size={12} />, m.chat_status_done(), "text-accent-green", timeAgo(status.since)]
          : [null, timeAgo(status.since), "text-muted", null];
    }
  })();
  const body = (
    <span className={`flex shrink-0 items-center gap-1.5 tabular-nums ${tone}`}>
      {icon && <span className="inline-flex size-3 items-center justify-center" aria-hidden="true">{icon}</span>}
      {label}
    </span>
  );
  return tip ? <Tooltip content={tip} className="shrink-0">{body}</Tooltip> : body;
}

function SessionRow({
  session,
  active,
  unread,
  busy,
  waiting,
  runs,
  swarm = null,
  leadRun = null,
  variant,
  revealTitle,
  onOpen,
  onRename,
  onSetArchived,
  onMarkBelowDone,
  onMoveToProject,
  onDelete,
  onProjectSettings,
  onOpenExperiment,
  modelName,
  project,
  projectName,
  machineName,
  harnessLogo,
  cardHover,
}: {
  session: ChatSession;
  project: Project;
  active: boolean;
  unread: boolean;
  busy: boolean;
  waiting: boolean;
  runs: readonly ShownRun[];
  swarm?: Swarm | null;
  leadRun?: ShownRun | null;
  variant: "list" | "inbox" | "done";
  revealTitle: number | undefined;
  onOpen: () => void;
  onRename: (title: string) => void;
  onSetArchived: (archived: boolean) => void;
  onMarkBelowDone?: () => void;
  onMoveToProject?: { label: string; run: () => void };
  onDelete: () => void;
  onProjectSettings: () => void;
  onOpenExperiment: (projectId: string, experimentId: string) => void;
  modelName: string | null;
  projectName?: string;
  machineName?: string;
  harnessLogo?: string;
  cardHover: React.RefObject<CardHover>;
}) {
  const workspace = useWorkspace();
  const router = useRouter();
  const preloadSession = () => {
    if (!machineName) {
      void router.preloadRoute({
        to: "/projects/$projectId/tasks/$sessionId",
        params: { projectId: session.projectId, sessionId: session.id },
      }).catch(() => {});
    } else {
      void workspace.queryClient.prefetchQuery(workspace.queries.getProjectUiStateQuery(session.projectId));
      void workspace.queryClient.prefetchQuery(workspace.queries.getChatMessagesQuery(session.id));
    }
  };
  const ref = useRef<HTMLDivElement>(null);
  const inbox = variant === "inbox";
  const plain = variant === "list";
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const open = menuAt !== null;
  const report = useQuery({ ...workspace.queries.getChatReportQuery(session.id), enabled: open, subscribed: open });
  const uiState = useMachineUiState(workspace);
  const runWatching = uiState?.runWatching;
  const statusOff = (report.data === null || report.data && !report.data.enabled)
    && runWatching !== false && !session.delegate && !session.sideParentSessionId;
  const runMark = sessionRunMark(runs, session.id);
  const runFlag = runMark === "waiting" || runMark === "flagged";
  const lead = inbox && leadRun && runModel({ item: leadRun, monitor: null, shown: false, agent: m.chat_the_agent(), now: Date.now(), nextRetryMs: null });
  const swarmDetailQuery = useQuery({
    ...workspace.queries.getSessionSwarmQuery(session.id),
    enabled: Boolean(inbox && swarm && swarm.status === "running"),
  });
  const openSwarmQuestionsCount = swarm?.status === "running" ? swarm.openOperatorQuestions ?? 0 : 0;
  const openSwarmQuestionsTip = openSwarmQuestionsCount > 0 ? questionsCountLabel(openSwarmQuestionsCount) : null;
  const openSwarmQuestionsBadge = openSwarmQuestionsTip ? (
    <span
      className="inline-flex shrink-0 items-center gap-0.5 font-medium tabular-nums text-ink-amber"
      title={openSwarmQuestionsTip}
    >
      <MessageCircleQuestion size={11} className="shrink-0 text-mark-amber" aria-hidden="true" />
      <span aria-hidden="true">{openSwarmQuestionsCount}</span>
      <span className="sr-only">{openSwarmQuestionsTip}</span>
    </span>
  ) : null;
  const swarmMiddle = useMemo(() => {
    if (!inbox || !swarm || swarm.status !== "running") return null;
    const detail = swarmDetailQuery.data;
    const backendRaw = swarm.config.computeBackend;
    const backendLabel = backendRaw === "k8s_job" || backendRaw === "k8s"
      ? "K8s"
      : backendRaw && backendRaw !== "local" && backendRaw !== "local_job"
        ? backendRaw.replace(/_job$/, "")
        : null;
    if (detail) {
      let activeRunCount = 0;
      let latestActiveSlug: string | null = null;
      for (const item of detail.shownRuns) {
        if (["done", "failed", "cancelled", "lost"].includes(item.run.status)) continue;
        activeRunCount += 1;
        latestActiveSlug ??= item.experimentSlug || item.experimentName || null;
      }
      let working = 0;
      let experimenting = 0;
      for (const member of detail.members) {
        if (member.busy) working += 1;
        else if (member.activeRuns > 0) experimenting += 1;
      }
      let headline: string | null = null;
      for (let i = detail.posts.length - 1; i >= 0; i -= 1) {
        const post = detail.posts[i];
        if (post.authorKind === "director" || post.meta?.kind === "steer") {
          headline = post.meta?.summary?.trim() || post.body.split("\n")[0]?.trim() || null;
          break;
        }
      }
      if (!headline) headline = latestActiveSlug;
      const expText = swarm.config.maxConcurrentRuns
        ? `${activeRunCount}/${swarm.config.maxConcurrentRuns}`
        : `${activeRunCount || experimenting}`;
      const expTip = [
        experimenting > 0 ? m.swarm_experimenting_count({ count: experimenting }) : null,
        backendLabel && swarm.config.maxConcurrentRuns
          ? `${activeRunCount}/${swarm.config.maxConcurrentRuns} ${backendLabel}`
          : null,
      ].filter(Boolean).join(" · ") || m.swarm_experimenting_count({ count: activeRunCount });
      return {
        working,
        workingTip: m.swarm_working_count({ count: working }),
        expText,
        expTip,
        headline,
      };
    }
    const totalAgents = (swarm.config.agents ?? []).reduce((sum, entry) => sum + entry.count, 0);
    return {
      working: totalAgents,
      workingTip: m.swarm_header_active({ count: totalAgents }),
      expText: swarm.config.maxConcurrentRuns ? `0/${swarm.config.maxConcurrentRuns}` : null,
      expTip: backendLabel ?? m.swarm_mode_label(),
      headline: null,
    };
  }, [inbox, swarm, swarmDetailQuery.data]);
  const title = session.title?.trim() || m.chat_untitled();
  const attention = runMark === "waiting" ? m.chat_run_needs_attention() : runMark === "flagged" ? m.chat_run_flagged() : waiting ? m.chat_panel_waiting_for_your_input() : null;
  const sessionDescription = `${title} · ${harnessLabel(session.harness, session.harnessName)}${modelName ? ` · ${modelName}` : ""}${machineName ? ` · ${machineName}` : ""}${attention ? ` · ${attention}` : ""}`;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const titleRef = useRef<HTMLSpanElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const cardId = useId();
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const [cardMotion, setCardMotion] = useState<"enter" | "warm" | "leave">("enter");
  const cardShown = anchor !== null && cardMotion !== "leave";
  const openTimer = useRef<number | undefined>(undefined);
  const closeTimer = useRef<number | undefined>(undefined);
  const pointerInside = useRef(false);
  const dismissed = useRef(false);

  useLayoutEffect(() => {
    const element = titleRef.current;
    if (!element) return;

    const measure = () => element.toggleAttribute("data-overflow", element.scrollWidth > element.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    if (element.firstElementChild) observer.observe(element.firstElementChild);
    return () => observer.disconnect();
  }, [title, editing, variant]);

  function closeCard() {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    setAnchor(null);
  }
  function showCard(motion: "enter" | "warm" = "enter") {
    if (editing || open || dismissed.current) return;
    window.clearTimeout(closeTimer.current);
    setCardMotion(motion);
    setAnchor(ref.current?.getBoundingClientRect() ?? null);
  }
  function fadeCard() {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    setCardMotion("leave");
    closeTimer.current = window.setTimeout(() => setAnchor(null), CARD_FADE_MS);
  }
  function keyboardHeld() {
    const focused = document.activeElement;
    return Boolean(focused?.matches(":focus-visible") && (focused === ref.current || cardRef.current?.contains(focused)));
  }
  function scheduleClose(grace = 150) {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    closeTimer.current = window.setTimeout(() => {
      if (!pointerInside.current && !keyboardHeld()) fadeCard();
    }, grace);
  }
  function aimAt(from: Point, card: DOMRect) {
    const edge: [Point, Point] = from.x <= card.left ? [{ x: card.left, y: card.top }, { x: card.left, y: card.bottom }]
      : from.x >= card.right ? [{ x: card.right, y: card.top }, { x: card.right, y: card.bottom }]
      : from.y <= card.top ? [{ x: card.left, y: card.top }, { x: card.right, y: card.top }]
      : [{ x: card.left, y: card.bottom }, { x: card.right, y: card.bottom }];
    const aim = {
      owner: session.id,
      until: 0,
      stop: () => {
        document.removeEventListener("mousemove", move);
        if (cardHover.current.aim === aim) cardHover.current.aim = null;
      },
    };
    const hold = () => {
      aim.until = Date.now() + CARD_AIM_MS;
      scheduleClose(CARD_AIM_MS);
    };
    const move = (event: MouseEvent) => {
      if (inTriangle({ x: event.clientX, y: event.clientY }, from, ...edge)) { hold(); return; }
      aim.stop();
      if (keyboardHeld()) return;
      if (event.target instanceof Element && event.target.closest(".session-row")) closeCard();
      else fadeCard();
    };
    cardHover.current.aim?.stop();
    cardHover.current.aim = aim;
    document.addEventListener("mousemove", move);
    hold();
  }
  const stopAim = useCallback(() => {
    if (cardHover.current.aim?.owner === session.id) cardHover.current.aim.stop();
  }, [cardHover, session.id]);
  useEffect(() => () => {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    stopAim();
  }, [stopAim]);
  useEffect(() => {
    if (!anchor) return;
    const update = (event: Event) => {
      if (event.target instanceof Node && cardRef.current?.contains(event.target)) return;
      const row = ref.current;
      const bounds = row?.getBoundingClientRect();
      const scrollContainer = row?.closest(".rail-body")?.getBoundingClientRect();
      if (!bounds || (scrollContainer && (bounds.bottom <= scrollContainer.top || bounds.top >= scrollContainer.bottom))) {
        if (cardRef.current?.contains(document.activeElement)) row?.focus();
        setAnchor(null);
      } else setAnchor(bounds);
    };
    window.addEventListener("resize", update);
    document.addEventListener("scroll", update, true);
    return () => {
      window.removeEventListener("resize", update);
      document.removeEventListener("scroll", update, true);
    };
  }, [anchor, ref]);

  function startEditing() {
    closeCard();
    setDraft(session.title?.trim() || "");
    setEditing(true);
  }
  function commit() {
    const next = draft.trim();
    setEditing(false);
    if (next && next !== (session.title?.trim() || "")) onRename(next);
  }

  useEffect(() => {
    if (editing) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [editing]);

  const flagMark = runFlag && !editing && (
    <Tooltip content={runMark === "waiting" ? m.chat_run_needs_attention() : m.chat_run_flagged()} className="shrink-0 text-ink-amber">
      <TriangleAlert size={14} aria-hidden="true" />
    </Tooltip>
  );

  const titleInput = (
    <input
      ref={inputRef}
      className={!plain
        ? "-my-1 -ms-1.5 h-6 min-w-0 flex-1 rounded-sm border border-focus-border bg-background ps-1.5 text-text outline-none [font:inherit]"
        : "session-title-input"}
      aria-label={m.chat_panel_session_title()}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onClick={(e) => e.stopPropagation()}
      onBlur={commit}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Enter") {
          e.preventDefault();
          commit();
        } else if (e.key === "Escape") {
          e.stopPropagation();
          e.preventDefault();
          setEditing(false);
        }
      }}
    />
  );

  return (
    <div
      ref={ref}
      role="button"
      tabIndex={0}
      data-sidebar-keyboard-row
      aria-label={sessionDescription}
      aria-describedby={cardShown ? cardId : undefined}
      onMouseEnter={() => {
        stopAim();
        pointerInside.current = true;
        dismissed.current = false;
        window.clearTimeout(closeTimer.current);
        if (!editing && !open) {
          preloadSession();
          const { queryClient, queries } = workspace;
          void queryClient.prefetchQuery(queries.getSessionExperimentsQuery(session.id));
          for (const { run } of runs) if (run.monitor) void queryClient.prefetchQuery(queries.getRunMonitorQuery(run.id));
          void queryClient.prefetchQuery(queries.getChatReportQuery(session.id));
          const settle = () => {
            const wait = (cardHover.current.aim?.until ?? 0) - Date.now();
            if (wait > 0) openTimer.current = window.setTimeout(settle, wait);
            else showCard("warm");
          };
          if (cardHover.current.aim) settle();
          else if (Date.now() < cardHover.current.warmUntil) showCard("warm");
          else openTimer.current = window.setTimeout(showCard, 350);
        }
      }}
      onMouseLeave={(event) => {
        const card = cardShown && cardRef.current?.getBoundingClientRect();
        if (cardShown) cardHover.current.warmUntil = Date.now() + 500;
        pointerInside.current = false;
        dismissed.current = false;
        if (card) aimAt({ x: event.clientX, y: event.clientY }, card);
        else scheduleClose();
      }}
      onFocus={(event) => {
        preloadSession();
        void workspace.queryClient.prefetchQuery(workspace.queries.getChatReportQuery(session.id));
        if (event.target === event.currentTarget && event.currentTarget.matches(":focus-visible")) showCard();
      }}
      onBlur={(event) => {
        if (!ref.current?.contains(event.relatedTarget) && !cardRef.current?.contains(event.relatedTarget)) dismissed.current = false;
        scheduleClose();
      }}
      className={`session-row relative flex items-center gap-2 w-full ${inbox ? `inbox ${lead || swarmMiddle ? "h-17.5" : "h-12.5"}` : variant === "done" ? "h-8" : "h-8.5"} text-start px-2.25 rounded-md text-sm text-text cursor-pointer select-none [&:hover:not(.active)]:bg-surface [&.active]:bg-panel [&.active]:font-medium [&_.session-dot:empty]:hidden [&_.session-dot]:w-4 [&_.session-dot]:inline-flex [&_.session-dot]:items-center [&_.session-dot]:justify-center [&_.session-dot]:shrink-0 [&_.session-title]:flex-1 [&_.session-title]:min-w-0 [&_.session-title]:overflow-hidden [&_.session-title[data-overflow]]:[mask-image:linear-gradient(to_right,black_calc(100%_-_16px),transparent)] [&_.session-title]:whitespace-nowrap [&_.session-menu-btn]:hidden [&_.session-menu-btn]:items-center [&_.session-menu-btn]:justify-center [&_.session-menu-btn]:size-6 [&_.session-menu-btn]:-mx-1 [&_.session-menu-btn]:rounded-sm [&_.session-menu-btn]:text-muted [&_.session-menu-btn]:shrink-0 [&_.session-menu-btn:hover]:text-text [&_.session-menu-btn:hover]:bg-panel [&:hover_.session-menu-btn]:inline-flex [&:focus-visible_.session-menu-btn]:inline-flex [&_.session-menu-btn:focus-within]:inline-flex [&.menu-open_.session-menu-btn]:inline-flex [&.card-open_.session-menu-btn]:inline-flex [&:hover_.session-dot]:hidden [&:focus-visible_.session-dot]:hidden [&:has(.session-menu-btn:focus-within)_.session-dot]:hidden [&.menu-open_.session-dot]:hidden [&_.busy-dot]:w-[7px] [&_.busy-dot]:h-[7px] [&_.busy-dot]:rounded-full [&_.busy-dot]:bg-accent-teal [&_.busy-dot]:animate-[or-pulse_1.2s_infinite] [&_.busy-dot]:shrink-0 [&_.unread-dot]:w-[7px] [&_.unread-dot]:h-[7px] [&_.unread-dot]:rounded-full [&_.unread-dot]:bg-accent-blue [&_.unread-dot]:shrink-0 [&_.busy-dot.waiting]:animate-none [&_.session-title-input]:absolute [&_.session-title-input]:inset-0 [&_.session-title-input]:size-full [&_.session-title-input]:py-0 [&_.session-title-input]:ps-0 [&_.session-title-input]:pe-[9px] [&_.session-title-input]:indent-[9px] [&_.session-title-input]:[font:inherit] [&_.session-title-input]:text-text [&_.session-title-input]:bg-background [&_.session-title-input]:border [&_.session-title-input]:border-focus-border [&_.session-title-input]:rounded-md [&_.session-title-input]:outline-none [&.editing]:bg-surface [&.editing]:cursor-default [&.editing_.session-menu-btn]:hidden [&.editing_.session-dot]:hidden [&_.session-done-btn]:hidden [&:hover_.session-done-btn]:inline-flex [&:focus-visible_.session-done-btn]:inline-flex [&_.session-done-btn:focus-visible]:inline-flex [&_.session-done-btn:focus-within]:inline-flex [&:has(.session-done-btn:focus-within)_.session-logo]:hidden [&.card-open_.session-done-btn]:inline-flex [&:has(.session-done-btn):hover_.session-logo]:hidden [&:has(.session-done-btn):focus-visible_.session-logo]:hidden [&:has(.session-done-btn:focus-visible)_.session-logo]:hidden [&.card-open:has(.session-done-btn)_.session-logo]:hidden [&.editing_.session-done-btn]:hidden ${active ? "active" : ""}  ${unread ? "unread" : ""}  ${open ? "menu-open" : ""} ${cardShown ? "card-open" : ""}  ${
        editing ? "editing" : ""
        }`}
      onContextMenu={(e) => {
        if (editing) return;
        e.preventDefault();
        closeCard();
        setMenuAt({ x: e.clientX, y: e.clientY });
      }}
      onClick={() => {
        if (editing) return;
        if (open) setMenuAt(null);
        else { closeCard(); onOpen(); }
      }}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "Tab" && !e.shiftKey && cardShown && cardRef.current) {
          e.preventDefault();
          cardRef.current.focus();
        } else if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          closeCard();
          if (open) setMenuAt(null);
          else onOpen();
        }
      }}
    >
      {variant === "done" ? <>
        <ProjectIconTile project={project} size="sm" />
        {editing ? titleInput : (
          <span ref={titleRef} className={`session-title ${runFlag ? "text-ink-amber" : unread ? "text-title-unread" : "text-title-read"}`} onDoubleClick={startEditing}>
            <span className="inline-block align-top"><TitleReveal key={revealTitle ?? "static"} title={title} animate={revealTitle !== undefined} /></span>
          </span>
        )}
        {flagMark}
        {!editing && <span className="session-logo shrink-0 text-xs tabular-nums text-muted">{timeAgo(session.updatedAt)}</span>}
        {!editing && (
          <Tooltip interactive content={m.chat_inbox_restore()} className="session-done-btn -my-1 -me-1 shrink-0">
            <button
              className="inline-flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-panel hover:text-text"
              aria-label={m.chat_inbox_restore()}
              onClick={(e) => {
                e.stopPropagation();
                closeCard();
                onSetArchived(false);
              }}
            >
              <Undo2 size={14} aria-hidden="true" />
            </button>
          </Tooltip>
        )}
      </> : editing && plain ? titleInput : inbox ? (
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="flex items-center gap-2">
            {editing ? titleInput : (
              <span ref={titleRef} className={`session-title ${runFlag ? "text-ink-amber" : unread || waiting ? "text-title-unread" : "text-title-read"}`} onDoubleClick={startEditing}>
                <span className="inline-block align-top"><TitleReveal key={revealTitle ?? "static"} title={title} animate={revealTitle !== undefined} /></span>
              </span>
            )}
            {flagMark}
            {!session.archived && !editing && (
              <button
                className="session-done-btn -my-1 -me-1 h-6 shrink-0 items-center gap-1 rounded-sm px-1.5 text-xs text-subtext hover:bg-panel hover:text-text"
                aria-label={m.chat_inbox_mark_done()}
                onClick={(e) => {
                  e.stopPropagation();
                  closeCard();
                  onSetArchived(true);
                }}
              >
                <Check size={12} aria-hidden="true" />
                {m.chat_inbox_done_action()}
              </button>
            )}
          </div>
          {lead ? (
            <div className={`flex h-4 min-w-0 items-center gap-1.5 text-xs ${lead.tone === "flag" ? "text-ink-amber" : "text-ink-subtext"}`}>
              {lead.tone !== "flag" && <span className="flex w-4 shrink-0 justify-center"><Mark tone={lead.tone} live={lead.live} label={lead.status} /></span>}
              <span dir="auto" className="min-w-0 flex-1 truncate"><Sentence text={cardSentence(lead)} tone={lead.tone} /></span>
              {openSwarmQuestionsBadge}
            </div>
          ) : swarmMiddle ? (
            <div className="flex h-4 min-w-0 items-center gap-2 text-xs tabular-nums text-ink-subtext">
              <span
                className="inline-flex shrink-0 items-center gap-0.5 text-subtext"
                title={swarmMiddle.workingTip}
              >
                <Zap size={11} className="shrink-0 text-accent-green" aria-hidden="true" />
                <span>{swarmMiddle.working}</span>
              </span>
              {swarmMiddle.expText && (
                <span
                  className="inline-flex shrink-0 items-center gap-0.5 text-subtext"
                  title={swarmMiddle.expTip}
                >
                  <FlaskConical size={11} className="shrink-0 text-accent-teal" aria-hidden="true" />
                  <span>{swarmMiddle.expText}</span>
                </span>
              )}
              {openSwarmQuestionsBadge}
              {swarmMiddle.headline && (
                <span className="min-w-0 truncate text-muted" title={swarmMiddle.headline}>
                  {swarmMiddle.headline}
                </span>
              )}
            </div>
          ) : null}
          <div className={`${lead || swarmMiddle ? "mt-0.5" : ""} flex items-center gap-2 text-xs text-subtext`}>
            <span className="flex min-w-0 flex-1 items-center gap-1.5">
              {machineName && (uiState?.machineIcon
                ? <Tooltip content={machineName} className="inline-flex shrink-0"><AgentIconTile icon={uiState.machineIcon} brand={initialsMark(machineName)} size="sm" fill /></Tooltip>
                : <span className="flex min-w-0 shrink items-center gap-1 text-muted">
                  <Server size={12} className="shrink-0" aria-hidden="true" />
                  <span dir="auto" className="truncate">{machineName}</span>
                </span>)}
              <ProjectIconTile project={project} size="sm" />
              {!project.unnamed && <span className="truncate">{projectName}</span>}
            </span>
            <InboxStatus status={chatStatus(session, busy, waiting, runs, swarm)} unread={unread} />
          </div>
        </div>
      ) : <>
        {project.unnamed && <ProjectIconTile project={project} size="sm" />}
        <span ref={titleRef} className={`session-title ${attention ? "text-ink-amber" : ""}`} onDoubleClick={startEditing}>
          <span className="inline-block align-top">
            <TitleReveal
              key={revealTitle ?? "static"}
              title={title}
              animate={revealTitle !== undefined}
            />
          </span>
        </span>
      </>}
      {plain && swarm && !editing && openSwarmQuestionsTip && (
        <Tooltip
          content={openSwarmQuestionsTip}
          className="inline-flex shrink-0 items-center gap-0.5 text-xs font-medium tabular-nums text-ink-amber"
        >
          <MessageCircleQuestion size={12} className="shrink-0 text-mark-amber" aria-hidden="true" />
          <span aria-hidden="true">{openSwarmQuestionsCount}</span>
          <span className="sr-only">{openSwarmQuestionsTip}</span>
        </Tooltip>
      )}
      {plain && swarm && !editing && (
        <Tooltip
          content={
            swarm.status === "running" && swarm.endsAt
              ? `${m.swarm_mode_label()} · ${m.swarm_time_left({ time: formatRemainingMs(swarm.endsAt - Date.now()) })}`
              : m.swarm_mode_label()
          }
          className={swarm.status === "running" ? "shrink-0 text-accent-teal" : "shrink-0 text-muted"}
        >
          <SwarmIcon size={13} live={swarm.status === "running"} />
        </Tooltip>
      )}
      {plain && !swarm && runMark === "running" && !editing && (
        <Tooltip content={m.chat_experiment_running()} className="shrink-0 text-accent-green">
          <FlaskConical size={14} className="motion-safe:animate-[or-experiment-pulse_3s_ease-in-out_infinite]" aria-label={m.chat_experiment_running()} />
        </Tooltip>
      )}
      {plain && flagMark}
      {plain && waiting && !editing && (
        <Tooltip content={m.chat_panel_waiting_for_your_input()} className="shrink-0 text-ink-amber">
          <HelpCircle size={14} aria-hidden="true" />
        </Tooltip>
      )}
      {plain && <span className="session-dot">
        {busy && !waiting ? (
          <span className="busy-dot" />
        ) : (
          unread && !waiting && <span className="unread-dot" />
        )}
      </span>}
      {plain && <Tooltip interactive content={m.chat_panel_session_options()} className="session-menu-btn">
        <button
          className="flex w-full h-full items-center justify-center"
          aria-label={m.chat_panel_session_options()}
          onClick={(e) => {
            e.stopPropagation();
            closeCard();
            const button = e.currentTarget.getBoundingClientRect();
            setMenuAt(open ? null : { x: button.left, y: button.bottom + 4 });
          }}
        >
          <MoreHorizontal size={14} />
        </button>
      </Tooltip>}
      {anchor && !open && !editing && (
        <SessionHoverCard
          session={session}
          runs={runs}
          motion={cardMotion}
          modelName={modelName}
          harnessLogo={harnessLogo}
          anchor={anchor}
          cardId={cardId}
          cardRef={cardRef}
          container={ref.current?.closest(".mobile-rail-dialog") ?? document.body}
          onOpenExperiment={(projectId, experimentId) => { closeCard(); onOpenExperiment(projectId, experimentId); }}
          onReturnToRow={() => ref.current?.focus()}
          onContinue={() => {
            closeCard();
            const next = ref.current?.querySelector<HTMLButtonElement>(".session-menu-btn button, .session-done-btn");
            if (next) next.focus();
            else ref.current?.focus();
          }}
        />
      )}
      {menuAt && (
        <SessionMenu
          at={menuAt}
          label={title}
          archiveLabel={!plain
            ? session.archived ? m.chat_inbox_restore() : m.chat_inbox_mark_done()
            : session.archived ? m.chat_unarchive() : m.chat_archive()}
          onClose={() => setMenuAt(null)}
          onRename={startEditing}
          onSetArchived={() => onSetArchived(!session.archived)}
          onMarkBelowDone={onMarkBelowDone}
          onMoveToProject={onMoveToProject}
          onProjectSettings={project.unnamed ? undefined : onProjectSettings}
          onTurnOnStatus={statusOff ? () => mutSetChatReportEnabled.run(workspace, session.id, true) : undefined}
          onDelete={onDelete}
        />
      )}
      <EscapeScope enabled={cardShown && !editing && !open} exclusive={false} onEscape={() => { dismissed.current = true; if (cardRef.current?.contains(document.activeElement)) ref.current?.focus(); fadeCard(); }} />
    </div>
  );
}

function SessionMenu({ at, label, archiveLabel, onClose, onRename, onSetArchived, onMarkBelowDone, onMoveToProject, onProjectSettings, onTurnOnStatus, onDelete }: {
  at: { x: number; y: number };
  label: string;
  archiveLabel: string;
  onClose: () => void;
  onRename: () => void;
  onSetArchived: () => void;
  onMarkBelowDone?: () => void;
  onMoveToProject?: { label: string; run: () => void };
  onProjectSettings?: () => void;
  onTurnOnStatus?: () => void;
  onDelete: () => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const item = <MenuItem size="compact" className="data-highlighted:bg-surface" />;
  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root open modal={false} onOpenChange={(open) => { if (!open) onClose(); }}>
        <Menu.Portal container={portalContainer}>
          <Menu.Positioner
            positionMethod="fixed"
            anchor={{ getBoundingClientRect: () => new DOMRect(at.x, at.y, 0, 0) }}
            side="bottom"
            align="start"
            collisionPadding={8}
            className="z-100"
          >
            <Menu.Popup
              aria-label={label}
              className="option-menu min-w-44 max-h-(--available-height) overflow-y-auto rounded-md border border-border bg-background p-1 shadow-menu outline-none"
              onClick={(event) => event.stopPropagation()}
              onContextMenu={(event) => event.preventDefault()}
            >
              <Menu.Item nativeButton render={item} onClick={onRename}>{m.chat_panel_rename()}</Menu.Item>
              {onMarkBelowDone && <Menu.Item nativeButton render={item} onClick={onMarkBelowDone}>{m.chat_inbox_mark_below_done()}</Menu.Item>}
              {onMoveToProject && <Menu.Item nativeButton render={item} onClick={onMoveToProject.run}>{onMoveToProject.label}</Menu.Item>}
              {onProjectSettings && <Menu.Item nativeButton render={item} onClick={onProjectSettings}>{m.sidebar_project_settings()}</Menu.Item>}
              {onTurnOnStatus && <Menu.Item nativeButton render={item} onClick={onTurnOnStatus}>{m.status_report_turn_on()}</Menu.Item>}
              <Menu.Separator className="my-1 border-t border-border" />
              <Menu.Item nativeButton render={<MenuItem size="compact" danger className="data-highlighted:bg-surface" />} onClick={onDelete}>{m.chat_delete_forever()}</Menu.Item>
              <Menu.Item nativeButton render={item} onClick={onSetArchived}>{archiveLabel}</Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </DirectionProvider>
  );
}

interface SidebarActions {
  toggleProjectCollapsed: (project: Project, machine: string | null) => void;
  pinProject: (project: Project, machine: string | null) => void;
  projectRemoved: (project: Project, machine: string | null) => void;
  newProjectChat: (project: Project, machine: string | null) => void;
  openProjectSettings: (project: Project, machine: string | null) => void;
  openSession: (session: ChatSession, project: Project, machine: string | null) => void;
  openExperiment: (session: ChatSession, projectId: string, experimentId: string, machine: string | null) => void;
  openChatProjectSettings: (project: Project, machine: string | null) => void;
  rename: (session: ChatSession, title: string, machine: string | null) => void;
  setArchived: (session: ChatSession, archived: boolean, working: boolean, machine: string | null) => void;
  markBelowDone: (session: ChatSession, machine: string | null) => void;
  markIdleDone: () => Promise<void>;
  moveToProject: (session: ChatSession, project: Project, machine: string | null) => void;
  remove: (session: ChatSession, machine: string | null) => void;
}

const RAIL_MOVE_MS = 380;
const railSettled = (layout: Map<string, { row: SidebarRow }>) => [...layout.values()].some(({ row }) => "session" in row);
const RAIL_FADE_MS = 180;
const RAIL_CURVE = [0.47, 0.44, 0, 1] as const;
const RAIL_EASE = `cubic-bezier(${RAIL_CURVE.join(", ")})`;

function railEase(t: number) {
  const [x1, y1, x2, y2] = RAIL_CURVE;
  const at = (a: number, b: number, s: number) => 3 * a * s * (1 - s) ** 2 + 3 * b * s ** 2 * (1 - s) + s ** 3;
  let low = 0;
  let high = 1;
  for (let i = 0; i < 24; i++) {
    const mid = (low + high) / 2;
    if (at(x1, x2, mid) < t) low = mid;
    else high = mid;
  }
  return at(y1, y2, (low + high) / 2);
}

const SidebarProjectCard = memo(({
  actions,
  project,
  machine = null,
  ...card
}: Omit<React.ComponentProps<typeof ProjectInfoCard>, "onToggleCollapsed" | "onPin" | "onRemoved" | "onNewChat" | "onOpenSettings"> & {
  actions: React.RefObject<SidebarActions>;
  machine?: string | null;
}) => {
  useLocale();
  return (
    <ProjectInfoCard
      {...card}
      project={project}
      onToggleCollapsed={() => actions.current.toggleProjectCollapsed(project, machine)}
      onPin={() => actions.current.pinProject(project, machine)}
      onRemoved={() => actions.current.projectRemoved(project, machine)}
      onNewChat={() => actions.current.newProjectChat(project, machine)}
      onOpenSettings={() => actions.current.openProjectSettings(project, machine)}
    />
  );
});

function MachineStatusRow({ index, machine, error }: { index: number; machine: SidebarMachine; error: string }) {
  const name = useMachines().machineName(machine.host ?? "local");
  return (
    <div data-index={index} className="flex h-8.5 items-center gap-2 rounded-md px-2.25 text-sm text-subtext">
      <MachineIcon workspace={machine.workspace} host={name} size="xs" fallback={<Server size={14} className="shrink-0" aria-hidden="true" />} />
      <span dir="auto" className="min-w-0 truncate text-text">{name}</span>
      <Tooltip content={error} className="min-w-0 truncate text-xs">{m.sidebar_machine_chats_unavailable()}</Tooltip>
      <span className="flex-1" />
      <Button size="small" className="shrink-0" onClick={machine.retry}>{m.app_retry()}</Button>
    </div>
  );
}

const retryList = (query: { isFetchNextPageError: boolean; fetchNextPage: () => Promise<unknown>; refetch: () => Promise<unknown> }) => {
  void (query.isFetchNextPageError ? query.fetchNextPage() : query.refetch());
};

const projectSettingsLocation = (projectId: string) => `/projects/${encodeURIComponent(projectId)}/settings/project`;

const SidebarSessionRow = memo(({
  actions,
  project,
  markBelowDone,
  machine,
  ...row
}: Omit<React.ComponentProps<typeof SessionRow>, "onOpen" | "onOpenExperiment" | "onRename" | "onSetArchived" | "onMarkBelowDone" | "onMoveToProject" | "onDelete" | "onProjectSettings" | "unread" | "modelName" | "harnessLogo"> & {
  actions: React.RefObject<SidebarActions>;
  project: Project;
  markBelowDone: boolean;
  machine: string | null;
}) => {
  useLocale();
  const { session } = row;
  const { unread, queries } = useWorkspace();
  const subscribeUnread = useCallback((listener: () => void) => unread.subscribe(listener), [unread]);
  const unreadIds = useSyncExternalStore(subscribeUnread, unread.get, unread.get);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(queries.getHarnessesQuery());
  const modelName = useModelName();
  const harness = sessionAcpHarness(session, selectionHarness(harnesses, session));
  const model = harness?.models.find((entry) => entry.id === session.model);
  const working = row.variant !== "list" && chatStatusWorking(chatStatus(session, row.busy, row.waiting, row.runs, row.swarm));
  return (
    <SessionRow
      {...row}
      project={project}
      unread={unreadIds.has(session.id)}
      harnessLogo={harness?.logo}
      modelName={modelName(session) ?? (model ? harnessModelLabel(model) : session.model)}
      onOpen={() => actions.current.openSession(session, project, machine)}
      onOpenExperiment={(projectId, experimentId) => actions.current.openExperiment(session, projectId, experimentId, machine)}
      onRename={(title) => actions.current.rename(session, title, machine)}
      onSetArchived={(archived) => actions.current.setArchived(session, archived, working, machine)}
      onMarkBelowDone={markBelowDone ? () => actions.current.markBelowDone(session, machine) : undefined}
      onMoveToProject={session.pendingProject ? undefined : {
        label: project.scratch ? m.create_project_menu() : m.create_project_move_menu(),
        run: () => actions.current.moveToProject(session, project, machine),
      }}
      onDelete={() => actions.current.remove(session, machine)}
      onProjectSettings={() => actions.current.openChatProjectSettings(project, machine)}
    />
  );
});

const STARTER_ICONS = [BookOpen, Search, SquareTerminal, FlaskConical];
const blankStarterPrompts = (): StarterPrompt[] => [
  { title: m.chat_panel_starter_blank_1_title(), prompt: m.chat_panel_starter_blank_1_prompt() },
  { title: m.chat_panel_starter_blank_2_title(), prompt: m.chat_panel_starter_blank_2_prompt() },
  { title: m.chat_panel_starter_blank_3_title(), prompt: m.chat_panel_starter_blank_3_prompt() },
  { title: m.chat_panel_starter_blank_4_title(), prompt: m.chat_panel_starter_blank_4_prompt() },
];
const STARTER_TONES = [
  { box: "border-accent-blue/45", icon: "text-accent-blue" },
  { box: "border-accent-green/45", icon: "text-accent-green" },
  { box: "border-accent-amber/45", icon: "text-accent-amber" },
  { box: "border-accent-purple/45", icon: "text-accent-purple" },
];
const STARTER_GRID_CLASS =
  "mt-7 grid w-full max-w-readable grid-cols-1 gap-3 sm:grid-cols-2";

const isEmptyMedia = (file: File) =>
  file.size === 0 && (isPictureType(file.type) || isVideoType(file.type, file.name) || isAudioType(file.type, file.name) || isPdfType(file.type, file.name));

export function ChatPanel({
  projectId,
  projectName,
  contentLoading = false,
  contentError = null,
  onRetryContent,
  railHeader,
  railWidth,
  onResizeRail,
  railOpen,
  mobileRail = false,
  onCloseMobileRail,
  contentInert = false,
  onShowRail,
  onImportProject,
  mainView,
  onSelectMainView,
  onOpenFile,
  onOpenRun,
  onOpenRunPage,
  runExperimentName,
  chatInfo,
  onOpenMessage,
  onOpenSearchHit,
  onClearSearch,
  focusedMessage,
  onOpenExperiment,
  experimentName,
  onOpenPlan,
  onOpenSubagent,
  runtime,
  composerFocusNonce = 0,
  find,
  activeSessionId,
  onActiveSessionChange,
  preferredAgent,
  onPreferredAgentChange,
  embedded = false,
  lockAgentSettings = false,
  hidePermissions = false,
  hideDelete = false,
  confirmStop = false,
  composerLeading,
  composerTop,
  swarmQuestions,
  sideParentSessionId,
  onOpenSideChat,
  onLaunchSwarm,
  onSwarmStarted,
  pendingSwarmSourceSessionId,
  onOpenDelegate,
  onRunSetup,
  children,
}: {
  projectId: string;
  projectName: string;
  contentLoading?: boolean;
  contentError?: string | null;
  onRetryContent?: () => void;
  railHeader?: React.ReactNode;
  railWidth?: number;
  onResizeRail?: (event: React.PointerEvent) => void;
  railOpen: boolean;
  mobileRail?: boolean;
  onCloseMobileRail?: () => void;
  contentInert?: boolean;
  onShowRail: () => void;
  onImportProject?: (draft: string) => void;
  onRunSetup?: (command: string, path: string) => void;
  mainView: "chat" | SettingsTab;
  onSelectMainView: (view: "chat" | SettingsTab) => void;
  onOpenFile?: (
    path: string,
    sessionId: string | undefined,
    line: number | undefined,
    exp: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  onOpenRun?: (runId: string, intent: TabOpenIntent, seek?: LogSeek) => void;
  onOpenRunPage?: (run: Run, intent: TabOpenIntent) => void;
  runExperimentName?: (runId: string) => string;
  chatInfo?: ChatLinks["chat"];
  onOpenMessage?: (cited: string) => void;
  focusedMessage?: FocusedMessage | null;
  onOpenSearchHit: (hit: SearchHit, query: string) => void;
  onClearSearch: () => void;
  onOpenExperiment?: OpenTranscriptTarget;
  experimentName?: (experimentId: string) => string;
  onOpenPlan?: (
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent,
  ) => void;
  onOpenSubagent?: (
    sessionId: string,
    spawnPartId: string,
    label: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  runtime: RuntimeInfo;
  composerFocusNonce?: number;
  find?: readonly [number | null, Dispatch<SetStateAction<number | null>>];
  activeSessionId: string | null;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void;
  preferredAgent: ModelSelection | null;
  onPreferredAgentChange: (selection: ModelSelection) => Promise<void>;
  embedded?: boolean;
  lockAgentSettings?: boolean;
  hidePermissions?: boolean;
  hideDelete?: boolean;
  confirmStop?: boolean;
  composerLeading?: React.ReactNode;
  composerTop?: React.ReactNode;
  swarmQuestions?: {
    swarmId: string;
    paused?: boolean;
    questions: SwarmQuestion[];
    members: SwarmMember[];
    hidden: boolean;
    focusId?: string | null;
    focusNonce?: number;
    onHide?: () => void;
    onInspectMember?: (member: SwarmMember) => void;
  } | null;
  sideParentSessionId?: string;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  onLaunchSwarm?: (request: SwarmLaunchRequest) => void;
  onSwarmStarted?: (detail: SwarmDetail) => void;
  pendingSwarmSourceSessionId?: string | null;
  onOpenDelegate?: (sessionId: string) => void;
  children?: React.ReactNode;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const { showCustomDialog, showConfirmDialog } = useWorkspace().dialogs;

  const { captureUiEvent, sendChatMessage, uploadChatAttachment, getChatSubmission, getChatSession, patchChatSession } = useWorkspace().api;
  const {
    listProjectsQuery,
    listProjectActivityQuery,
    listChatSessionsQuery,
    listSidebarChatSessionsQuery,
    listChatShownRunsQuery,
    listProjectSwarmsQuery,
    getHarnessesQuery,
    getUiStateQuery,
    getSkillsQuery,
    getHarnessSetupCommandsQuery,
    getCodeTreeQuery,
    getChatMessagesQuery,
    getProjectStarterPromptsQuery,
    citedMessageQuery,
    getUsageQuery,
  } = useWorkspace().queries;
  const machineSelection = useMachines();
  const { owner } = machineSelection;
  const { setScopedQueryData, queryClient, isCurrentScope, deletedSessionIds } = useWorkspace();
  const workspace = useWorkspace();
  const router = useRouter();
  const preloadSettingsTab = useCallback((tab: SettingsTab) => {
    void router.preloadRoute({
      to: "/projects/$projectId/settings/$tab",
      params: { projectId, tab },
    }).catch(() => {});
  }, [router, projectId]);
  const preloadSettings = useCallback(() => preloadSettingsTab("settings"), [preloadSettingsTab]);
  const { useChatState, serialize: queueSessionMutation } = workspace.chat;
  const patchSession = (session: Pick<ChatSession, "id" | "projectId">, changes: ChatSessionPatch) =>
    mutPatchChatSession.runAsHeadlessPromise(workspace, session, changes, {});
  const agentSwitch = useMutate(mutPatchChatSession);
  const switchingAgent = agentSwitch.isOptimisticData;
  const { composers } = useWorkspace();
  const { composerStashes, mountedComposers } = composers;
  const { onChatEvent } = useWorkspace().events;
  const { removeSession: removeCachedSession } = useWorkspace().invalidation;

  const navigate = useNavigate();
  const { data: sidebarProjects = [], isSuccess: projectsLoaded } = useQuery({ ...listProjectsQuery(), enabled: !embedded });
  const { data: projectActivity = [] } = useQuery({ ...listProjectActivityQuery(), enabled: !embedded });
  const [groupingChosen, setGroupingChosen] = useState(() => {
    try {
      const stored = localStorage.getItem("sidebar-grouping");
      if (stored && stored !== "projects" && !localStorage.getItem("sidebar-inbox-intro")) localStorage.setItem("sidebar-inbox-intro", "seen");
      return stored !== null;
    } catch { return true; }
  });
  const [storedSidebarGrouping, setSidebarGrouping] = useSidebarGrouping();
  const sidebarGrouping: SidebarGrouping = groupingChosen || hasStoredSidebarGrouping() ? storedSidebarGrouping : "projects";
  const [workingPlace, setWorkingPlace] = useWorkingPlace();
  const [collapsedInbox, setCollapsedInbox] = useState<string[]>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem("sidebar-inbox-collapsed") ?? '["done"]');
      return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
    } catch { return []; }
  });
  const machineSuffix = runtime.kind === "ssh" ? `:${encodeURIComponent(runtime.session.host)}` : "";
  const pinnedProjectsKey = `sidebar-pinned-projects${machineSuffix}`;
  const collapsedProjectsKey = `sidebar-collapsed-projects${machineSuffix}`;
  const filteredProjectKey = `sidebar-project-filter${machineSuffix}`;
  const [filteredProjectId, setFilteredProjectId] = useState<string | null>(() => {
    try { return localStorage.getItem(filteredProjectKey) || null; }
    catch { return null; }
  });
  const [pinnedProjects, setPinnedProjects] = useState<string[]>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem(pinnedProjectsKey) ?? "[]");
      return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
    } catch { return []; }
  });
  const [collapsedProjects, setCollapsedProjects] = useState<string[]>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem(collapsedProjectsKey) ?? "[]");
      return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
    } catch { return []; }
  });
  const [sessionFilter, setSessionFilter] = useState<SessionFilter>("active");
  const [sidebarExpandedAll, setSidebarExpandedAll] = useState(false);
  const railBodyRef = useRef<HTMLDivElement>(null);
  const cardHover = useRef<CardHover>({ warmUntil: 0, aim: null });
  const [railHeight, setRailHeight] = useState(0);
  const [focusedSidebarRow, setFocusedSidebarRow] = useState<string | null>(null);
  const [chatLimits, setChatLimits] = useState<Record<string, number>>({});
  const sidebarExpanded = sidebarExpandedAll || Object.keys(chatLimits).length > 0;
  const setRailBody = useCallback((body: HTMLDivElement | null) => {
    railBodyRef.current = body;
    if (!body || embedded) return;
    const resize = () => setRailHeight(body.clientHeight);
    const observer = new ResizeObserver(resize);
    observer.observe(body);
    resize();
    return () => { observer.disconnect(); railBodyRef.current = null; };
  }, [embedded]);
  const recentActivity = new Map(projectActivity.map((activity) => [activity.projectId, activity.lastActivityAt]));
  const byRecency = (a: Project, b: Project) => Math.max(recentActivity.get(b.id) ?? 0, b.updatedAt) - Math.max(recentActivity.get(a.id) ?? 0, a.updatedAt);
  const currentProject = sidebarProjects.find((project) => project.id === projectId);
  const chatCounts = new Map(projectActivity.map((activity) => [activity.projectId, activity.totalAgents]));
  const unnamedProjects = sidebarProjects.filter((project) => project.unnamed && (project.id === projectId || chatCounts.get(project.id))).sort(byRecency);
  const sortedProjects = sidebarProjects.filter((project) => !project.unnamed)
    .sort((a, b) => Number(pinnedProjects.includes(b.id)) - Number(pinnedProjects.includes(a.id)) || byRecency(a, b));
  const ownMachineKey = runtime.kind === "ssh" ? runtime.session.host : "local";
  const ownMachineVisible = !machineSelection.canSwitch || machineSelection.isMachineVisible(ownMachineKey);
  const filteredProject = ownMachineVisible ? sortedProjects.find((project) => project.id === filteredProjectId) ?? null : null;
  const selectProjectFilter = useCallback((next: string | null) => {
    setFilteredProjectId(next);
    try {
      if (next) localStorage.setItem(filteredProjectKey, next);
      else localStorage.removeItem(filteredProjectKey);
    } catch {}
    setSidebarExpandedAll(false);
    setChatLimits({});
    if (railBodyRef.current) railBodyRef.current.scrollTop = 0;
  }, [filteredProjectKey]);
  const groupedHosts = !embedded && !filteredProject && sidebarGrouping === "projects" && machineSelection.canSwitch
    ? [...new Set([...machineSelection.hosts, ...machineSelection.sessions.map((session) => session.host)])]
      .filter(machineSelection.isMachineVisible)
    : [];
  const hasGroupedHosts = groupedHosts.length > 0;
  const candidateLimit = sidebarGrouping !== "projects" || sidebarExpanded
    ? sortedProjects.length : Math.max(1, Math.ceil(railHeight / 36));
  let shownProjects = filteredProject ? [filteredProject] : sortedProjects.slice(0, candidateLimit);
  if (!filteredProject && currentProject && !currentProject.unnamed && !shownProjects.includes(currentProject)) {
    shownProjects = [...shownProjects.slice(0, candidateLimit - 1), currentProject];
  }
  const unnamedLimit = chatLimits[UNNAMED_GROUP] ?? 6;
  const shownUnnamed = unnamedProjects.slice(0, unnamedLimit);
  if (currentProject?.unnamed && !shownUnnamed.includes(currentProject)) shownUnnamed.push(currentProject);
  const allMachineKeys = machineSelection.canSwitch ? ["local", ...machineSelection.hosts] : [ownMachineKey];
  const allMachinesHidden = machineSelection.canSwitch && allMachineKeys.every((key) => !machineSelection.isMachineVisible(key));

  const allOtherMachines = !embedded
    ? machineSelection.machines.filter((machine) => machine.workspace !== workspace)
    : [];
  const allOtherReachable = allOtherMachines.map((machine) => !machine.session || usable(machine.session.status));
  const allOtherProjects = useQueries({
    queries: allOtherMachines.map((machine, index) => ({
      ...machine.workspace.queries.listProjectsQuery(),
      enabled: allOtherReachable[index],
    })),
  });
  const allOtherActivity = useQueries({
    queries: allOtherMachines.map((machine, index) => ({
      ...machine.workspace.queries.listProjectActivityQuery(),
      enabled: allOtherReachable[index] && (sidebarGrouping === "projects" || !activeSessionId),
    })),
  });
  const allOtherShownRuns = useQueries({
    queries: allOtherMachines.map((machine, index) => ({
      ...machine.workspace.queries.listChatShownRunsQuery(),
      enabled: allOtherReachable[index] && (sidebarGrouping === "inbox" || hasGroupedHosts),
    })),
  });

  const visibleOtherIndexes = !embedded && !filteredProject
    ? allOtherMachines.flatMap((machine, index) => {
        const key = machine.session ? machine.session.host : "local";
        return !machineSelection.canSwitch || machineSelection.isMachineVisible(key) ? [index] : [];
      })
    : [];
  const otherMachines = sidebarGrouping === "inbox"
    ? visibleOtherIndexes.map((index) => allOtherMachines[index])
    : [];
  const reachable = sidebarGrouping === "inbox"
    ? visibleOtherIndexes.map((index) => allOtherReachable[index])
    : [];
  const listReachable = (index: number) => index === 0 ? ownMachineVisible : reachable[index - 1];
  const swarmProjectIds = useMemo(
    () => (embedded ? [] : Array.from(new Set([projectId, ...sidebarProjects.map((project) => project.id)]))),
    [embedded, projectId, sidebarProjects],
  );
  const projectSwarmsQueries = useQueries({
    queries: swarmProjectIds.map((id) => ({
      ...listProjectSwarmsQuery(id),
      enabled: !embedded,
    })),
  });
  const swarmsBySession = useMemo(() => {
    const map = new Map<string, Swarm>();
    for (const query of projectSwarmsQueries) {
      for (const item of query.data ?? []) {
        map.set(item.sessionId, item);
      }
    }
    return map;
  }, [projectSwarmsQueries]);
  const railActiveId = useMemo(() => {
    for (const swarm of swarmsBySession.values()) if (swarm.companionSessionId === activeSessionId) return swarm.sessionId;
    return activeSessionId;
  }, [swarmsBySession, activeSessionId]);
  const openLists = useSidebarLists([
    { workspace, enabled: !embedded && sidebarGrouping !== "projects" && !filteredProject && ownMachineVisible },
    ...otherMachines.map((machine, index) => ({ workspace: machine.workspace, enabled: reachable[index] })),
  ], "active");
  const flatSessions = openLists[0];
  useEffect(() => {
    if (groupingChosen || !projectsLoaded) return;
    const returning = sidebarProjects.some((project) => project.createdAt < Date.now() - 24 * 60 * 60 * 1000);
    const grouping = returning ? "projects" : "inbox";
    setSidebarGrouping(grouping);
    setGroupingChosen(true);
  }, [groupingChosen, projectsLoaded, sidebarProjects, setSidebarGrouping]);
  const doneExpanded = sidebarGrouping === "inbox" && !collapsedInbox.includes("done");
  const doneLists = useSidebarLists([workspace, ...otherMachines.map((machine) => machine.workspace)].map((listed, index) => ({
    workspace: listed,
    enabled: !embedded && sidebarGrouping === "inbox" && !filteredProject && listReachable(index) && (doneExpanded || openLists[index].isSuccess && !openLists[index].data.pages.at(0)?.totals),
  })), "archived");
  const sidebarMachines = visibleOtherIndexes.map((otherIndex, index): SidebarMachine => {
    const machine = allOtherMachines[otherIndex];
    const list = sidebarGrouping === "inbox" ? openLists[index + 1] : null;
    const done = sidebarGrouping === "inbox" ? doneLists[index + 1] : null;
    const failed = list?.error ?? done?.error ?? allOtherProjects[otherIndex].error;
    return {
      id: machine.id,
      workspace: machine.workspace,
      host: machine.session?.host ?? null,
      status: machine.session?.status ?? null,
      projects: allOtherProjects[otherIndex].data ?? EMPTY_PROJECTS,
      runsBySession: runsBySessionOf(allOtherShownRuns[otherIndex].data?.runs ?? EMPTY_RUNS),
      error: failed?.message ?? null,
      retry: () => {
        if (list) retryList(list);
        if (done?.error) retryList(done);
        void allOtherProjects[otherIndex].refetch();
      },
    };
  });
  const otherProjectEntries = sidebarGrouping === "projects"
    ? sidebarMachines.flatMap((machine, index) => {
        const otherIndex = visibleOtherIndexes[index];
        if (!allOtherReachable[otherIndex]) return [];
        const activity = allOtherActivity[otherIndex].data ?? [];
        const byOtherRecency = (a: Project, b: Project) => {
          const map = new Map(activity.map((row) => [row.projectId, row.lastActivityAt]));
          return Math.max(map.get(b.id) ?? 0, b.updatedAt) - Math.max(map.get(a.id) ?? 0, a.updatedAt);
        };
        const counts = new Map(activity.map((row) => [row.projectId, row.totalAgents]));
        const unnamed = machine.projects.filter((project) => project.unnamed && counts.get(project.id)).sort(byOtherRecency).slice(0, unnamedLimit);
        const pinned = (project: Project) => Number(pinnedProjects.includes(`${machine.id}\0${project.id}`));
        const named = machine.projects.filter((project) => !project.unnamed).sort((a, b) => pinned(b) - pinned(a) || byOtherRecency(a, b));
        return [...unnamed, ...named].map((project) => ({ machine, project }));
      })
    : [];
  const ownProjectEntries = filteredProject
    ? [{ machine: null as SidebarMachine | null, project: filteredProject }]
    : sidebarGrouping === "projects" && ownMachineVisible
      ? [...shownUnnamed, ...shownProjects].map((project) => ({ machine: null as SidebarMachine | null, project }))
      : [];
  const queriedProjectEntries = [...ownProjectEntries, ...otherProjectEntries];
  const projectSessionsQueries = useQueries({
    queries: queriedProjectEntries.map((entry) => ({
      ...(entry.machine ? entry.machine.workspace.queries.listChatSessionsQuery(entry.project.id) : listChatSessionsQuery(entry.project.id)),
      enabled: !embedded,
    })),
  });
  const prefetchDone = () => {
    if (filteredProject) return;
    [workspace, ...otherMachines.map((machine) => machine.workspace)].forEach((listed, index) => {
      if (listReachable(index)) void queryClient.prefetchInfiniteQuery(listed.queries.listSidebarChatSessionsQuery("archived"));
    });
  };
  const sessionsOptions = useMemo(() => listChatSessionsQuery(projectId), [listChatSessionsQuery, projectId]);
  const { data: sessions = EMPTY_SESSIONS, isSuccess: sessionsLoaded } = useQuery(sessionsOptions);
  const setSessions = useCallback((value: React.SetStateAction<ChatSession[]>) => {
    setScopedQueryData(sessionsOptions.queryKey, (current) => {
      if (!current) return undefined;
      const next = typeof value === "function" ? value(current) : value;
      const previous = new Map(current.map((row) => [row.id, row]));
      for (const row of next) {
        if (previous.get(row.id) !== row) markLiveUpdate(queryClient, sessionsOptions.queryKey, row.id);
        previous.delete(row.id);
      }
      for (const id of previous.keys()) markLiveUpdate(queryClient, sessionsOptions.queryKey, id);
      return next;
    });
  }, [setScopedQueryData, queryClient, sessionsOptions]);
  const activeId = activeSessionId;
  const delegatesRef = useRef<DelegateRow[]>(EMPTY_DELEGATES);
  const chatLinks = useMemo<ChatLinks | null>(
    () => (chatInfo && onOpenDelegate && onOpenMessage ? { chat: chatInfo, onOpenChat: onOpenDelegate, onOpenMessage } : null),
    [chatInfo, onOpenDelegate, onOpenMessage],
  );
  const delegates = useMemo(() => {
    const next = activeId
      ? delegatesOf(sessions, activeId).map((session) => ({ session, status: delegateStatus(session, sessions) }))
      : EMPTY_DELEGATES;
    const previous = delegatesRef.current;
    const changed = next.length !== previous.length
      || next.some((row, index) => row.session !== previous[index].session || row.status !== previous[index].status);
    if (changed) delegatesRef.current = next;
    return delegatesRef.current;
  }, [sessions, activeId]);
  const onActiveSessionChangeRef = useRef(onActiveSessionChange);
  onActiveSessionChangeRef.current = onActiveSessionChange;
  const projectVisitRef = useRef({ projectId });
  if (projectVisitRef.current.projectId !== projectId) projectVisitRef.current = { projectId };
  const [draft, setDraft] = useState("");
  const [demoHintDismissed, setDemoHintDismissed] = useState(false);
  const [annotations, setAnnotations] = useState<ComposerAnnotation[]>([]);
  const [unconfirmedSend, setUnconfirmedSend] = useState<string | null>(null);
  const composerScopeRef = useRef({ projectId, activeId, mainView });
  const composerMountedRef = useRef(false);
  useLayoutEffect(() => {
    composerMountedRef.current = true;
    return () => { composerMountedRef.current = false; };
  }, []);
  if (composerScopeRef.current.projectId !== projectId
    || composerScopeRef.current.activeId !== activeId
    || composerScopeRef.current.mainView !== mainView) {
    composerScopeRef.current = { projectId, activeId, mainView };
  }
  const [goalScope, setGoalScope] = useState<typeof composerScopeRef.current | null>(null);
  const goalArmed = goalScope === composerScopeRef.current;
  const [attachments, setAttachments] = useState<ComposerAttachment[]>([]);
  const cited = citedAttachments(draft, attachments, composers.uploads.get);
  const draftRetainOwner = useMemo(() => Symbol(), []);
  const draftUploadIds = useMemo(
    () => cited.attachments.map((a) => a.id).join(","),
    [cited.attachments],
  );
  useEffect(() => {
    composers.uploads.setRetained(draftRetainOwner, draftUploadIds ? draftUploadIds.split(",").map(Number) : []);
  }, [composers.uploads, draftRetainOwner, draftUploadIds]);
  useEffect(() => () => composers.uploads.setRetained(draftRetainOwner, []), [composers.uploads, draftRetainOwner]);
  const [attachError, setAttachError] = useState<string | null>(null);
  const [imageRefusedFor, setImageRefusedFor] = useState<string | null>(null);
  const stashScope = `${sessionsOptions.queryKey[1]}:`;
  const stashKey = stashScope + (embedded
    ? activeId ? `side:${activeId}` : `${projectId}:side:${sideParentSessionId ?? "new"}`
    : activeId ?? `${projectId}:new`);
  const pendingClientTurn = useRef<ComposerStash["pendingClientTurn"]>(null);
  const pendingScope = useRef<string | null>(null);
  const composerLiveRef = useRef(EMPTY_COMPOSER_STASH);
  composerLiveRef.current = { draft, attachments, annotations, unconfirmedSend, pendingClientTurn: pendingClientTurn.current };
  const seededPrompt = !embedded && sessionsLoaded && sessions.length === 0 ? composers.composerSeed(projectId) : null;
  const composerPrefillOffer =
    projectId === DEMO_PROJECT_ID && !embedded &&
      sessions.length > 0 &&
      sessions.every((session) => session.sideParentSessionId || DEMO_SEEDED_LEAF_IDS[session.id] === session.activeLeafId)
      ? DEMO_RUN_EXPERIMENT_PROMPT
      : seededPrompt;
  const prefillScopesRef = useRef(new Map<string, string>());
  const canAnchorPrefill = activeId !== null || seededPrompt !== null;
  if (composerPrefillOffer !== null && !prefillScopesRef.current.has(projectId) && canAnchorPrefill) {
    prefillScopesRef.current.set(projectId, stashKey);
  }
  useEffect(() => {
    if (sessions.length > 0) composers.forgetComposerSeed(projectId);
  }, [composers, projectId, sessions.length]);
  const composerPrefill = stashKey === prefillScopesRef.current.get(projectId) ? composerPrefillOffer : null;
  const stashOwner = { queryKey: sessionsOptions.queryKey, activeId, sideParentSessionId };
  const stashOwnerRef = useRef(stashOwner);
  stashOwnerRef.current = stashOwner;
  useLayoutEffect(() => {
    const owner = stashOwnerRef.current;
    const restored = composerStashes.get(stashKey) ?? EMPTY_COMPOSER_STASH;
    // StrictMode double-invokes: the cleanup must see the restored value, not
    // the pre-restore render's.
    composerLiveRef.current = restored;
    pendingClientTurn.current = restored.pendingClientTurn;
    pendingScope.current = stashKey;
    setDraft(restored.draft);
    setAttachments(restored.attachments);
    setAnnotations(restored.annotations);
    setUnconfirmedSend(restored.unconfirmedSend);
    setImageRefusedFor(null);
    const restoreFailed = (failed: ComposerStash) => {
      composerLiveRef.current = mergeFailedComposer(composerLiveRef.current, failed);
      const retainedIds = citedAttachments(
        composerLiveRef.current.draft,
        composerLiveRef.current.attachments,
        composers.uploads.get,
      ).attachments.map((a) => a.id);
      if (retainedIds.length) composers.uploads.setRetained(draftRetainOwner, retainedIds);
      pendingClientTurn.current = composerLiveRef.current.pendingClientTurn;
      setDraft((current) => mergeFailedComposer({ ...EMPTY_COMPOSER_STASH, draft: current }, failed).draft);
      setAttachments((current) => mergeFailedComposer({ ...EMPTY_COMPOSER_STASH, attachments: current }, failed).attachments);
      setAnnotations((current) => mergeFailedComposer({ ...EMPTY_COMPOSER_STASH, annotations: current }, failed).annotations);
      if (failed.unconfirmedSend !== null) setUnconfirmedSend((current) => current ?? failed.unconfirmedSend);
    };
    mountedComposers.set(stashKey, restoreFailed);
    return () => {
      if (mountedComposers.get(stashKey) === restoreFailed) mountedComposers.delete(stashKey);
      if (!isCurrentScope(owner.queryKey) || (owner.activeId && deletedSessionIds.has(owner.activeId))
        || (owner.sideParentSessionId && deletedSessionIds.has(owner.sideParentSessionId))) return;
      const stashed = composerStashContent(composerLiveRef.current, composerPrefill);
      if (stashed) composerStashes.set(stashKey, stashed);
      else composerStashes.delete(stashKey);
    };
  }, [stashKey, composerPrefill, composerStashes, mountedComposers, isCurrentScope, deletedSessionIds, composers.uploads, draftRetainOwner]);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const settingsMutationSeq = useRef(0);
  const planMutationSeq = useRef(0);
  const [planModeOverride, setPlanModeOverride] = useState<boolean | null>(null);
  const planModeOverrideRef = useRef<boolean | null>(null);
  const queuedPlanOverrideSeen = useRef(false);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const shownRuns = useQuery(listChatShownRunsQuery()).data?.runs ?? EMPTY_RUNS;
  const shownRunIds = useRef(new Set<string>());
  useEffect(() => {
    const ids = new Set(shownRuns.map((item) => `${item.sessionId} ${item.run.id}`));
    const left = [...shownRunIds.current].some((id) => !ids.has(id));
    shownRunIds.current = ids;
    if (left) void queryClient.invalidateQueries({ queryKey: listSidebarChatSessionsQuery("active").queryKey });
  }, [shownRuns, queryClient, listSidebarChatSessionsQuery]);
  const runsBySession = runsBySessionOf(shownRuns);
  const [state, dispatch, historyQuery] = useChatState(projectId, mainView === "chat" ? activeId : null);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(getHarnessesQuery());
  const modelName = useModelName();
  const [selection, setSelection] = useState<ModelSelection | null>(preferredAgent);
  useEffect(() => setSelection(preferredAgent), [preferredAgent]);
  const preferredAgentRef = useRef(preferredAgent);
  preferredAgentRef.current = preferredAgent;
  useEffect(() => { if (activeId === null) setSelection(preferredAgentRef.current); }, [activeId]);
  const [sessionOverride, setSessionOverride] = useState<Partial<ModelSelection>>({});
  const [recoveryOverrides, setRecoveryOverrides] = useState<
    Partial<ModelSelection> & { planMode?: boolean }
  >(EMPTY_RECOVERY_OVERRIDES);
  const [recoveringTurnId, setRecoveringTurnId] = useState<string | null>(null);
  const recoveringTurnRef = useRef(false);
  const activeLeafRef = useRef<string | null>(null);
  const preparingSend = useRef(false);
  const [launch, setLaunch] = useState<{ projectId: string; sessionId: string | null; reached?: boolean; left?: boolean; message: ChatMessage } | null>(null);
  const [titleReveals, setTitleReveals] = useState<Map<string, number>>(new Map());
  const seenTitles = useRef(new Map<string, string | null>());
  // Tombstones: a turn finishing in the same instant as a delete can emit its
  // final chat.session upsert *after* chat.session.deleted; ignoring upserts
  // for known-deleted ids keeps the ghost row from coming back.
  // Render-fresh mirror of `sessions` for callbacks memoized on projectId
  // alone (syncSessionList snapshots it before fetching).
  const threadRef = useRef<HTMLDivElement>(null);
  const localFind = useState<number | null>(null);
  const [findRequest, setFindRequest] = find ?? localFind;
  const [titleDraft, setTitleDraft] = useState<{ sessionId: string; text: string } | null>(null);
  const [branchReturn, setBranchReturn] = useState<{ sessionId: string; leafId: string } | null>(null);
  const searchRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  const openFind = useCallback(() => setFindRequest(Date.now()), [setFindRequest]);
  const closeFind = useCallback(() => {
    const anchor = threadRef.current?.querySelector<HTMLElement>("[data-search-target=true]");
    const top = anchor?.getBoundingClientRect().top;
    setFindRequest(null);
    setBranchReturn(null);
    requestAnimationFrame(() => {
      const scroll = threadRef.current;
      if (scroll && anchor?.isConnected && top !== undefined) scroll.scrollTop += anchor.getBoundingClientRect().top - top;
      const pane = threadRef.current?.closest(".chat-pane");
      const target = pane?.querySelector<HTMLElement>("[data-search-target=true][data-part-id]") ?? pane?.querySelector<HTMLElement>("[data-search-target=true]");
      target?.focus({ preventScroll: true });
    });
  }, [setFindRequest]);
  const findOpen = findRequest !== null;
  const unmounting = useRef(false);
  useLayoutEffect(() => {
    unmounting.current = false;
    return () => { unmounting.current = true; };
  }, []);
  useLayoutEffect(() => {
    if (findOpen) return () => { if (!unmounting.current || handedOffSearchNonce !== openedSearchNonce) onClearSearch(); };
  }, [findOpen, onClearSearch]);
  const threadInnerRef = useRef<HTMLDivElement>(null);
  const scrollToEndRef = useRef<(() => void) | null>(null);
  const stickToBottom = useRef(true);
  const programmaticScroll = useRef<number | null>(null);
  const lastTranscriptTop = useRef(0);
  const lastTranscriptSize = useRef("");
  const [transcriptAtBottom, setTranscriptAtBottom] = useState(true);
  const composerRef = useRef<ComposerEditorHandle>(null);
  useEffect(() => {
    const focused = document.activeElement;
    if (switchingAgent
      && (focused === document.body || (focused instanceof HTMLButtonElement && focused.disabled))) {
      composerRef.current?.focus();
    }
  }, [switchingAgent]);
  const connection = useRemoteConnection();
  const resumeCancelRef = useRef<(() => void) | null>(null);
  const dataSources = usePopover();
  const [litDraft, setLitDraft] = useState<{ projectId: string; disabled: LitSource[] | null }>({ projectId, disabled: null });
  const draftLitSources = litDraft.projectId === projectId ? litDraft.disabled : null;
  const litSources = useChatLitSources(projectId, activeId, sideParentSessionId ?? null, draftLitSources, (disabled) => setLitDraft({ projectId, disabled }));
  const sourcesLabel = litSources.sources?.differs ? m.lit_sources_changed_label() : m.chat_panel_data_sources();
  const addTranscriptSelection = useCallback((selection: Pick<SelectionAction, "text" | "range">) => {
    setAnnotations((current) => [
      ...current,
      { id: `annotation-${crypto.randomUUID()}`, ...selection },
    ]);
    composerRef.current?.focus();
  }, []);
  const transcriptSelection = useTranscriptSelection(threadInnerRef, addTranscriptSelection);
  const { dismiss: dismissTranscriptSelection } = transcriptSelection;
  const cancelResume = useCallback(() => resumeCancelRef.current?.(), []);
  useAnnotationHighlights(annotations, embedded ? SIDE_CHAT_ANNOTATION_HIGHLIGHT_NAME : CHAT_ANNOTATION_HIGHLIGHT_NAME);

  useEffect(() => {
    cancelResume();
    dismissTranscriptSelection();
    return cancelResume;
  }, [activeId, projectId, dismissTranscriptSelection, cancelResume]);

  const [skillIdx, setSkillIdx] = useState(0);
  const [mentionIdx, setMentionIdx] = useState(0);
  const [skillMenuDismissed, setSkillMenuDismissed] = useState(false);
  const [modelPickerRequest, setModelPickerRequest] = useState(0);
  const [composerCursor, setComposerCursor] = useState(0);

  function pickSkill(skill: SkillInfo) {
    if (!slashContext || skill.disabled) return;
    if (
      skill.source === "command" && isComposerCommand(skill.name)
    ) {
      activateComposerCommand(skill.name, draft, slashContext);
      return;
    }
    const next = insertSlashCommand(draft, slashContext, skill.name.replace(/@u$/, "^").replace(/@p$/, "~"));
    composerRef.current?.setText(next.text, next.cursor);
  }

  function pickMention(match: MentionMatch) {
    if (!mentionContext) return;
    const next = match.kind === "file"
      ? insertFileMention(draft, mentionContext, match)
      : insertMentionToken(draft, mentionContext, match.kind === "paper" ? paperToken(match.paper) : match.id);
    composerRef.current?.setText(next.text, next.cursor);
  }

  function addFiles(
    files: File[],
    target?: { scope: typeof composerScopeRef.current; stashKey: string },
  ) {
    setAttachError(null);
    setImageRefusedFor(null);
    const scope = target?.scope ?? composerScopeRef.current;
    const attachmentStashKey = target?.stashKey ?? stashKey;
    for (const file of files) {
      if (isEmptyMedia(file)) {
        setAttachError(m.chat_attachment_empty({ name: ltr(file.name) }));
        continue;
      }
      if (noImageInputError && isPictureType(file.type)) {
        setImageRefusedFor(selectedModel?.id ?? null);
        continue;
      }
      const attachment = composers.uploads.start(file, uploadChatAttachment);
      if (composerMountedRef.current && composerScopeRef.current.projectId === scope.projectId && composerScopeRef.current.activeId === scope.activeId && composerScopeRef.current.mainView === scope.mainView) {
        setAttachments((cur) => [...cur, attachment]);
        composerRef.current?.insertToken(attachmentToken(attachment));
        continue;
      }
      const stash = composerStashes.get(attachmentStashKey) ?? EMPTY_COMPOSER_STASH;
      composerStashes.set(attachmentStashKey, {
        ...stash,
        draft: [stash.draft, attachmentToken(attachment)].filter(Boolean).join(" "),
        attachments: [...stash.attachments, attachment],
      });
    }
  }

  function addDropped(transfer: DataTransfer) {
    const files: File[] = [];
    const folders: string[] = [];
    for (const item of Array.from(transfer.items)) {
      if (item.kind !== "file") continue;
      const entry = typeof item.webkitGetAsEntry === "function" ? item.webkitGetAsEntry() : null;
      const file = item.getAsFile();
      if (entry?.isDirectory) folders.push(entry.name);
      else if (file) files.push(file);
    }
    addFiles(files);
    if (folders.length > 0) setAttachError((current) => current ?? m.chat_attachment_folder({ name: ltr(folders[0]) }));
  }

  const dropFiles = useRef<(transfer: DataTransfer) => void>(() => {});
  dropFiles.current = addDropped;
  const acceptsDrops = useRef<() => boolean>(() => false);
  acceptsDrops.current = () =>
    !asking && connection === null && !contentInert && composerRef.current !== null
    && document.querySelector('[role=dialog][aria-modal="true"], [role=alertdialog]') === null;
  const [draggingFiles, setDraggingFiles] = useState(false);
  useEffect(() => {
    let depth = 0;
    const carriesFiles = (e: DragEvent) => Boolean(e.dataTransfer?.types.includes("Files"));
    const claims = (e: DragEvent) => {
      if (!carriesFiles(e) || !acceptsDrops.current()) return false;
      const target = e.target instanceof Element ? e.target : null;
      if (target?.closest("[role=dialog], [role=alertdialog]")) return false;
      return (target?.closest("[data-side-chat]") != null) === embedded;
    };
    const dragenter = (e: DragEvent) => {
      if (carriesFiles(e)) depth += 1;
    };
    const dragleave = (e: DragEvent) => {
      if (!carriesFiles(e)) return;
      depth = Math.max(0, depth - 1);
      if (depth === 0) setDraggingFiles(false);
    };
    const dragover = (e: DragEvent) => {
      const claimed = claims(e);
      setDraggingFiles(claimed);
      if (!claimed || !e.dataTransfer) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    };
    const drop = (e: DragEvent) => {
      depth = 0;
      setDraggingFiles(false);
      if (!e.dataTransfer || e.defaultPrevented || !claims(e)) return;
      e.preventDefault();
      dropFiles.current(e.dataTransfer);
    };
    window.addEventListener("dragenter", dragenter);
    window.addEventListener("dragleave", dragleave);
    document.addEventListener("dragover", dragover);
    document.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragenter", dragenter);
      window.removeEventListener("dragleave", dragleave);
      document.removeEventListener("dragover", dragover);
      document.removeEventListener("drop", drop);
    };
  }, [embedded]);

  function onComposerPaste(e: ClipboardEvent) {
    const data = e.clipboardData;
    if (!data) return;
    const files = Array.from(data.items)
      .filter((item) => item.kind === "file")
      .map((item) => item.getAsFile())
      .filter((f): f is File => f !== null);
    // An empty picture or PDF is the clipboard's placeholder for one `readClipboardImage` can fetch.
    const usable = files.filter((file) => !isEmptyMedia(file));
    if (usable.length > 0) {
      e.preventDefault();
      addFiles(usable);
      return;
    }
    const types = Array.from(data.types);
    const hasImageType =
      types.some((type) => type.startsWith("image/")) ||
      files.some((file) => file.type.startsWith("image/"));
    const mayContainImage = hasImageType || types.length === 0 || types.includes("Files");
    const hasText =
      types.some((type) => type.startsWith("text/")) ||
      Boolean(data.getData("text/plain"));
    if (!mayContainImage || (hasText && !hasImageType)) {
      return;
    }
    if (!secureClipboard()?.read) {
      return;
    }
    e.preventDefault();
    const scope = composerScopeRef.current;
    const attachmentStashKey = stashKey;
    void (async () => {
      const file = await readClipboardImage();
      if (file) {
        addFiles([file], { scope, stashKey: attachmentStashKey });
      }
    })();
  }

  const openSession = sessions.find((s) => s.id === activeId);
  const assistantLabel = openSession ? harnessLabel(openSession.harness, openSession.harnessName) : m.chat_the_agent();

  const allMessages = activeId ? (state.messagesBySession[activeId] ?? NO_MESSAGES) : NO_MESSAGES;
  const activeLeafId = activeId ? (state.activeLeafBySession[activeId] ?? null) : null;
  activeLeafRef.current = activeLeafId;
  const messages = useMemo(() => {
    const path = activePath(allMessages, activeLeafId);
    const pathIds = new Set(path.map((m) => m.id));
    const pendingUploads = allMessages.filter(
      (m) => m.id.startsWith(LOCAL_UPLOAD_PREFIX) && !pathIds.has(m.id),
    );
    return pendingUploads.length ? [...path, ...pendingUploads] : path;
  }, [allMessages, activeLeafId]);
  const queueItems = activeId ? state.queuedBySession[activeId] : undefined;
  const [queued, unreadSteers] = useMemo(() => {
    const items = queueItems ?? [];
    return [
      items.filter((item) => item.dispatchState !== "steering"),
      items.filter((item) => item.dispatchState === "steering"),
    ];
  }, [queueItems]);

  const serverBusy = activeId ? state.busySessions.has(activeId) : false;
  const busy = serverBusy || messages.some((m) => m.id.startsWith(LOCAL_UPLOAD_PREFIX));
  const usage = useQuery(getUsageQuery()).data;
  const limitTimerStopped = openSession?.limitTimerStopped ?? false;
  const limitTurn = messages[latestTurnIndex(messages)]?.parts
    .find((part) => isTurnStatusPart(part) && isUsageLimitPart(part))?.state?.input;
  const limitFor = (target: Pick<ModelSelection, "harness" | "profile" | "model">) =>
    usage?.limits.find((limit) => limit.harness === target.harness && (limit.profile ?? null) === (target.profile ?? null)
      && (!limit.model || limit.model === target.model));
  const queueTarget = queued[0]?.dispatchState === "queued" ? queued[0].target : null;
  const waitingTarget = !busy && !limitTurn && queueTarget && (limitTimerStopped || limitFor(queueTarget)) ? queueTarget : null;

  const savedSelection = selection ?? defaultSelection(harnesses);
  const retryOptions = (pendingScope.current === stashKey
    ? pendingClientTurn.current
    : composerStashes.get(stashKey)?.pendingClientTurn)?.options;
  const pendingAgent = openSession && sessionOverride.harness !== undefined
    && (sessionOverride.harness !== openSession.harness || (sessionOverride.profile ?? null) !== (openSession.profile ?? null))
    ? sessionOverride as ModelSelection
    : null;
  const rawSelection: ModelSelection | null = pendingAgent ?? (openSession
    ? {
      harness: openSession.harness,
      profile: openSession.profile ?? null,
      model: sessionOverride.model !== undefined ? sessionOverride.model
        : retryOptions?.model !== undefined ? retryOptions.model : openSession.model,
      serviceTier: sessionOverride.serviceTier !== undefined ? sessionOverride.serviceTier
        : retryOptions?.serviceTier !== undefined ? retryOptions.serviceTier : openSession.serviceTier,
      permissionMode: sessionOverride.permissionMode ?? (retryOptions?.permissionMode !== undefined
        ? retryOptions.permissionMode : openSession.permissionMode),
      reasoningLevel: sessionOverride.reasoningLevel ?? (retryOptions?.reasoningLevel !== undefined
        ? retryOptions.reasoningLevel : openSession.reasoningLevel),
      ...waitingTarget,
    }
    : savedSelection
      ? { ...savedSelection, ...sessionOverride }
      : null);
  const { data: skills = EMPTY_SKILLS } = useQuery(getSkillsQuery(rawSelection?.harness, projectId));
  const { data: uiState } = useQuery(getUiStateQuery());
  const catalogHarness = selectionHarness(harnesses, rawSelection);
  const nativeSession = pendingAgent ? null : openSession;
  const activeHarness = sessionAcpHarness(nativeSession, catalogHarness);
  const acpOptions = nativeOptions(nativeSession?.nativeConfiguration, { model: m.model_picker_model(), mode: m.model_picker_mode() });
  const acpModel = acpOptions.find((option) => option.category === "model");
  const acpMode = acpOptions.find((option) => option.category === "mode" && option.choices.some((choice) => choice.id === "plan"));
  const opts = activeHarness?.options;
  const planActivation = acpMode ? "command" : opts?.planActivation;
  const { data: setupCommands } = useQuery({ ...getHarnessSetupCommandsQuery(), enabled: !!onRunSetup });
  const setupPath = (command: string) => {
    if (!activeHarness) return undefined;
    const setup = setupCommands?.[activeHarness.id];
    if (activeHarness.id === "claude-code" && command === setup?.login && !activeHarness.loginEligible) return undefined;
    return harnessSetupPath(activeHarness, setup, command);
  };
  const commands = useMemo(
    () => commandsForHarness(skills, planActivation, activeHarness?.supportsCompaction),
    [skills, planActivation, activeHarness?.supportsCompaction],
  );
  const shellCommand = bashCommand(draft);
  const bashMode = shellCommand !== null;
  const slashContext = slashCommandContext(draft, composerCursor);
  const slashToken = slashContext?.query ?? null;
  const completions =
    slashToken === null
      ? []
      : commands.filter((command) => commandMatchesQuery(command, slashToken));
  const typingCommand =
    !bashMode &&
    slashToken !== null &&
    slashContext?.end === composerCursor &&
    completions.length > 0;
  const skillMatches =
    typingCommand && !skillMenuDismissed ? completions : [];
  const skillMenuOpen = skillMatches.length > 0;
  const selectableSkillIndices = skillMatches.flatMap((skill, index) => skill.disabled ? [] : [index]);
  const activeSkillIdx = selectableSkillIndices.includes(skillIdx) ? skillIdx : selectableSkillIndices[0] ?? -1;
  useEffect(() => setSkillIdx(0), [slashToken]);
  const mentionContext = bashMode ? null : fileMentionContext(draft, composerCursor);
  const mentionQuery = mentionContext?.end === composerCursor ? mentionContext.query : null;
  const mentionTree = useQuery({
    ...getCodeTreeQuery(projectId, activeId ? { sessionId: activeId } : {}),
    enabled: mentionQuery !== null || /(^|\s)@\S/.test(draft),
  });
  const mentionEntries = mentionTree.data?.entries;
  const mentionPool = useMemo(() => mentionCandidates(mentionEntries ?? []), [mentionEntries]);
  const libraryUserId = owner.queries.useOpenResearchAccount().data?.user?.id;
  const searchesBeyondFiles = mentionQuery !== null && !mentionQuery.includes("/");
  const paperSearch = useDebouncedValue(mentionQuery ?? "", 200);
  const mentionPapers = useQuery({
    queryKey: owner.workspaceKey("mentionPapers", libraryUserId, paperSearch),
    queryFn: ({ signal }) => owner.api.getAlphaXivPapers(null, null, paperSearch || undefined, signal),
    enabled: Boolean(libraryUserId) && searchesBeyondFiles,
    staleTime: 60_000,
    retry: false,
  }, owner.queryClient);
  const mentionMatches = useMemo((): MentionMatch[] => {
    if (mentionQuery === null || skillMenuDismissed) return [];
    const files = matchFileMentions(mentionPool, mentionQuery).map((match) => ({ kind: "file" as const, ...match }));
    if (!searchesBeyondFiles) return files;

    const needle = mentionQuery.toLowerCase();
    const papers = (mentionPapers.data?.papers ?? [])
      .slice(0, 3)
      .map((paper) => ({ kind: "paper" as const, paper }));
    const chats = sessions
      .filter((session) => session.id !== activeId && !session.archived)
      .map((session) => ({
        kind: "chat" as const,
        id: session.id,
        title: chatInfo?.(session.id)?.title ?? session.title ?? m.chat_untitled(),
        harness: session.harness,
      }))
      .filter((chat) => chat.title.toLowerCase().includes(needle))
      .slice(0, 3);
    return [...files.slice(0, papers.length + chats.length > 0 ? 4 : undefined), ...papers, ...chats];
  }, [mentionPool, mentionQuery, skillMenuDismissed, searchesBeyondFiles, mentionPapers.data, sessions, activeId, chatInfo]);
  const mentionMenuOpen = mentionMatches.length > 0;
  const mentionPaths = useMemo(() => new Set(mentionPool.map((candidate) => candidate.path)), [mentionPool]);
  const activeMentionIdx = Math.min(mentionIdx, Math.max(0, mentionMatches.length - 1));
  useEffect(() => setMentionIdx(0), [mentionQuery]);
  const composerSelection = deriveComposerSelection(acpModel && rawSelection ? { ...rawSelection, model: acpModel.currentValue } : rawSelection, activeHarness);
  const reasoning = reasoningFor(activeHarness, composerSelection?.model);
  const selectedModel = activeHarness?.models.find((model) => model.id === composerSelection?.model);
  const canRun = !!activeHarness?.agentReady && (!!activeId || !!sideParentSessionId || !!selectedModel);
  // OpenCode reports a text-only model's image Read as both success and error, so refuse up front.
  const noImageInputError = selectedModel?.imageInput === false
    ? m.chat_model_no_image_input({ model: ltr(harnessModelLabel(selectedModel)) })
    : null;
  const imageInputBlocked =
    !!noImageInputError && cited.attachments.some((a) => isPictureType(a.mediaType));
  const imageRefused = !!selectedModel && imageRefusedFor === selectedModel.id;
  const imageInputError = imageInputBlocked || imageRefused ? noImageInputError : null;
  useEffect(() => setImageRefusedFor(null), [selectedModel?.id]);

  const invalidatePendingRetry = () => {
    if (pendingClientTurn.current) pendingClientTurn.current.invalidated = true;
    pendingClientTurn.current = null;
    composerLiveRef.current = { ...composerLiveRef.current, pendingClientTurn: null };
  };
  const selectModel = (next: Partial<ModelSelection>) => {
    const otherAgent = next.harness !== undefined && (next.harness !== openSession?.harness || (next.profile ?? null) !== (openSession.profile ?? null));
    const waitingModel = waitingTarget && next.model
      && (next.model !== waitingTarget.model || waitingTarget.harness !== openSession?.harness
        || waitingTarget.profile !== (openSession.profile ?? null));
    if (openSession && composerSelection && (otherAgent || waitingModel)) {
      const agent = { ...composerSelection, ...next };
      const scope = stashKey;
      invalidatePendingRetry();
      setSettingsError(null);
      setSelection(agent);
      void onPreferredAgentChange(agent).catch(() => {});
      if (busy) {
        setSessionOverride(agent);
        return;
      }
      agentSwitch.runWithOptions(workspace, openSession, { agent }, {
        onSuccessData: () => {
          if (pendingScope.current !== scope) return;
          setSessionOverride({});
          setRecoveryOverrides({});
        },
        onError: (error) => {
          if (pendingScope.current === scope) setSettingsError(error instanceof Error ? error.message : m.chat_switch_agent_failed());
        },
      });
      return;
    }
    if (openSession?.harness.startsWith("acp:") && acpModel && next.model) {
      if (next.model !== acpModel.currentValue) invalidatePendingRetry();
      mutSetChatConfiguration.run(workspace, openSession, acpModel.id, next.model);
      return;
    }
    if (!composerSelection) return;
    const merged = { ...composerSelection, ...next };
    const changed: Partial<ModelSelection> = {};
    if (next.model !== undefined && next.model !== composerSelection.model) changed.model = next.model;
    if (
      next.serviceTier !== undefined &&
      next.serviceTier !== composerSelection.serviceTier
    )
      changed.serviceTier = next.serviceTier;
    if (
      next.permissionMode !== undefined &&
      next.permissionMode !== composerSelection.permissionMode
    )
      changed.permissionMode = next.permissionMode;
    if (
      next.reasoningLevel !== undefined &&
      next.reasoningLevel !== composerSelection.reasoningLevel
    )
      changed.reasoningLevel = next.reasoningLevel;
    if (Object.keys(changed).length) invalidatePendingRetry();
    setRecoveryOverrides((current) => ({ ...current, ...changed }));
    setSelection(merged);
    void onPreferredAgentChange(merged).catch(() => {});
    if (openSession) {
      setSessionOverride((cur) => ({ ...cur, ...next }));
    } else if (next.harness && (next.harness !== composerSelection.harness || (next.profile ?? null) !== (composerSelection.profile ?? null))) {
      setSessionOverride({});
    }
  };
  const setPermissionMode = (id: string) => withFullAccess(id === "bypassPermissions", () => applyPermissionMode(id));
  const applyPermissionMode = (id: string) => {
    if (pendingAgent) {
      setSessionOverride((current) => ({ ...current, permissionMode: id }));
      return;
    }
    if (id === "plan" && activeHarness?.id === "claude-code") {
      if (composerSelection?.permissionMode !== id) invalidatePendingRetry();
      setRecoveryOverrides((current) => ({ ...current, permissionMode: id }));
      setSessionOverride((current) => ({ ...current, permissionMode: id }));
    } else {
      setSessionOverride((current) => {
        const next = { ...current };
        delete next.permissionMode;
        return next;
      });
      selectModel({ permissionMode: id });
    }
    if (!openSession) return;
    const mutation = ++settingsMutationSeq.current;
    const clearOverride = () =>
      setSessionOverride((current) => {
        const next = { ...current };
        delete next.permissionMode;
        return next;
      });
    setSettingsError(null);
    void patchSession(openSession, { permissionMode: id })
      .then(() => {
        if (settingsMutationSeq.current === mutation) clearOverride();
      })
      .catch(() => {
        if (settingsMutationSeq.current !== mutation) return;
        clearOverride();
        setSettingsError(m.chat_update_permissions_failed());
      });
  };
  const withFullAccess = (bypass: boolean, then: () => void, cancel?: () => void) => {
    if (!bypass || activeHarness?.id !== "claude-code" || !activeHarness.fullAccessNeedsRootConsent) { then(); return; }
    workspace.dialogs.showConfirmDialog({
      title: m.chat_root_bypass_title(),
      description: m.chat_root_bypass_description(),
      confirmLabel: m.chat_root_bypass_confirm(),
      destructive: true,
      onCancel: () => cancel?.(),
      onConfirm: async () => {
        await workspace.api.allowClaudeRootFullAccess();
        setScopedQueryData(getHarnessesQuery().queryKey, (current) =>
          current?.map((harness) => harness.id === "claude-code" ? { ...harness, fullAccessNeedsRootConsent: false } : harness));
        then();
      },
    });
  };
  const withFullAccessRef = useRef(withFullAccess);
  withFullAccessRef.current = withFullAccess;
  const setReasoningLevel = (id: string) => selectModel({ reasoningLevel: id });
  const sessionGoal = openSession?.goal?.trim() || "";
  const planActive = acpMode ? acpMode.currentValue === "plan" : composerSelection?.harness === "claude-code"
    ? composerSelection.permissionMode === "plan"
    : planActivation === "command"
      ? planModeOverride ?? retryOptions?.planMode ?? openSession?.planMode ?? false
      : false;
  useEffect(() => {
    if (planModeOverride === null || openSession?.planMode !== planModeOverride) return;
    planModeOverrideRef.current = null;
    setPlanModeOverride(null);
  }, [openSession?.planMode, planModeOverride]);

  async function setIndependentPlanMode(planMode: boolean) {
    if (planMode !== planActive) invalidatePendingRetry();
    if (acpMode && openSession) {
      const next = planMode ? "plan" : acpMode.choices.find((choice) => choice.id !== "plan")?.id;
      if (!next) throw new Error(m.chat_toggle_plan_failed());
      await mutSetChatConfiguration.runAsHeadlessPromise(workspace, openSession, acpMode.id, next, {});
      return;
    }
    setRecoveryOverrides((current) => ({ ...current, planMode }));
    planModeOverrideRef.current = planMode;
    setPlanModeOverride(planMode);
    if (!openSession) return;
    const mutation = ++planMutationSeq.current;
    setSettingsError(null);
    try {
      await patchSession(openSession, { planMode });
      if (planMutationSeq.current === mutation) {
        planModeOverrideRef.current = null;
        setPlanModeOverride(null);
        setSettingsError(null);
      }
    } catch (error) {
      if (planMutationSeq.current === mutation) {
        planModeOverrideRef.current = null;
        setPlanModeOverride(null);
      }
      throw error;
    }
  }

  async function exitPlanMode() {
    if (composerSelection?.harness === "claude-code") {
      setPermissionMode("auto");
      return;
    }
    if (!openSession) return;
    try {
      await setIndependentPlanMode(false);
    } catch {
      setSettingsError(m.chat_exit_plan_failed());
    }
  }

  async function togglePlanMode() {
    const nextPlanMode = !planActive;
    try {
      if (composerSelection?.harness === "claude-code") {
        setPermissionMode(nextPlanMode ? "plan" : "auto");
      } else if (planActivation === "command") {
        await setIndependentPlanMode(nextPlanMode);
      } else {
        throw new Error(m.chat_selected_harness_unavailable());
      }
    } catch {
      setSettingsError(m.chat_toggle_plan_failed());
    }
  }

  function runComposerCommand(name: ComposerCommandName, argument = ""): boolean {
    switch (name) {
      case "plan":
        void togglePlanMode();
        return false;
      case "new":
        if (embedded) {
          const parent = openSession?.sideParentSessionId ?? sideParentSessionId;
          if (parent) onOpenSideChat?.(parent, "");
        } else startChatIn(projectId);
        return false;
      case "resume":
        showCustomDialog({
          component: ResumeDialog,
          props: {
            activeSessionId: activeId,
            cancelRef: resumeCancelRef,
            onResume: (session) => {
              setSessionFilter("all");
              onActiveSessionChange(session.id, { projectId: session.projectId });
            },
            onImport: (chat) => { void importChat(chat); },
          },
          onConfirm: () => {},
          onCancel: "close",
        });
        return true;
      case "model":
        setModelPickerRequest((request) => request + 1);
        return true;
      case "compact":
        void compactSession();
        return false;
      case "goal":
        setGoalScope(composerScopeRef.current);
        return false;
      case "side":
        openSide(argument);
        return false;
      case "copy": {
        const tail = messages.at(-1);
        const streamingTail = busy && tail?.role === "assistant" && !tail.completedAt;
        const text = lastResponseText(streamingTail ? messages.slice(0, -1) : messages);
        if (text) void copyToClipboard(text);
        else showAlert(m.chat_nothing_to_copy(), "info");
        return false;
      }
      case "export": {
        const title = openSession?.title?.trim() || m.chat_untitled();
        const markdown = openSession
          ? transcriptMarkdown(title, messages, {
            user: m.chat_export_you(),
            assistant: assistantLabel,
          })
          : null;
        if (markdown) downloadFile(transcriptFileName(title), new Blob([markdown], { type: "text/markdown;charset=utf-8" }));
        else showAlert(m.chat_nothing_to_export(), "info");
        return false;
      }
    }
  }

  function openSide(question: string) {
    if (embedded) showAlert(m.side_chat_nested(), "info");
    else if (!openSession || !onOpenSideChat) showAlert(m.side_chat_needs_a_chat(), "info");
    else onOpenSideChat(openSession.id, question);
  }

  async function importChat(chat: NativeChat) {
    setSettingsError(null);
    const visit = projectVisitRef.current;
    try {
      const session = await mutImportNativeChat.runAsHeadlessPromise(workspace, projectId, chat, {});
      if (projectVisitRef.current !== visit) return;
      setSessions((current) => [session, ...current.filter((row) => row.id !== session.id)]);
      setSessionFilter("all");
      onActiveSessionChange(session.id, { projectId: session.projectId });
    } catch (err) {
      if (projectVisitRef.current !== visit) return;
      setSettingsError(m.chat_import_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  async function setGoal(argument: string) {
    const wanted = argument.trim();
    if (!wanted) {
      const goal = openSession?.goal?.trim();
      showAlert(goal ? m.chat_goal_current({ goal: autoDir(goal) }) : m.chat_goal_none(), "info");
      return;
    }
    const sourceScope = composerScopeRef.current;
    const inSourceScope = () => composerScopeRef.current.activeId === sourceScope.activeId;
    setSettingsError(null);
    let sessionId = activeId;
    if (!sessionId) {
      if (!canRun || !composerSelection) {
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        sessionId = (await openNewSession(
          composerSelection,
          effectiveCommandPlanMode(planActivation, undefined, planModeOverrideRef.current),
        )).id;
      } catch (err) {
        setSettingsError(m.chat_goal_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
        return;
      }
    }
    const clearing = /^(clear|none|off)$/i.test(wanted);
    try {
      await patchSession({ id: sessionId, projectId }, { goal: clearing ? null : wanted });
      showAlert(clearing ? m.chat_goal_cleared() : m.chat_goal_set(), "success");
    } catch (err) {
      if (!inSourceScope()) return;
      setSettingsError(m.chat_goal_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  async function compactSession() {
    if (!activeHarness?.supportsCompaction) return;
    const sessionId = activeId;
    if (!sessionId) {
      showAlert(m.chat_nothing_to_compact(), "info");
      return;
    }
    if (busy) {
      setSettingsError(m.chat_compact_busy());
      return;
    }
    setSettingsError(null);
    if (sessionFilter === "archived") setSessionFilter("active");
    const sourceScope = composerScopeRef.current;
    try {
      // SSE may deliver the final result before this initial progress response.
      const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, sessionId, {});
      dispatch({ type: "upsertMessage", sessionId, message, onlyIfMissing: true });
    } catch (err) {
      if (composerScopeRef.current.activeId !== sourceScope.activeId) return;
      setSettingsError(m.chat_compact_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  function activateComposerCommand(name: ComposerCommandName, text: string, context: SlashCommandContext) {
    const next = removeSlashCommand(text, context);
    setDraft(next.text);
    setSkillMenuDismissed(true);
    if (runComposerCommand(name)) return;
    composerRef.current?.setText(next.text, next.cursor);
  }

  const forgetSession = useCallback((sessionId: string) => {
    removeCachedSession(sessionId);
    composerStashes.delete(`${stashScope}${sessionId}`);
    composerStashes.delete(`${stashScope}side:${sessionId}`);
    if (prefillScopesRef.current.get(projectId) === `${stashScope}${sessionId}`) prefillScopesRef.current.delete(projectId);
    if (composerScopeRef.current.projectId === projectId
      && composerScopeRef.current.activeId === sessionId
      && composerScopeRef.current.mainView === "chat") {
      setDraft("");
      setAttachments([]);
      setAnnotations([]);
      onActiveSessionChangeRef.current(null, { replace: true });
    }
    workspace.unread.forget(sessionId);
    seenTitles.current.delete(sessionId);
  }, [removeCachedSession, composerStashes, stashScope, projectId, workspace.unread]);

  const syncSessionList = useCallback(async (force = false): Promise<ChatSession[] | null> => {
    // Snapshot BEFORE the fetch: a session created while the request is in
    // flight is absent from the response but also absent here, so it can
    // never be mistaken for deleted (forgetSession tombstones — a false
    // positive would kill a live session for good).
    const visit = projectVisitRef.current;
    if (visit.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return null;
    const before = (queryClient.getQueryData(sessionsOptions.queryKey) ?? []).map((s) => s.id);
    try {
      const response = await queryClient.fetchQuery({ ...sessionsOptions, ...(force ? { staleTime: 0 } : {}) });
      if (projectVisitRef.current !== visit || !isCurrentScope(sessionsOptions.queryKey)) return null;
      const list = response.filter((s) => !deletedSessionIds.has(s.id));
      const ids = new Set(list.map((s) => s.id));
      for (const id of before) if (!ids.has(id)) forgetSession(id);
      seenTitles.current = new Map(list.map((s) => [s.id, s.title]));
      return list;
    } catch {
      return null;
    }
  }, [projectId, isCurrentScope, sessionsOptions, queryClient, deletedSessionIds, forgetSession]);

  const reseedSession = useCallback(
    async (sessionId: string) => {
      if (projectVisitRef.current.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return;
      await Promise.all([
        queryClient.fetchQuery({ ...getChatMessagesQuery(sessionId), staleTime: 0 }),
        syncSessionList(true),
      ]).catch(() => {});
    },
    [projectId, isCurrentScope, sessionsOptions.queryKey, queryClient, getChatMessagesQuery, syncSessionList],
  );

  useEffect(() => {
    if (projectId === DEMO_PROJECT_ID) {
      const readDemoSessions = loadReadDemoSessions();
      workspace.unread.mark([DEMO_FIGURE_SESSION_ID, DEMO_LITERATURE_SESSION_ID].filter((sessionId) => !readDemoSessions.has(sessionId)));
    }
    setDemoHintDismissed(false);
    setTitleReveals(new Map());
    seenTitles.current = new Map();
    void syncSessionList();
    const visit = projectVisitRef.current;
    return () => {
      if (projectVisitRef.current === visit) projectVisitRef.current = { projectId };
    };
  }, [projectId, syncSessionList, workspace.unread]);

  useEffect(() => {
    return onChatEvent((ev) => {
      switch (ev.type) {
        case "session": {
          if (ev.session.id === composerScopeRef.current.activeId && ev.session.projectId !== projectId) {
            onActiveSessionChangeRef.current(ev.session.id, { projectId: ev.session.projectId, replace: true });
            return;
          }
          if (ev.session.projectId !== projectId) return;
          if (deletedSessionIds.has(ev.session.id)) return;
          const known = seenTitles.current.has(ev.session.id);
          const changed = seenTitles.current.get(ev.session.id) !== ev.session.title;
          seenTitles.current.set(ev.session.id, ev.session.title);
          if (known && changed && ev.session.titleSource === "generated") {
            setTitleReveals((cur) => {
              const next = new Map(cur);
              next.set(ev.session.id, (cur.get(ev.session.id) ?? 0) + 1);
              return next;
            });
            window.setTimeout(() => {
              setTitleReveals((cur) => {
                if (!cur.has(ev.session.id)) return cur;
                const next = new Map(cur);
                next.delete(ev.session.id);
                return next;
              });
            }, TITLE_REVEAL_CLEAR_MS);
          }
          break;
        }
        case "sessionDeleted":
          forgetSession(ev.sessionId);
          break;
      }
    });
  }, [projectId, onChatEvent, deletedSessionIds, forgetSession]);

  useEffect(() => onChatEvent((event) => {
    if (event.type === "reconnected") void syncSessionList(true);
  }), [onChatEvent, syncSessionList]);

  const viewedSessionId = mainView === "chat" ? activeId : null;
  useEffect(() => {
    if (embedded) return;
    workspace.unread.view(viewedSessionId);
    return () => workspace.unread.view(null);
  }, [embedded, viewedSessionId, workspace.unread]);

  const contextUsage = openSession?.contextUsage;
  const cacheWarmUntil = (contextUsage?.usedTokens ?? 0) >= COLD_COMPACT_MIN_TOKENS
    && contextUsage?.cacheTtlSecs && contextUsage.cacheWarmedAt
    ? contextUsage.cacheWarmedAt + contextUsage.cacheTtlSecs * 1000
    : null;
  const [cacheCold, setCacheCold] = useState(false);
  useEffect(() => {
    const wait = cacheWarmUntil === null ? null : cacheWarmUntil - Date.now();
    setCacheCold(wait !== null && wait <= 0);
    if (wait === null || wait <= 0) return;
    const timer = window.setTimeout(() => setCacheCold(true), wait);
    return () => window.clearTimeout(timer);
  }, [cacheWarmUntil]);
  const [fullContextSessionId, setFullContextSessionId] = useState<string | null>(null);
  const fullContext = fullContextSessionId === activeId;

  const canFork = !busy && !!activeHarness?.agentReady;
  const hasPendingTailTool = busy && streamTailTool(messages) != null;
  const hasStreamingText = busy && streamTailIsText(messages);
  const hasRetryingQueue = queued.some((item) => item.dispatchState === "retrying");
  const nextQueueRetryAt = queued.reduce<number | null>((latest, item) => {
    if (item.dispatchState !== "retrying" || typeof item.nextRetryAt !== "number") return latest;
    return latest === null ? item.nextRetryAt : Math.min(latest, item.nextRetryAt);
  }, null);
  const [queueClock, setQueueClock] = useState(() => Date.now());
  useEffect(() => {
    if (!hasRetryingQueue || nextQueueRetryAt === null) return;
    setQueueClock(Date.now());
    if (nextQueueRetryAt <= Date.now()) return;
    const timer = window.setInterval(() => {
      const current = Date.now();
      setQueueClock(current);
      if (current >= nextQueueRetryAt) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [hasRetryingQueue, nextQueueRetryAt]);
  useEffect(() => {
    const queuedMode = queued.reduce<boolean | undefined>(
      (mode, item) => item.planMode ?? mode,
      undefined,
    );
    if (queuedMode !== undefined) {
      queuedPlanOverrideSeen.current = true;
      planModeOverrideRef.current = queuedMode;
      setPlanModeOverride(queuedMode);
    } else if (queuedPlanOverrideSeen.current) {
      queuedPlanOverrideSeen.current = false;
      planModeOverrideRef.current = null;
      setPlanModeOverride(null);
    }
  }, [queued]);
  const historyLoading = !!activeId && historyQuery.isPending;
  const awaitingInput = busy && messages.some((message) => message.parts.some(
    (part) => part.type === "prompt" && part.prompt && !part.prompt.resolved && part.prompt.nativeId,
  ));
  const pendingQuestions = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "question" && !part.prompt.resolved && (!part.prompt.nativeId || busy),
  )), [messages, busy]);
  const pendingSwarmProposals = useMemo(() => messages.flatMap((message) => message.parts.filter((part) =>
    part.type === "prompt" && part.prompt?.kind === "swarm_setup" && !part.prompt.resolved && part.prompt.swarmSetup,
  )), [messages]);
  const activeSwarmProposalPart = pendingSwarmProposals.at(-1) ?? null;
  const dockedSwarmProposal = !(pendingSwarmSourceSessionId && pendingSwarmSourceSessionId === activeId)
    && activeSwarmProposalPart?.prompt?.swarmSetup
    ? {
      key: `${activeSwarmProposalPart.id}:${activeSwarmProposalPart.prompt.swarmSetup.revision ?? 0}:${JSON.stringify(activeSwarmProposalPart.prompt.swarmSetup)}`,
      proposal: activeSwarmProposalPart.prompt.swarmSetup,
      partId: activeSwarmProposalPart.id,
    }
    : null;
  const hasSwarmSkill = /(^|\s)\/swarm(?=\s|$)/i.test(draft);
  const hasLitReviewSkill = /(^|\s)\/lit-review(?=\s|$)/i.test(draft);
  const bareLitReview = /^\s*\/lit-review\s*$/i.test(draft);
  const activeSession = openSession;
  const savesProject = !embedded && Boolean(activeSession?.pendingProject || currentProject?.scratch);
  const ancestors = embedded || !onOpenDelegate ? [] : delegateAncestors(sessions, activeSession);
  const steeringDelegate = Boolean(activeSession?.delegate?.notifies) && (draft.trim() !== ""
    || messages.some((message) => message.parts.some((part) =>
      (part.type === "steer" || (message.role === "user" && part.type === "text")) && Boolean(part.text) && !part.orx)));
  const activeTitleReveal = activeSession ? titleReveals.get(activeSession.id) : undefined;

  const pendingPlan = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i--) {
      if (messages[i].role === "user" && !shellExchangePart(messages[i])) break;
      for (const part of messages[i].parts) {
        if (part.type === "prompt" && part.prompt?.kind === "plan" && !part.prompt.resolved) {
          return {
            promptId: part.id,
            plan: part.prompt.plan ?? "",
            synthesized: !!part.prompt.synthesized,
          };
        }
      }
    }
    return null;
  }, [messages]);

  const knownCommand = useCallback((name: string) => {
    if (bashMode) return false;
    const resolved = resolveComposerCommand(name);
    const command = commands.find((candidate) => candidate.name === canonicalSkillName(resolved ?? name));
    if (!command || command.source !== "command") return !!command;
    if (resolved && takesArgument(resolved)) {
      return resolved === "plan" || draft.trim().toLowerCase().startsWith(`/${name}`);
    }
    return draft.trim().toLowerCase() === `/${name}`;
  }, [bashMode, commands, draft]);

  const draftRefs = useMemo(
    () => [...new Set(Array.from(draft.matchAll(CITED_ID), ([cited]) => cited).filter((cited) => cited.startsWith("msg_")))],
    [draft],
  );
  const combineCited = useCallback(
    (results: { data?: CitedMessage }[]) => new Map(results.flatMap((result, i) => (result.data ? [[draftRefs[i], result.data] as const] : []))),
    [draftRefs],
  );
  const citedInDraft = useQueries({ queries: draftRefs.map(citedMessageQuery), combine: combineCited });

  const chipSource = useMemo<ChipSource>(() => ({
    isCommand: knownCommand,
    message: (ref) => citedInDraft.get(ref),
    chat: (id) => chatInfo?.(id),
    skill: (name) => commands.find((command) => command.name === canonicalSkillName(name) && command.source !== "command"),
    isPath: (path) => !bashMode && mentionPaths.has(path),
    attachment: (id) => attachments.find((attachment) => attachment.id === id) ?? composers.uploads.get(id),
    uploads: composers.uploads,
  }), [knownCommand, commands, bashMode, mentionPaths, attachments, citedInDraft, chatInfo, composers.uploads]);

  const transcriptSkills = useMemo(
    () => commands.filter((command) => command.source !== "command"),
    [commands],
  );
  const [revising, setRevising] = useState<{ sessionId: string; promptId: string } | null>(null);
  const revisingPlan = revising && revising.sessionId === activeId ? revising : null;
  useEffect(() => {
    if (!revising) return;
    const stillBusy = state.busySessions.has(revising.sessionId);
    const replaced =
      revising.sessionId === activeId && pendingPlan && pendingPlan.promptId !== revising.promptId;
    if (!stillBusy || replaced) setRevising(null);
  }, [revising, pendingPlan, state.busySessions, activeId]);

  const pendingPermission = useMemo(() => firstPendingPermission(messages), [messages]);
  const canSteerTurn =
    busy &&
    !!activeHarness?.supportsSteering &&
    !!activeHarness.agentReady &&
    !pendingPlan &&
    !awaitingInput &&
    !pendingPermission;
  const steering =
    canSteerTurn &&
    cited.attachments.length === 0 &&
    annotations.length === 0;

  const openPlan = useMemo(
    () =>
      onOpenPlan && activeId
        ? (plan: string, promptId: string, intent: TabOpenIntent) =>
          onOpenPlan(plan, activeId, promptId, intent)
        : undefined,
    [onOpenPlan, activeId],
  );

  const openSubagent = useMemo(
    () =>
      onOpenSubagent && activeId
        ? (spawnPartId: string, label: string | undefined, intent: TabOpenIntent) =>
          onOpenSubagent(activeId, spawnPartId, label, intent)
        : undefined,
    [onOpenSubagent, activeId],
  );

  const openFileInSession = useMemo(
    () =>
      onOpenFile &&
      ((
        path: string,
        line: number | undefined,
        exp: string | undefined,
        ref: string | undefined,
        intent: TabOpenIntent,
      ) => onOpenFile(path, activeId ?? undefined, line, exp, ref, intent)),
    [onOpenFile, activeId],
  );

  const overridesSession = useRef<string | null | undefined>(undefined);
  const queuedBySessionRef = useRef(state.queuedBySession);
  queuedBySessionRef.current = state.queuedBySession;
  useEffect(() => {
    if (overridesSession.current === activeId) return;
    overridesSession.current = activeId;
    setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
    settingsMutationSeq.current += 1;
    planMutationSeq.current += 1;
    const queuedMode = (activeId ? queuedBySessionRef.current[activeId] ?? [] : []).reduce<
      boolean | undefined
    >((mode, item) => item.planMode ?? mode, undefined);
    queuedPlanOverrideSeen.current = queuedMode !== undefined;
    planModeOverrideRef.current = queuedMode ?? null;
    setPlanModeOverride(queuedMode ?? null);
    setSessionOverride({});
    setSettingsError(null);
  }, [activeId]);

  const launchHere = mainView === "chat" && launch?.projectId === projectId
    && (activeId === launch.sessionId || (activeId === null && !launch.reached));
  if (launch && !launch.left && !launchHere) setLaunch({ ...launch, left: true });
  else if (launch?.sessionId && !launch.reached && activeId === launch.sessionId) setLaunch({ ...launch, reached: true });
  const launching = launch && !launch.left && launchHere ? launch : null;
  const launchingMessage = launching?.message;
  const launchMessages = useMemo(() => launchingMessage ? [launchingMessage] : null, [launchingMessage]);
  const firstTurnStarting = launching !== null || (busy && allMessages.length === 1);
  const statusLine = firstTurnStarting ? (activeSession?.sideParentSessionId || sideParentSessionId ? m.chat_starting() : m.chat_setting_up_worktree())
    : busy && !awaitingInput && !hasPendingTailTool && !hasStreamingText ? m.chat_thinking() : null;
  const statusLineRef = useRef<HTMLDivElement>(null);
  const sentTail = () => {
    let sent: string | null = null;
    return (started: boolean) => {
      const bubble = [...threadInnerRef.current?.querySelectorAll(".msg-user") ?? []].at(-1);
      const row = bubble?.closest<HTMLElement>("[data-message-id]");
      if (!bubble || !row) return null;
      if (started ? bubble.textContent !== sent : !row.dataset.messageId?.startsWith(LOCAL_PREFIX)) return null;
      sent = bubble.textContent;
      const status = statusLineRef.current;
      return { rising: status ? [row, status] : [row], fading: status };
    };
  };

  const threadMounted = launching !== null || (mainView === "chat" && (messages.length > 0 || busy));

  const starterHarness = composerSelection?.harness ?? null;
  const starterModel = composerSelection?.model ?? null;
  const historyError = !historyQuery.data ? historyQuery.error : null;
  const [newProject, setNewProject] = useState<{ projectId: string; name: string } | null>(null);
  useEffect(() => {
    setNewProject((current) => current?.projectId === projectId && !activeId ? current : null);
  }, [projectId, activeId]);
  const newProjectDraft = !embedded && !activeId && !launching && newProject?.projectId === projectId ? newProject : null;
  const starterVisible = mainView === "chat" && !embedded && !threadMounted && !contentLoading && !contentError && !historyLoading && !historyError && !currentProject?.scratch && !newProjectDraft;
  const starterQuery = useQuery({
    ...getProjectStarterPromptsQuery(projectId, starterHarness ?? "claude-code", starterModel, getLocale(), composerSelection?.profile ?? null),
    enabled: starterVisible && starterHarness !== null,
    subscribed: starterVisible && starterHarness !== null,
  });
  const starterPrompts = !starterVisible ? null
    : starterQuery.data?.blank ? blankStarterPrompts()
      : (starterQuery.data?.prompts ?? null);
  const starterLoading = starterVisible && starterHarness !== null && starterQuery.isPending;
  const telemetrySurface: FirstActionSurface =
    projectId === DEMO_PROJECT_ID ? "demo" : "project";
  const applyStarterPrompt = (prompt: string) => {
    setSkillMenuDismissed(false);
    composerRef.current?.setText(prompt, prompt.length);
  };
  useEffect(() => {
    if (!composerPrefill) return;
    setDraft((current) => current || composerPrefill);
    setSkillMenuDismissed(false);
    setComposerCursor(composerPrefill.length);
  }, [composerPrefill]);
  const requestNewChatFocus = useComposerFocus(
    composerRef,
    composerFocusNonce,
    mainView === "chat" && !contentLoading && !contentError && !historyLoading,
    projectId,
    activeId,
  );
  const demoHintId = useId();
  const unconfirmedSendId = useId();
  const demoHintVisible =
    projectId === DEMO_PROJECT_ID && draft === DEMO_RUN_EXPERIMENT_PROMPT && !demoHintDismissed;
  const updateTranscriptBottom = useCallback((el: HTMLDivElement) => {
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = distance < 60;
    const programmatic = programmaticScroll.current !== null && Math.abs(el.scrollTop - programmaticScroll.current) <= 1;
    const movedUp = el.scrollTop < lastTranscriptTop.current;
    // Chromium can reset the offset while the pane resizes; that is no user scroll, and the resize re-pins.
    const size = `${el.clientWidth}x${el.clientHeight}`;
    const resized = lastTranscriptSize.current !== "" && size !== lastTranscriptSize.current;
    programmaticScroll.current = null;
    lastTranscriptTop.current = el.scrollTop;
    lastTranscriptSize.current = size;
    if (!programmatic && !resized) stickToBottom.current = distance <= 1 || (atBottom && !movedUp);
    setTranscriptAtBottom(atBottom);
  }, []);
  const pinTranscriptToBottom = useCallback(() => {
    stickToBottom.current = true;
    setTranscriptAtBottom(true);
    scrollToEndRef.current?.();
  }, []);
  const leaveTranscriptFeed = useCallback((forward: boolean) => {
    (forward ? composerRef.current : threadRef.current)?.focus();
  }, []);
  useEffect(() => {
    const el = threadRef.current;
    const inner = threadInnerRef.current;
    if (!el || !inner) return;
    const observer = new ResizeObserver(() => {
      if (stickToBottom.current) scrollToEndRef.current?.();
      else setTranscriptAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 60);
    });
    observer.observe(el);
    observer.observe(inner);
    return () => observer.disconnect();
  }, [threadMounted]);

  const scrollToTranscriptBottom = useCallback((event: ReactMouseEvent<HTMLButtonElement>) => {
    event.currentTarget.blur();
    pinTranscriptToBottom();
  }, [pinTranscriptToBottom]);

  async function send({
    queue = false,
    starter,
    takeoverConfirmed = false,
    preserveComposer = false,
    pendingTurnSlot,
    onUnconfirmedSend,
    onAccepted,
  }: {
    queue?: boolean;
    starter?: string;
    takeoverConfirmed?: boolean;
    preserveComposer?: boolean;
    pendingTurnSlot?: {
      get: () => ComposerStash["pendingClientTurn"];
      set: (value: ComposerStash["pendingClientTurn"]) => void;
    };
    onUnconfirmedSend?: (error: string | null) => void;
    onAccepted?: () => void;
  } = {}) {
    if (switchingAgent) return;
    const originalText = (starter ?? draft).trim();
    if (starter === undefined && /^\s*\/lit-review\s*$/i.test(originalText) && annotations.length === 0) return;
    const composerCommand = starter === undefined
      ? parseComposerCommand(originalText, planActivation)
      : null;
    const goalCommand = composerCommand?.name === "goal";
    if (goalCommand && !composerCommand.prompt) {
      setDraft("");
      setSkillMenuDismissed(false);
      setGoalScope(composerScopeRef.current);
      return;
    }
    if (!preserveComposer && (goalCommand || goalArmed)
      && /^(clear|none|off)$/i.test(goalCommand ? composerCommand.prompt : originalText)) {
      setDraft("");
      setGoalScope(null);
      await setGoal("clear");
      return;
    }
    if (composerCommand && composerCommand.name !== "plan" && !goalCommand) {
      setDraft(takesArgument(composerCommand.name) ? "" : composerCommand.prompt);
      setSkillMenuDismissed(false);
      runComposerCommand(composerCommand.name, composerCommand.prompt);
      return;
    }
    if (!preserveComposer && imageInputBlocked) return;
    if (starter === undefined) {
      captureUiEvent({
        name: "first_action",
        surface: telemetrySurface,
        action: "typed_prompt",
      });
    }
    if (preparingSend.current) return;
    if (busy && openSession && pendingAgent && !takeoverConfirmed
      && (pendingAgent.harness !== openSession.harness || (pendingAgent.profile ?? null) !== (openSession.profile ?? null))) {
      const running = selectionHarness(harnesses, openSession);
      const runningName = running ? harnessDisplayName(running) : openSession.harnessName ?? openSession.harness;
      const nextName = activeHarness ? harnessDisplayName(activeHarness) : pendingAgent.harness;
      showConfirmDialog({
        title: m.chat_takeover_title({ agent: autoDir(runningName) }),
        description: m.chat_takeover_description({ agent: autoDir(nextName) }),
        confirmLabel: m.chat_takeover_confirm(),
        destructive: true,
        onCancel: "close",
        onConfirm: () => void send({ queue, starter, takeoverConfirmed: true, preserveComposer, pendingTurnSlot, onUnconfirmedSend, onAccepted }),
      });
      return;
    }
    const planRequested = composerCommand?.name === "plan";
    const goalRequested = !preserveComposer && (goalCommand || goalArmed);
    const toggledPlanMode = !planActive;
    const independentPlanMode = effectiveCommandPlanMode(
      acpMode ? undefined : planActivation,
      planRequested ? toggledPlanMode : undefined,
      planModeOverrideRef.current,
    );
    const planPermissionMode = planRequested && activeHarness?.id === "claude-code"
      ? toggledPlanMode ? "plan" : "auto"
      : undefined;
    const sending = preserveComposer
      ? { text: originalText, attachments: [] as typeof attachments }
      : citedAttachments(composerCommand ? composerCommand.prompt : originalText, attachments, composers.uploads.get);
    const { text } = sending;
    const pending = sending.attachments;
    const uploadIds = pending.map((a) => a.id);
    const attachmentsAtSend = attachments;
    const pendingAnnotations = preserveComposer ? [] : annotations;
    const wireAnnotations = pendingAnnotations.map((annotation) => ({
      text: annotation.text,
    }));
    const turnSignature = JSON.stringify({
      text,
      goal: goalRequested ? text : undefined,
      plan: planRequested,
      attachments: pending.map((attachment) => ({
        id: attachment.id,
        mediaType: attachment.mediaType,
        name: attachment.name,
        size: attachment.size,
      })),
      annotations: wireAnnotations,
    });
    const activePendingTurn = pendingTurnSlot ? pendingTurnSlot.get() : pendingClientTurn.current;
    const retry = activePendingTurn?.signature === turnSignature && !composers.uploads.needsUpload(uploadIds)
      ? activePendingTurn
      : null;
    const sourceProjectId = projectId;
    const sourceView = mainView;
    let sourceSessionId = activeId;
    let sourceStashKey = stashKey;
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return composerMountedRef.current && isCurrentScope(sessionsOptions.queryKey) && current.projectId === sourceProjectId
        && current.activeId === sourceSessionId
        && current.mainView === sourceView;
    };
    let failedTurn: ComposerStash["pendingClientTurn"] = null;
    const restoreComposer = (unconfirmedSend: string | null = null) => {
      if (preserveComposer) {
        if (
          !isCurrentScope(sessionsOptions.queryKey)
          || (sourceSessionId && deletedSessionIds.has(sourceSessionId))
          || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))
        ) return;
        if (unconfirmedSend !== null) {
          if (onUnconfirmedSend) onUnconfirmedSend(unconfirmedSend);
          else if (inSourceScope()) setUnconfirmedSend(unconfirmedSend);
          if (pendingTurnSlot) {
            pendingTurnSlot.set(failedTurn?.invalidated ? null : failedTurn);
          } else if (inSourceScope()) {
            composerLiveRef.current = {
              ...composerLiveRef.current,
              unconfirmedSend,
              pendingClientTurn: failedTurn?.invalidated ? null : failedTurn,
            };
          }
        } else if (pendingTurnSlot) {
          if (pendingTurnSlot.get()?.id === clientTurnId) pendingTurnSlot.set(null);
        } else if (inSourceScope() && pendingClientTurn.current?.id === clientTurnId) {
          pendingClientTurn.current = null;
          composerLiveRef.current = { ...composerLiveRef.current, pendingClientTurn: null };
        }
        return;
      }
      if (!isCurrentScope(sessionsOptions.queryKey)
        || (sourceSessionId && deletedSessionIds.has(sourceSessionId))
        || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
      const restore = mountedComposers.get(sourceStashKey);
      const failed = {
        draft: goalArmed && !goalCommand && (!restore || !inSourceScope()) ? `/goal ${starter ?? draft}` : starter ?? draft,
        attachments: pending,
        annotations: pendingAnnotations.map(({ range: _range, ...annotation }) => annotation),
        unconfirmedSend,
        pendingClientTurn: unconfirmedSend === null || failedTurn?.invalidated ? null : failedTurn,
      };
      if (restore) {
        restore(failed);
        if (goalRequested && inSourceScope()) setGoalScope(composerScopeRef.current);
      } else {
        const merged = mergeFailedComposer(composerStashes.get(sourceStashKey) ?? EMPTY_COMPOSER_STASH, failed);
        const stashed = composerStashContent(merged, null);
        if (stashed) composerStashes.set(sourceStashKey, stashed);
      }
    };
    if (planRequested && !text && pending.length === 0 && pendingAnnotations.length === 0) {
      composerLiveRef.current = { ...composerLiveRef.current, draft: "" };
      setDraft("");
      setSkillMenuDismissed(false);
      try {
        if (activeHarness?.id === "claude-code") {
          setPermissionMode(toggledPlanMode ? "plan" : "auto");
        } else if (planActivation === "command") {
          await setIndependentPlanMode(toggledPlanMode);
        } else {
          throw new Error(m.chat_selected_harness_unavailable());
        }
      } catch {
        setSettingsError(m.chat_toggle_plan_failed());
        restoreComposer();
      }
      return;
    }
    if (planRequested && acpMode && !retry) {
      try {
        await setIndependentPlanMode(toggledPlanMode);
      } catch {
        if (inSourceScope()) setSettingsError(m.chat_toggle_plan_failed());
        return;
      }
    }
    const effective = composerSelection
      ? {
        ...composerSelection,
        ...(planPermissionMode ? { permissionMode: planPermissionMode } : {}),
      }
      : null;
    if (planPermissionMode && !retry) setPermissionMode(planPermissionMode);
    let planCommandMutation: number | null = null;
    const previousPlanModeOverride = planModeOverrideRef.current;
    if (planRequested && !acpMode && planActivation === "command" && !retry) {
      planCommandMutation = ++planMutationSeq.current;
      planModeOverrideRef.current = toggledPlanMode;
      setPlanModeOverride(toggledPlanMode);
    }
    const clearFailedPlanCommand = () => {
      if (!inSourceScope() || planCommandMutation === null
        || planMutationSeq.current !== planCommandMutation) return;
      planModeOverrideRef.current = previousPlanModeOverride;
      setPlanModeOverride(previousPlanModeOverride);
    };
    if ((!text && pending.length === 0 && pendingAnnotations.length === 0) || (goalRequested && !text)) return;
    const persistMessageGoal = async (sessionId: string) => {
      if (!goalRequested) return;
      const session = await patchChatSession(sessionId, { goal: text });
      setSessions((current) => current.map((candidate) => candidate.id === session.id ? session : candidate));
    };
    const clientTurnId = retry?.id ?? `ct_${crypto.randomUUID()}`;
    const takeover = openSession && effective && (effective.harness !== openSession.harness
      || (effective.profile ?? null) !== (openSession.profile ?? null)) ? effective : undefined;
    const mode = retry ? retry.mode : busy && steering && !queue && !takeover && !planRequested && !goalRequested ? "steer" : null;
    const compactFirst = autoCompactOffered && !fullContext && !retry && !takeover;
    const turnOpts = retry?.options ?? (effective ? {
      agent: takeover,
      model: effective.model,
      serviceTier: effective.serviceTier,
      permissionMode: effective.permissionMode,
      planMode: busy && planActivation === "command" ? (independentPlanMode ?? openSession?.planMode) : independentPlanMode,
      reasoningLevel: effective.reasoningLevel,
    } : {});
    const nextPendingTurn = { signature: turnSignature, id: clientTurnId, mode, options: turnOpts };
    if (pendingTurnSlot) pendingTurnSlot.set(nextPendingTurn);
    else pendingClientTurn.current = nextPendingTurn;
    failedTurn = nextPendingTurn;
    const finishSentMessage = () => {
      onAccepted?.();
      if (retry && onUnconfirmedSend) onUnconfirmedSend(null);
      if (inSourceScope()) {
        if (turnOpts.agent) setSessionOverride({});
        setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
        setFullContextSessionId(null);
        if (retry && !onUnconfirmedSend) {
          setUnconfirmedSend(null);
          composerLiveRef.current = { ...composerLiveRef.current, unconfirmedSend: null };
        }
        if (goalRequested) setGoalScope(null);
      }
      if (pendingTurnSlot) {
        if (pendingTurnSlot.get()?.id === clientTurnId) pendingTurnSlot.set(null);
      } else if (pendingClientTurn.current?.id === clientTurnId) {
        pendingClientTurn.current = null;
        if (inSourceScope() && composerLiveRef.current.pendingClientTurn?.id === clientTurnId) {
          composerLiveRef.current = { ...composerLiveRef.current, pendingClientTurn: null };
        }
      }
    };
    const clearComposer = () => {
      if (preserveComposer) return;
      const live = composerLiveRef.current;
      composerLiveRef.current = {
        ...live,
        draft: live.draft === draft ? "" : live.draft,
        attachments: live.attachments === attachmentsAtSend ? [] : live.attachments,
        annotations: live.annotations === pendingAnnotations ? [] : live.annotations,
      };
      setDraft((current) => current === draft ? "" : current);
      setAttachments((current) => current === attachmentsAtSend ? [] : current);
      setAnnotations((current) => current === pendingAnnotations ? [] : current);
      setAttachError(null);
      setImageRefusedFor(null);
    };
    const assertNotCancelled = (signal: AbortSignal) => {
      if (signal.aborted) throw new PendingSendCancelled();
    };
    const awaitPendingUploads = (signal: AbortSignal): Promise<AttachmentRef[]> => {
      if (!pending.length) return Promise.resolve([]);
      return new Promise<AttachmentRef[]>((resolve, reject) => {
        const onAbort = () => reject(new PendingSendCancelled());
        if (signal.aborted) {
          onAbort();
          return;
        }
        signal.addEventListener("abort", onAbort, { once: true });
        void Promise.all(pending.map((a) => composers.uploads.awaitUpload(a.id, uploadChatAttachment))).then(
          (uploaded) => {
            signal.removeEventListener("abort", onAbort);
            resolve(uploaded.map((u) => ({ fileName: u.fileName, displayName: u.displayName })));
          },
          (error: unknown) => {
            signal.removeEventListener("abort", onAbort);
            reject(error instanceof Error ? error : new Error(String(error)));
          },
        );
      });
    };
    if (busy || turnOpts.agent || compactFirst) {
      if (!activeId || !activeHarness?.agentReady) {
        clearFailedPlanCommand();
        return;
      }
      const sid = activeId;
      if (mode === "steer") {
        const waiting = () => threadInnerRef.current?.querySelector(".msg-steer-pending");
        const waitingBefore = waiting()?.childElementCount ?? 0;
        riseIntoPlace(threadRef, threadInnerRef, () => {
          const steers = waiting();
          const label = steers?.lastElementChild;
          const steer = label?.previousElementSibling;
          if (!steers || steers.childElementCount <= waitingBefore || !(steer instanceof HTMLElement) || !(label instanceof HTMLElement)) return null;
          return { rising: [steer, label], fading: waitingBefore === 0 ? label : null };
        }, 3000);
      }
      clearComposer();
      if (inSourceScope() && !turnOpts.agent) setSessionOverride({});
      const showBusyUploadBubble = uploadIds.length > 0 && composers.uploads.needsUpload(uploadIds);
      const busyLocalId = showBusyUploadBubble ? `${LOCAL_UPLOAD_PREFIX}${clientTurnId}` : null;
      if (busyLocalId) {
        dispatch({
          type: "optimisticUser",
          id: busyLocalId,
          sessionId: sid,
          text: text || (pendingAnnotations.length ? m.chat_asked_about_selection() : ""),
          attachments: pending.map((a) => ({ url: a.previewUrl, mediaType: a.mediaType, name: a.name })),
          annotations: pendingAnnotations,
          uploadIds,
        });
        if (inSourceScope()) pinTranscriptToBottom();
      }
      let submitted = false as boolean;
      const sendOwner = Symbol();
      if (uploadIds.length) composers.uploads.setRetained(sendOwner, uploadIds);
      try {
        const response = await composers.runPendingSend(sid, false, async (signal, markSubmitted) => {
          const attachmentRefs = await awaitPendingUploads(signal);
          assertNotCancelled(signal);
          return queueSessionMutation(async () => {
            assertNotCancelled(signal);
            if (compactFirst) {
              const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, sid, {});
              dispatch({ type: "upsertMessage", sessionId: sid, message, onlyIfMissing: true });
              if (inSourceScope() && sessionFilter === "archived") setSessionFilter("active");
            }
            await persistMessageGoal(sid);
            assertNotCancelled(signal);
            submitted = true;
            markSubmitted();
            return sendChatMessage(
              sid,
              text,
              turnOpts,
              attachmentRefs.length ? attachmentRefs : undefined,
              wireAnnotations,
              clientTurnId,
              mode ?? undefined,
            );
          });
        });
        if (busyLocalId) dispatch({ type: "removeLocal", sessionId: sid, messageId: busyLocalId });
        if (response.turn?.existing) await reseedSession(sid);
        finishSentMessage();
      } catch (err) {
        if (busyLocalId) dispatch({ type: "removeLocal", sessionId: sid, messageId: busyLocalId });
        if (err instanceof PendingSendCancelled) {
          clearFailedPlanCommand();
          restoreComposer();
          return;
        }
        if (uploadIds.length && err instanceof RejectedResponseError) {
          composers.uploads.invalidate(uploadIds);
        }
        const msg = err instanceof Error ? err.message : String(err);
        const unconfirmed = submitted && !(err instanceof RejectedResponseError);
        if (unconfirmed) {
          const accepted = await getChatSubmission(sid, clientTurnId).then((result) => result.accepted).catch(() => false);
          if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
            || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
          if (accepted) {
            finishSentMessage();
            await reseedSession(sid).catch(() => {});
            return;
          }
        }
        clearFailedPlanCommand();
        restoreComposer(unconfirmed ? msg : null);
        if (preserveComposer && !unconfirmed) {
          showAlert(m.chat_message_not_sent({ error: ltr(msg) }), "error");
        } else if (isCurrentScope(sessionsOptions.queryKey) && !deletedSessionIds.has(sid)
          && (!sideParentSessionId || !deletedSessionIds.has(sideParentSessionId)) && !unconfirmed) {
          dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(msg) }) });
        }
      } finally {
        if (uploadIds.length) composers.uploads.setRetained(sendOwner, []);
      }
      return;
    }
    if (!canRun) {
      clearFailedPlanCommand();
      if (activeHarness?.agentReady) setModelPickerRequest((request) => request + 1);
      return;
    }
    if (!effective) {
      clearFailedPlanCommand();
      return;
    }
    let sid = activeId;
    let submitted = false as boolean;
    const localMessageId = `${LOCAL_PREFIX}${Date.now()}-${clientTurnId}`;
    const idleSendOwner = Symbol();
    if (uploadIds.length) composers.uploads.setRetained(idleSendOwner, uploadIds);
    try {
      clearComposer();
      preparingSend.current = true;
      try {
        if (!sid) {
          riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
          const launchMessage = optimisticUserMessage({
            id: localMessageId,
            text: text || (pendingAnnotations.length ? m.chat_asked_about_selection() : ""),
            attachments: pending.map((a) => ({ url: a.previewUrl, mediaType: a.mediaType, name: a.name })),
            annotations: pendingAnnotations,
            uploadIds,
          }, null);
          setLaunch({ projectId, sessionId: null, message: launchMessage });
          const session = await openNewSession(effective, independentPlanMode, launchMessage);
          sid = session.id;
          sourceSessionId = session.id;
          sourceStashKey = `${stashScope}${embedded ? `side:${session.id}` : session.id}`;
        }
        if (!isCurrentScope(sessionsOptions.queryKey)) return;
        const historySid = sid;
        const history = getChatMessagesQuery(historySid);
        const awaitHistory = (): Promise<unknown> => queryClient.fetchQuery({
          ...history,
          ...(queryClient.getQueryState(history.queryKey)?.fetchStatus === "fetching" ? { staleTime: 0 } : {}),
        }).catch((cause: unknown) => {
          if (cause instanceof CancelledError && isCurrentScope(sessionsOptions.queryKey) && !deletedSessionIds.has(historySid)) return awaitHistory();
          throw cause;
        });
        await awaitHistory();
      } finally {
        preparingSend.current = false;
        setLaunch(null);
      }
      if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
        || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
      if (!usageLimit && !queued.length && !(retry && mode === "steer")) {
        if (activeId !== null && inSourceScope()) riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
        dispatch({
          type: "optimisticUser",
          id: localMessageId,
          sessionId: sid,
          text: text || (pendingAnnotations.length ? m.chat_asked_about_selection() : ""),
          attachments: pending.map((a) => ({ url: a.previewUrl, mediaType: a.mediaType, name: a.name })),
          annotations: pendingAnnotations,
          uploadIds,
        });
        dispatch({ type: "busy", sessionId: sid, busy: true });
      }
      if (inSourceScope()) pinTranscriptToBottom();
      if (inSourceScope() && sessionFilter === "archived") setSessionFilter("active");
      if (inSourceScope()) setSessionOverride({});
      const targetSessionId = sid;
      if (!targetSessionId) throw new Error(m.chat_session_not_created());
      const response = await composers.runPendingSend(targetSessionId, true, async (signal, markSubmitted) => {
        const attachmentRefs = await awaitPendingUploads(signal);
        assertNotCancelled(signal);
        return queueSessionMutation(async () => {
          assertNotCancelled(signal);
          await persistMessageGoal(targetSessionId);
          assertNotCancelled(signal);
          submitted = true;
          markSubmitted();
          return sendChatMessage(
            targetSessionId,
            text,
            turnOpts,
            attachmentRefs.length ? attachmentRefs : undefined,
            wireAnnotations,
            clientTurnId,
            mode ?? undefined,
          );
        });
      });
      if (response.turn?.existing || response.turn?.queued) await reseedSession(targetSessionId);
      finishSentMessage();
    } catch (err) {
      if (err instanceof PendingSendCancelled) {
        if (sid) {
          dispatch({ type: "removeLocal", sessionId: sid, messageId: localMessageId });
          dispatch({ type: "busy", sessionId: sid, busy: false });
        }
        clearFailedPlanCommand();
        restoreComposer();
        return;
      }
      if (uploadIds.length && err instanceof RejectedResponseError) {
        composers.uploads.invalidate(uploadIds);
      }
      if (!isCurrentScope(sessionsOptions.queryKey)) return;
      if (!sid) {
        restoreComposer();
        clearFailedPlanCommand();
        const msg = err instanceof Error ? err.message : String(err);
        showAlert(m.chat_message_not_sent({ error: ltr(msg) }), "error");
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)) return;
      const unconfirmed = submitted && !(err instanceof RejectedResponseError);
      if (unconfirmed) {
        const accepted = await getChatSubmission(sid, clientTurnId).then((result) => result.accepted).catch(() => false);
        if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
          || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
        if (accepted) {
          finishSentMessage();
          await reseedSession(sid).catch(() => {});
          return;
        }
      }
      restoreComposer(unconfirmed ? msg : null);
      clearFailedPlanCommand();
      if (submitted) await reseedSession(sid).catch(() => {});
      else {
        dispatch({ type: "removeLocal", sessionId: sid, messageId: localMessageId });
        dispatch({ type: "busy", sessionId: sid, busy: false });
      }
      if (!isCurrentScope(sessionsOptions.queryKey) || deletedSessionIds.has(sid)
        || (sideParentSessionId && deletedSessionIds.has(sideParentSessionId))) return;
      if (preserveComposer && !unconfirmed) {
        showAlert(m.chat_message_not_sent({ error: ltr(msg) }), "error");
      } else if (!unconfirmed) {
        dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(msg) }) });
      }
    } finally {
      if (uploadIds.length) composers.uploads.setRetained(idleSendOwner, []);
    }
  }

  async function openNewSession(selection: ModelSelection, planMode: boolean | undefined, launchMessage?: ChatMessage) {
    const scope = composerScopeRef.current;
    const visit = projectVisitRef.current;
    const created = newProjectDraft ? await mutCreateScratchProject.runAsHeadlessPromise(workspace, {}) : null;
    const session = sideParentSessionId
      ? await mutOpenSideChat.runAsHeadlessPromise(workspace, sideParentSessionId, selection, {})
      : await mutCreateChatSession.runAsHeadlessPromise(workspace, created?.id ?? projectId, selection.harness, {
        profile: selection.profile,
        model: selection.model,
        serviceTier: selection.serviceTier,
        permissionMode: selection.permissionMode,
        planMode,
        reasoningLevel: selection.reasoningLevel,
        disabledLitSources: draftLitSources ?? undefined,
      }, {});
    const name = newProjectDraft?.name.trim();
    if (created && name) {
      await mutUpdateProject.runAsHeadlessPromise(workspace, session.projectId, { name }, {})
        .catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
    }
    setLitDraft({ projectId, disabled: null });
    if (sideParentSessionId && draftLitSources !== null) {
      await mutSetChatLitSources.runAsHeadlessPromise(workspace, session.id, draftLitSources, {});
    }
    const here = session.projectId === projectId;
    if (here && isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit) {
      setSessions((cur) => [session, ...cur.filter((row) => row.id !== session.id)]);
      if (!queryClient.getQueryData(sessionsOptions.queryKey)) void syncSessionList(true);
    }
    if (isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit && composerScopeRef.current === scope) {
      if (launchMessage) flushSync(() => setLaunch((current) => current?.message === launchMessage ? { ...current, sessionId: session.id } : current));
      onActiveSessionChangeRef.current(session.id, { replace: true, projectId: session.projectId, launching: Boolean(launchMessage) });
      composerScopeRef.current = { ...scope, activeId: session.id };
    }
    return session;
  }

  function exitBashMode() {
    const next = withoutBashPrefix(draft);
    composerRef.current?.setText(next, next.length);
  }

  async function runShell() {
    if (switchingAgent) return;
    const command = shellCommand;
    if (!command) return;
    setSettingsError(null);
    if (busy) {
      setSettingsError(m.chat_bash_busy());
      return;
    }
    const originalDraft = draft;
    const sourceScope = composerScopeRef.current;
    let sourceSessionId = activeId;
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return current.projectId === sourceScope.projectId
        && current.activeId === sourceSessionId
        && current.mainView === sourceScope.mainView;
    };
    const restoreDraft = () => {
      if (!inSourceScope()) return;
      setDraft((value) => value || originalDraft);
    };
    setDraft("");
    setSkillMenuDismissed(false);
    let sid = activeId;
    if (!sid) {
      if (!canRun || !composerSelection) {
        restoreDraft();
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        const planMode = effectiveCommandPlanMode(
          planActivation,
          undefined,
          planModeOverrideRef.current,
        );
        sid = (await openNewSession(composerSelection, planMode)).id;
        sourceSessionId = sid;
        if (inSourceScope()) setSessionOverride({});
      } catch (err) {
        restoreDraft();
        const detail = err instanceof Error ? err.message : String(err);
        if (inSourceScope()) setSettingsError(m.chat_bash_failed({ error: ltr(detail) }));
        return;
      }
    }
    if (inSourceScope() && sessionFilter === "archived") setSessionFilter("active");
    const localId = `${LOCAL_PREFIX}shell-${Date.now()}`;
    dispatch({ type: "localShell", sessionId: sid, id: localId, command });
    if (inSourceScope()) pinTranscriptToBottom();
    try {
      const { message } = await mutRunShellCommand.runAsHeadlessPromise(workspace, sid, command, {});
      dispatch({ type: "upsertMessage", sessionId: sid, message });
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      dispatch({
        type: "localShell",
        sessionId: sid,
        id: localId,
        command,
        error: m.chat_bash_failed({ error: ltr(detail) }),
      });
    }
  }

  function stop() {
    if (!activeId) return;
    const { cancelled, allIdle } = composers.cancelPendingSends(activeId);
    if (cancelled && (allIdle || !serverBusy)) return;
    mutInterruptChat.runWithOptions(workspace, activeId, {
      onError: (error) => setSettingsError(m.chat_stop_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  const recoverFailedTurn = useCallback(
    async (turnId: string, action: "retry" | "continue") => {
      if (!activeId || recoveringTurnRef.current) return;
      recoveringTurnRef.current = true;
      setSettingsError(null);
      setRecoveringTurnId(turnId);
      try {
        const turnOpts = recoveryTurnOptions({
          model: recoveryOverrides.model,
          serviceTier: recoveryOverrides.serviceTier,
          permissionMode: recoveryOverrides.permissionMode,
          planMode: recoveryOverrides.planMode,
          reasoningLevel: recoveryOverrides.reasoningLevel,
        });
        const sessionId = activeId;
        const response = await mutRecoverChatTurn.runAsHeadlessPromise(workspace, sessionId, turnId, action, turnOpts, {});
        if (response.turn.existing) await reseedSession(sessionId);
        setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
      } catch (error) {
        setSettingsError(m.chat_recover_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }));
      } finally {
        recoveringTurnRef.current = false;
        setRecoveringTurnId(null);
      }
    },
    [workspace, activeId, recoveryOverrides, reseedSession],
  );
  const signIn = useAgentSignIn();
  const agentName = activeHarness?.profile?.name ?? (activeHarness && harnessDisplayName(activeHarness));
  const accountOf = (entry: { harness: string; profile?: string | null }) =>
    activeHarness && entry.harness === activeHarness.id && (entry.profile ?? null) === (activeHarness.profile?.id ?? null);
  const usageLimit = composerSelection && limitFor(composerSelection);
  const limitName = usageLimit?.model && selectedModel ? harnessModelLabel(selectedModel) : usageLimit?.model ?? agentName;
  const limitRetry = usageLimit && activeHarness && limitTurn?.turnId && limitTurn.recoveryAction
    && (!limitTurn.harness
      || (limitTurn.harness === activeHarness.id && (limitTurn.profile ?? null) === (activeHarness.profile?.id ?? null)))
    ? { turnId: limitTurn.turnId, action: limitTurn.recoveryAction }
    : undefined;
  const clearLimit = useMutate(mutClearUsageLimit);

  const compaction = messages.at(-1)?.parts.find((part) => part.tool === "compacted")?.state?.status;
  const compacting = compaction === "running" || (compaction === "completed" && !usageLimit && !limitTimerStopped);
  const sentBehindCompaction = compacting && queued[0] && queued[0].dispatchState === "queued" ? queued[0] : null;
  const parked = sentBehindCompaction ? queued.slice(1) : queued;
  const pendingSent = sentBehindCompaction ? [sentBehindCompaction, ...unreadSteers] : unreadSteers;
  const firstBlockedQueueIndex = parked.findIndex((item) => item.dispatchState === "blocked");

  const composerSignedOut = activeHarness?.authState === "needsLogin" && (activeHarness.id !== "claude-code" || Boolean(activeHarness.profile) || activeHarness.loginEligible);
  const signedOutTurn = composerSignedOut && messages.at(-1)?.parts.find((part) => part.id === "turn-recovery" && isSignInFailure(part));
  const signInTurn = signedOutTurn ? signedOutTurn.state?.input : undefined;
  const signInRecovery = parseRecoveryAction(signInTurn?.recoveryAction);
  const composerSignIn = composerSignedOut ? signIn(activeHarness, () => {
    if (signInTurn?.turnId && (signInRecovery === "retry" || signInRecovery === "continue")) {
      void recoverFailedTurn(signInTurn.turnId, signInRecovery);
    }
  }) : undefined;
  const failedAgent = (input: FailureInput) => input.harness
    ? selectionHarness(harnesses, { harness: input.harness, profile: input.profile ?? null }) ?? (input.harness === activeHarness?.id ? activeHarness : undefined)
    : activeHarness;
  const failureActions: FailureActions | undefined = activeHarness && {
    agent: failedAgent,
    fix: (cause, input) => {
      if (cause === "sign_in") {
        const agent = failedAgent(input);
        const action = parseRecoveryAction(input.recoveryAction);
        if (agent && harnessKey(agent) === harnessKey(activeHarness) && composerSignIn) return undefined;
        return signIn(agent, () => { if (input.turnId && (action === "retry" || action === "continue")) void recoverFailedTurn(input.turnId, action); });
      }
      if (cause === "model_unavailable" || cause === "usage_limit") return () => setModelPickerRequest((request) => request + 1);
      if (cause === "context_full" && activeHarness.supportsCompaction) return () => void compactSession();
      return undefined;
    },
  };

  const forkTurn = useCallback(
    (messageId: string, text: string) => {
      if (!activeId || busy || !activeHarness?.agentReady) return;
      const sid = activeId;
      pinTranscriptToBottom();
      mutForkChatTurn.runWithOptions(workspace, { id: sid, projectId }, messageId, text, {
        onError: (err) => {
          const detail = err instanceof Error ? err.message : String(err);
          dispatch({ type: "localError", sessionId: sid, text: m.chat_resend_failed({ error: ltr(detail) }) });
        },
      });
    },
    [workspace, activeId, projectId, busy, activeHarness?.agentReady, pinTranscriptToBottom, dispatch],
  );

  const selectBranch = useCallback(
    (leafId: string) => {
      if (!activeId || busy) return;
      const sid = activeId;
      mutSelectChatBranch.runWithOptions(workspace, sid, leafId, {
        onError: (err) => {
          const detail = err instanceof Error ? err.message : String(err);
          dispatch({ type: "localError", sessionId: sid, text: m.chat_switch_fork_failed({ error: ltr(detail) }) });
        },
      });
    },
    [workspace, activeId, busy, dispatch],
  );

  const forkedForNonce = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (!focusedMessage || focusedMessage.sessionId !== activeId || busy) return;
    if (forkedForNonce.current === focusedMessage.nonce) return;
    const { messageId } = focusedMessage;
    if (messages.some((message) => message.id === messageId)) {
      forkedForNonce.current = focusedMessage.nonce;
      return;
    }
    if (!allMessages.some((message) => message.id === messageId)) return;
    forkedForNonce.current = focusedMessage.nonce;
    const previous = activeLeafRef.current;
    if (focusedMessage.query && previous) {
      setBranchReturn((current) => current?.sessionId === activeId ? current : { sessionId: activeId, leafId: previous });
    }
    selectBranch(messageId);
  }, [focusedMessage, activeId, busy, messages, allMessages, selectBranch]);
  const restoreSearchBranch = useCallback(() => {
    if (!branchReturn || branchReturn.sessionId !== activeId) return;
    selectBranch(branchReturn.leafId);
    setBranchReturn(null);
  }, [branchReturn, activeId, selectBranch]);
  const searchedPart = useMemo(() => {
    if (focusedMessage?.sessionId !== activeId || !focusedMessage.partId) return;
    const message = allMessages.find((message) => message.id === focusedMessage.messageId);
    return message && findPartById(message.parts, focusedMessage.partId);
  }, [focusedMessage, activeId, allMessages]);
  const allMessagesRef = useRef(allMessages);
  allMessagesRef.current = allMessages;
  const respond = useCallback(
    (answer: RespondReq): Promise<boolean> => {
      if (!activeId) return Promise.resolve(false);
      const deliver = () => mutRespondChat.runAsHeadlessPromise(workspace, { id: activeId, projectId }, answer, {}).then(() => true, (error: unknown) => {
        showAlert(error instanceof Error ? error.message : String(error), "error");
        return false;
      });
      const endTurnApproval = () => {
        const prompt = allMessagesRef.current
          .map((message) => findPartById(message.parts, answer.promptId))
          .find(Boolean)?.prompt;
        return prompt?.kind === "permission" && !prompt.nativeId;
      };
      const bypass = answer.approve === true
        && (answer.resumeMode === "bypassPermissions" || (!answer.resumeMode && endTurnApproval()));
      return new Promise((resolve) =>
        withFullAccessRef.current(bypass, () => void deliver().then(resolve), () => resolve(false)));
    },
    [workspace, activeId, projectId],
  );

  const questions = useQuestions(activeId, pendingQuestions, respond);

  const openSwarmQuestions = useMemo(
    () => (swarmQuestions && !swarmQuestions.hidden
      ? swarmQuestions.questions.filter((q) => q.status === "open" && q.audience === "operator")
      : []),
    [swarmQuestions],
  );
  const swarmMemberById = useMemo(
    () => new Map((swarmQuestions?.members ?? []).map((member) => [member.id, member])),
    [swarmQuestions?.members],
  );
  const [swarmQuestionSelectedId, setSwarmQuestionSelectedId] = useState<string | null>(null);
  const [swarmQuestionDrafts, setSwarmQuestionDrafts] = useState<Record<string, { picked: string[]; note: string }>>({});
  const [swarmUnconfirmedSends, setSwarmUnconfirmedSends] = useState<Record<string, string>>({});
  const swarmPendingClientTurnsRef = useRef<Map<string, ComposerStash["pendingClientTurn"]>>(new Map());
  const [swarmQuestionBusyKeys, setSwarmQuestionBusyKeys] = useState<ReadonlySet<string>>(() => new Set());
  const swarmFocusId = swarmQuestions?.focusId ?? null;
  const swarmFocusNonce = swarmQuestions?.focusNonce ?? 0;
  useEffect(() => {
    if (swarmFocusId && swarmFocusNonce > 0) setSwarmQuestionSelectedId(swarmFocusId);
  }, [swarmFocusId, swarmFocusNonce]);

  const activeSwarmQuestionIndex = useMemo(() => {
    if (questions.part !== null || openSwarmQuestions.length === 0) return -1;
    if (swarmQuestionSelectedId) {
      const idx = openSwarmQuestions.findIndex((q) => q.id === swarmQuestionSelectedId);
      if (idx >= 0) return idx;
    }
    return 0;
  }, [questions.part, openSwarmQuestions, swarmQuestionSelectedId]);
  const activeSwarmQuestion = activeSwarmQuestionIndex >= 0 ? openSwarmQuestions[activeSwarmQuestionIndex] : null;
  const activeSwarmDraftKey = swarmQuestions && activeSwarmQuestion
    ? `${swarmQuestions.swarmId}:${activeSwarmQuestion.id}`
    : null;
  const activeSwarmDraft = activeSwarmDraftKey
    ? (swarmQuestionDrafts[activeSwarmDraftKey] ?? { picked: [], note: "" })
    : { picked: [], note: "" };
  const activeSwarmPart = useMemo<ChatPart | null>(() => {
    if (!activeSwarmQuestion) return null;
    const sameTitleAndBody = activeSwarmQuestion.body.trim() === activeSwarmQuestion.title.trim();
    return {
      id: activeSwarmQuestion.id,
      type: "prompt",
      prompt: {
        kind: "question",
        header: activeSwarmQuestion.askerKind === "member" ? undefined : (sameTitleAndBody ? undefined : activeSwarmQuestion.title),
        question: sameTitleAndBody ? activeSwarmQuestion.title : activeSwarmQuestion.body,
        options: (activeSwarmQuestion.options ?? []).map((opt) => ({
          label: opt.label,
          description: opt.description ?? undefined,
        })),
        multiSelect: Boolean(activeSwarmQuestion.multiSelect),
        resolved: false,
      },
    };
  }, [activeSwarmQuestion]);
  const swarmQuestionBusy = activeSwarmDraftKey !== null && swarmQuestionBusyKeys.has(activeSwarmDraftKey);
  const swarmQuestionsPaused = Boolean(swarmQuestions?.paused);
  const activeSwarmUnconfirmedSend = activeSwarmDraftKey ? (swarmUnconfirmedSends[activeSwarmDraftKey] ?? null) : null;
  const submitSwarmAnswer = useCallback(
    async (answers: string[], note: string) => {
      if (!swarmQuestions || swarmQuestions.paused || !activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
      const trimmed = note.trim();
      if (answers.length === 0 && !trimmed) return;
      const qid = activeSwarmQuestion.id;
      const key = activeSwarmDraftKey;
      setSwarmQuestionBusyKeys((prev) => new Set(prev).add(key));
      try {
        await workspace.api.answerSwarmQuestion(swarmQuestions.swarmId, qid, {
          answers,
          note: trimmed || undefined,
        });
        swarmPendingClientTurnsRef.current.delete(key);
        setSwarmUnconfirmedSends((prev) => {
          if (!(key in prev)) return prev;
          const next = { ...prev };
          delete next[key];
          return next;
        });
        setSwarmQuestionDrafts((prev) => {
          const next = { ...prev };
          delete next[key];
          return next;
        });
      } catch (error) {
        showAlert(error instanceof Error ? error.message : String(error), "error");
      } finally {
        setSwarmQuestionBusyKeys((prev) => {
          if (!prev.has(key)) return prev;
          const next = new Set(prev);
          next.delete(key);
          return next;
        });
      }
    },
    [swarmQuestions, activeSwarmQuestion, activeSwarmDraftKey, swarmQuestionBusyKeys, workspace.api],
  );
  const pickSwarmOption = useCallback(
    (label: string) => {
      if (!activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionsPaused || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
      const key = activeSwarmDraftKey;
      const cur = swarmQuestionDrafts[key] ?? { picked: [], note: "" };
      if (activeSwarmQuestion.multiSelect) {
        const picked = cur.picked.includes(label)
          ? cur.picked.filter((item) => item !== label)
          : [...cur.picked, label];
        setSwarmQuestionDrafts((prev) => ({ ...prev, [key]: { ...cur, picked } }));
        return;
      }
      void submitSwarmAnswer([label], cur.note);
    },
    [activeSwarmQuestion, activeSwarmDraftKey, swarmQuestionsPaused, swarmQuestionBusyKeys, swarmQuestionDrafts, submitSwarmAnswer],
  );
  const setSwarmQuestionNote = useCallback(
    (note: string) => {
      if (!activeSwarmDraftKey) return;
      const key = activeSwarmDraftKey;
      setSwarmQuestionDrafts((prev) => {
        const cur = prev[key] ?? { picked: [], note: "" };
        return { ...prev, [key]: { ...cur, note } };
      });
    },
    [activeSwarmDraftKey],
  );
  const askDirectorFromSwarmQuestion = async () => {
    if (!activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
    const text = activeSwarmDraft.note.trim();
    if (!text) return;
    const qid = activeSwarmQuestion.id;
    const key = activeSwarmDraftKey;
    setSwarmQuestionBusyKeys((prev) => new Set(prev).add(key));
    try {
      await send({
        starter: `Re \`${qid}\`: ${text}`,
        preserveComposer: true,
        pendingTurnSlot: {
          get: () => swarmPendingClientTurnsRef.current.get(key) ?? null,
          set: (value) => {
            if (value) swarmPendingClientTurnsRef.current.set(key, value);
            else swarmPendingClientTurnsRef.current.delete(key);
          },
        },
        onUnconfirmedSend: (error) => {
          setSwarmUnconfirmedSends((prev) => {
            if (error === null) {
              if (!(key in prev)) return prev;
              const next = { ...prev };
              delete next[key];
              return next;
            }
            return { ...prev, [key]: error };
          });
        },
        onAccepted: () => {
          setSwarmUnconfirmedSends((prev) => {
            if (!(key in prev)) return prev;
            const next = { ...prev };
            delete next[key];
            return next;
          });
          setSwarmQuestionDrafts((prev) => {
            const cur = prev[key] ?? { picked: [], note: "" };
            return { ...prev, [key]: { ...cur, note: "" } };
          });
        },
      });
    } finally {
      setSwarmQuestionBusyKeys((prev) => {
        if (!prev.has(key)) return prev;
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const askingNative = questions.part !== null;
  const askingSwarm = !askingNative && activeSwarmPart !== null;
  const asking = askingNative || askingSwarm;
  const autoCompactOffered = cacheCold && !busy && !asking && !bashMode && !!activeHarness?.supportsCompaction;
  const showQuestion = questions.show;
  const searchedPartId = focusedMessage?.sessionId === activeId ? focusedMessage.partId : undefined;
  useEffect(() => {
    if (searchedPartId) showQuestion(searchedPartId);
  }, [searchedPartId, showQuestion]);

  useEffect(() => {
    if (contentLoading || historyLoading || !focusedMessage?.query || focusedMessage.sessionId !== activeId || openedSearchNonce === focusedMessage.nonce) return;
    const message = messages.find((message) => message.id === focusedMessage.messageId);
    if (!message) return;
    openedSearchNonce = focusedMessage.nonce;
    const part = focusedMessage.partId ? findPartById(message.parts, focusedMessage.partId) : undefined;
    handedOffSearchNonce = (focusedMessage.spawnPartId ? openSubagent : part?.prompt?.kind === "plan" && openPlan) ? focusedMessage.nonce : undefined;
    if (focusedMessage.spawnPartId) openSubagent?.(focusedMessage.spawnPartId, undefined, "preview");
    else if (part?.prompt?.kind === "plan") openPlan?.(part.prompt.plan ?? "", part.id, "preview");
  }, [contentLoading, historyLoading, focusedMessage, activeId, messages, openSubagent, openPlan]);
  useLayoutEffect(() => {
    if (!focusedMessage?.query || !focusedMessage.partId || focusedMessage.sessionId !== activeId) return;
    const root = threadRef.current?.closest(".chat-pane")?.querySelector<HTMLElement>(`.chat-prompt-questions [data-part-id="${CSS.escape(focusedMessage.partId)}"]`);
    if (!root || !("highlights" in CSS) || typeof Highlight === "undefined") return;
    const name = embedded ? "side-chat-search-prompt" : "chat-search-prompt";
    const highlight = new Highlight(...chatSearchRanges(root, focusedMessage.query));
    CSS.highlights.set(name, highlight);
    root.scrollIntoView({ block: "nearest" });
    return () => { if (CSS.highlights.get(name) === highlight) CSS.highlights.delete(name); };
  }, [focusedMessage, activeId, questions.part, embedded]);

  function cancelQueued(itemId: string) {
    if (!activeId) return;
    mutCancelQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_remove_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function retryQueued(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutRetryQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_retry_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function steerQueued(itemId: string) {
    if (!activeId) return;
    setSettingsError(null);
    mutSteerQueuedMessage.runWithOptions(workspace, activeId, itemId, {
      onError: (error) => setSettingsError(m.chat_steer_queued_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  useHotkey("Escape", () => {
    if (commandRegion() !== (embedded ? "right" : "left")) return;
    stop();
    composerRef.current?.focus();
  }, { enabled: busy && mainView === "chat", preventDefault: true, stopPropagation: false, conflictBehavior: "allow" });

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

  function stopNotifyingParent(session: ChatSession) {
    mutPatchChatSession.run(workspace, session, { notifyParent: false });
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
        const active = !machine && session.id === railActiveId;
        if (active && !lastOfUnnamed) onActiveSessionChangeRef.current(null, { replace: true });
        mutDeleteChatSession.runWithOptions(target, session, { onSuccessData: () => {
          if (!machine) forgetSession(session.id);
          if (!lastOfUnnamed) return;
          target.setScopedQueryData(target.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          target.invalidation.removeProject(session.projectId);
          if (active) void navigate({ to: "/projects", replace: true });
        } });
      },
    });
  }

  const startProjectTask = useCallback(() => {
    setNewProject(null);
    setSessionFilter("active");
    requestNewChatFocus(projectId);
    onActiveSessionChange(null);
  }, [onActiveSessionChange, projectId, requestNewChatFocus]);
  const startNewProject = useCallback(() => {
    startProjectTask();
    setNewProject({ projectId, name: "" });
  }, [projectId, startProjectTask]);
  const startChatIn = useCallback((target: string) => {
    if (sidebarProjects.find((project) => project.id === target)?.unnamed) {
      startNewProject();
      return;
    }
    setNewProject(null);
    setSessionFilter("active");
    requestNewChatFocus(target);
    onActiveSessionChange(null, { projectId: target });
  }, [onActiveSessionChange, sidebarProjects, startNewProject, requestNewChatFocus]);
  const startNewTask = useCallback(async () => {
    if (filteredProject) {
      startChatIn(filteredProject.id);
      return;
    }
    try {
      const activity = await queryClient.fetchQuery({ ...listProjectActivityQuery(), staleTime: 0 });
      const latest = activity.reduce<(typeof activity)[number] | undefined>((current, item) =>
        !current || item.lastActivityAt > current.lastActivityAt ? item : current, undefined);
      startChatIn(latest?.projectId ?? projectId);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  }, [filteredProject, projectId, startChatIn, queryClient, listProjectActivityQuery]);

  const openSpawnedSession = useCallback(
    async (sessionId: string) => {
      const visit = projectVisitRef.current;
      const scope = composerScopeRef.current;
      try {
        const session = await getChatSession(sessionId);
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        setSessionFilter("all");
        onActiveSessionChange(sessionId, { projectId: session.projectId });
      } catch (error) {
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        showAlert(error instanceof Error ? error.message : String(error), "error");
      }
    },
    [onActiveSessionChange, getChatSession],
  );
  const openSpawnedSessionInBackground = useCallback((sessionId: string) => { void openSpawnedSession(sessionId); }, [openSpawnedSession]);
  const recoverFailedTurnInBackground = useCallback((turnId: string, action: "retry" | "continue") => { void recoverFailedTurn(turnId, action); }, [recoverFailedTurn]);

  const newTask = () => {
    if (commandRegion() === "right" && document.querySelector(".right-pane [data-side-chat]")) return;
    startChatIn(projectId);
  };
  useHotkey(appHotkeys["task.new"], newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });
  useHotkey(appHotkeys["chat.find"], openFind, { enabled: mainView === "chat" && !contentInert && (embedded ? searchRegion === "right" : searchRegion !== "right"), requireReset: true, ignoreInputs: false, capture: true, conflictBehavior: "allow" });
  useHotkey("Mod+Shift+Enter", newTask, { enabled: !embedded, requireReset: true, conflictBehavior: "allow" });

  const sessionWaiting = (session: ChatSession) => session.id === activeId && historyQuery.data
    ? hasPendingInput(messages, busy) : session.awaitingInput === true;
  const sessionBusy = (project: Project, session: ChatSession) => project.id === projectId ? state.busySessions.has(session.id) : session.busy;
  const machineRowPrefix = (machine: SidebarMachine | null | undefined) => machine ? `${machine.id}\0` : "";
  const sidebarRowKey = (row: SidebarRow) => row.kind === "chat" ? `${machineRowPrefix(row.machine)}${row.session.id}`
    : row.kind === "inbox" || row.kind === "done" ? row.machine ? `${row.machine.id}\0${row.session.id}` : row.session.id
    : row.kind === "machine" ? `machine:${row.machine.id}`
    : row.kind === "host" ? `host:${row.host}`
    : row.kind === "section" ? `section:${row.section}` : row.kind === "spacer" ? row.kind
    : row.kind === "status" ? `status:${machineRowPrefix(row.machine)}${row.project.id}:${row.empty ?? ""}`
    : `${row.kind}:${machineRowPrefix(row.machine)}${sidebarGroup(row.project)}`;
  const sidebarRows: SidebarRow[] = [];
  const projectEntryIndex = (project: Project, machine: SidebarMachine | null = null) =>
    queriedProjectEntries.findIndex((entry) => entry.machine === machine && entry.project.id === project.id);
  const projectSessions = (project: Project, machine: SidebarMachine | null = null) =>
    !machine && project.id === projectId
      ? sessions
      : projectSessionsQueries[projectEntryIndex(project, machine)]?.data ?? EMPTY_SESSIONS;
  const sidebarListed = (session: ChatSession) => !session.sideParentSessionId && !session.delegate && !session.swarmId;
  const pushProjectRows = (entries: typeof queriedProjectEntries, showMoreUnnamed: boolean) => {
    const projectUnnamedEntries = entries.filter((entry) => entry.project.unnamed);
    const projectNamedEntries = entries.filter((entry) => !entry.project.unnamed);
    projectUnnamedEntries
      .flatMap(({ machine, project }) => projectSessions(project, machine).map((session) => ({ machine, project, session })))
      .filter(({ machine, session }) => sidebarListed(session) && (matchesFilter(sessionFilter, session.archived) || (!machine && session.id === railActiveId)))
      .sort((a, b) => b.session.updatedAt - a.session.updatedAt)
      .forEach(({ machine, project, session }) => sidebarRows.push({ kind: "chat", machine, project, session }));
    if (showMoreUnnamed && unnamedProjects.length > 6) sidebarRows.push({ kind: "more", project: unnamedProjects[0] });
    projectUnnamedEntries.forEach(({ machine, project }) => {
      const query = projectSessionsQueries[projectEntryIndex(project, machine)];
      if (query.error && !projectSessions(project, machine).length) {
        sidebarRows.push({ kind: "status", machine, project, pending: false, error: true, retry: () => void query.refetch() });
      }
    });
    projectNamedEntries.forEach(({ machine, project }) => {
      const group = `${machineRowPrefix(machine)}${sidebarGroup(project)}`;
      const query = projectSessionsQueries[projectEntryIndex(project, machine)];
      const matching = projectSessions(project, machine)
        .filter((session) => sidebarListed(session) && (matchesFilter(sessionFilter, session.archived) || (!machine && session.id === railActiveId)))
        .sort((a, b) => b.updatedAt - a.updatedAt);
      const chatLimit = filteredProject ? Infinity : (chatLimits[group] ?? 6);
      let visible = matching.slice(0, chatLimit);
      const selected = !machine ? matching.find((session) => session.id === railActiveId) : undefined;
      if (selected && !visible.some((session) => session.id === railActiveId)) visible = [...visible.slice(0, chatLimit - 1), selected];
      const collapsed = collapsedProjects.includes(group);
      const projectIsBusy = machine
        ? matching.some((session) => session.busy && session.awaitingInput !== true)
        : matching.some((session) => (sessionBusy(project, session) && !sessionWaiting(session)) || swarmsBySession.get(session.id)?.status === "running");
      sidebarRows.push({ kind: "project", machine, project, collapsed, busy: collapsed && projectIsBusy });
      if (collapsed) return;
      visible.forEach((session) => sidebarRows.push({ kind: "chat", machine, project, session }));
      if (!filteredProject && matching.length > 6) sidebarRows.push({ kind: "more", machine, project });
      if (!visible.length) sidebarRows.push({ kind: "status", machine, project, pending: query.isPending, error: Boolean(query.error), retry: () => void query.refetch() });
    });
  };
  if (sidebarGrouping === "projects") {
    if (!hasGroupedHosts) {
      pushProjectRows(queriedProjectEntries, !filteredProject && ownMachineVisible);
    } else {
      const hostOf = (entry: (typeof queriedProjectEntries)[number]) => entry.machine
        ? entry.machine.host : runtime.kind === "ssh" ? runtime.session.host : null;
      pushProjectRows(queriedProjectEntries.filter((entry) => hostOf(entry) === null), runtime.kind === "local" && ownMachineVisible);
      for (const host of groupedHosts) {
        const ownHost = runtime.kind === "ssh" && runtime.session.host === host;
        const session = ownHost ? machineSelection.sessions.find((item) => item.id === runtime.session.id) ?? runtime.session
          : machineSelection.sessions.find((item) => item.host === host && usable(item.status))
          ?? machineSelection.sessions.find((item) => item.host === host) ?? null;
        const machine = sidebarMachines.find((item) => item.id === session?.id);
        const collapsed = collapsedProjects.includes(`host:${host}`);
        sidebarRows.push({ kind: "host", host, session, workspace: ownHost ? workspace : machine?.workspace ?? null, collapsed });
        if (!session || !usable(session.status) || collapsed) continue;
        if (machine?.error) sidebarRows.push({ kind: "machine", machine, error: machine.error });
        pushProjectRows(queriedProjectEntries.filter((entry) => hostOf(entry) === host), ownHost);
      }
    }
  }
  const chatBusy = ({ machine, project, session }: InboxChat) => machine ? session.busy : sessionBusy(project, session);
  const chatWaiting = ({ machine, session }: InboxChat) => machine ? session.awaitingInput === true : sessionWaiting(session);
  const chatRuns = ({ machine, session }: InboxChat) => (machine?.runsBySession ?? runsBySession).get(session.id) ?? EMPTY_RUNS;
  const chatSwarm = ({ machine, session }: InboxChat) => (machine ? null : (swarmsBySession.get(session.id) ?? null));
  const atWork = (chat: InboxChat) => chatStatusWorking(chatStatus(chat.session, chatBusy(chat), chatWaiting(chat), chatRuns(chat), chatSwarm(chat)));
  const inboxChats = async () => {
    if (filteredProject) {
      const read = (await queryClient.fetchQuery({ ...listChatSessionsQuery(filteredProject.id), staleTime: 0 })).filter(sidebarListed);
      const fetched = new Set(read.map((session) => session.id));
      return listedChats(read.filter((session) => !session.archived), false).filter((chat) => fetched.has(chat.session.id) && !atWork(chat));
    }
    const activeMachines: (SidebarMachine | null)[] = [
      ...(ownMachineVisible ? [null] : []),
      ...sidebarMachines.filter((_, index) => reachable[index]),
    ];
    const lists = await Promise.all(activeMachines.map(async (machine) => {
      const read: ChatSession[] = [];
      let next: SidebarChatCursor | null = null;
      do {
        const page = await (machine?.workspace ?? workspace).queries.readSidebarChatPage("active", next, new AbortController().signal);
        read.push(...page.sessions);
        next = page.next;
      } while (next);
      const fetched = new Set(read.map((session) => session.id));
      return listedChats(read, false, machine).filter((chat) => fetched.has(chat.session.id) && !atWork(chat));
    }));
    return lists.flat().sort((a, b) => b.session.updatedAt - a.session.updatedAt);
  };
  const markBelowDone = async (session: ChatSession, machine: SidebarMachine | null) => {
    const chats = await inboxChats().catch((error: unknown) => {
      showAlert(m.chat_inbox_mark_below_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }), "error");
      return null;
    });
    const at = chats?.findIndex((chat) => chat.machine?.id === machine?.id && chat.session.id === session.id) ?? -1;
    if (at >= 0) chats!.slice(at + 1).forEach((chat) => setArchived(chat.session, true, false, chat.machine));
  };
  const idleChats = async () => {
    const cutoff = Date.now() - 3 * 24 * 60 * 60 * 1000;
    return (await inboxChats()).filter((chat) => chat.session.updatedAt < cutoff);
  };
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
      onConfirm: () => sidebarActions.current.markIdleDone(),
    });
  };
  const listedChats = (listed: readonly ChatSession[], archived: boolean | null, machine: SidebarMachine | null = null): InboxChat[] => {
    const byId = new Map(listed.map((session) => [session.id, session]));
    const selected = machine ? undefined : sessions.find((session) => session.id === railActiveId);
    if (selected && !selected.delegate && !byId.has(selected.id) && (archived === null || selected.archived === archived)) byId.set(selected.id, selected);
    const deleted = (machine?.workspace ?? workspace).deletedSessionIds;
    const projects = machine?.projects ?? sidebarProjects;
    const shown = (session: ChatSession) => !deleted.has(session.id) && (!filteredProject || session.projectId === filteredProject.id);
    return [...byId.values()].filter(shown).sort((a, b) => b.updatedAt - a.updatedAt).flatMap((session) => {
      const project = projects.find((project) => project.id === session.projectId);
      return project ? [{ machine, project, session }] : [];
    });
  };
  const machinesChats = (lists: typeof openLists, archived: boolean) => {
    const chats = lists.flatMap((list, index) => {
      if (index === 0 && !ownMachineVisible) return [];
      return listedChats(list.data?.pages.flatMap((page) => page.sessions) ?? EMPTY_SESSIONS, archived, index ? sidebarMachines[index - 1] : null);
    });
    const cursors = lists.flatMap((list, index) => listReachable(index) ? list.data?.pages.at(-1)?.next ?? [] : []);
    const frontier = cursors.length ? cursors.reduce((newest, cursor) => sortsAfter(newest, cursor) ? cursor : newest) : null;
    const shown = frontier ? chats.filter((chat) => (!chat.machine && chat.session.id === railActiveId) || chat.session.busy || atWork(chat) || !sortsAfter(chat.session, frontier)) : chats;
    return shown.sort((a, b) => b.session.updatedAt - a.session.updatedAt);
  };
  const statusProject = filteredProject ?? currentProject ?? sidebarProjects.at(0);
  const pushListStatus = (list: typeof flatSessions, empty: boolean, emptyText?: string) => {
    const query = filteredProject ? projectSessionsQueries[0] : list;
    const fetchingMore = !filteredProject && list.isFetchingNextPage;
    if (statusProject && (empty || fetchingMore || query.isError)) {
      sidebarRows.push({ kind: "status", project: statusProject, pending: query.isPending || fetchingMore, error: query.isError, empty: emptyText,
        retry: () => filteredProject ? void query.refetch() : retryList(list) });
    }
  };
  let inboxEnd = 0;
  let openEnd = 0;
  if (sidebarGrouping === "inbox" && !allMachinesHidden) {
    const scoped = filteredProject ? projectSessions(filteredProject).filter(sidebarListed) : null;
    const open = scoped ? listedChats(scoped.filter((session) => !session.archived), false) : machinesChats(openLists, false);
    const working = open.filter(atWork);
    working.sort((a, b) => b.session.createdAt - a.session.createdAt);
    const waiting = open.filter((chat) => !working.includes(chat));

    const pushSection = (section: "inbox" | "working", chats: typeof open, count = chats.length) => {
      const collapsed = collapsedInbox.includes(section);
      sidebarRows.push({ kind: "section", section, collapsed, count });
      if (!collapsed) chats.forEach((chat) => sidebarRows.push({
        kind: "inbox",
        section,
        ...chat,
        run: sessionLeadRun(chatRuns(chat), chat.session.id, chat.session.lastRun),
        swarm: chatSwarm(chat)?.status === "running",
      }));
      return collapsed;
    };
    const pushWorking = () => { if (working.length) pushSection("working", working); };
    const pushWaiting = () => {
      const visibleLists = openLists.filter((_, index) => listReachable(index));
      const totals = visibleLists.map((list) => list.data?.pages[0]?.total);
      const openTotal = !scoped && totals.length > 0 && totals.every((total) => total !== undefined) ? totals.reduce((sum, total) => sum + total, 0) : undefined;
      const count = openTotal === undefined ? waiting.length : Math.max(waiting.length, openTotal - working.length);
      if (!pushSection("inbox", waiting, count)) pushListStatus(visibleLists[0] ?? flatSessions, !open.length);
      openEnd = sidebarRows.length;
    };

    for (const machine of sidebarMachines) {
      if (machine.error && (machine.status === null || usable(machine.status))) sidebarRows.push({ kind: "machine", machine, error: machine.error });
    }
    if (workingPlace === "above") pushWorking();
    pushWaiting();
    if (workingPlace === "below") pushWorking();
    inboxEnd = sidebarRows.length;
    if (workingPlace === "bottom") pushWorking();
    const scopedDone = scoped ? listedChats(scoped.filter((session) => session.archived), true) : null;
    const doneCount = scopedDone ? scopedDone.length : doneLists.reduce((sum, list, index) => {
      if (!listReachable(index)) return sum;
      const archived = list.data?.pages;
      return sum + (openLists[index].data?.pages[0]?.totals?.archived ?? archived?.[0]?.total ?? archived?.flatMap((page) => page.sessions).length ?? 0);
    }, 0);
    sidebarRows.push({ kind: "section", section: "done", collapsed: !doneExpanded, count: doneCount });
    const doneStart = sidebarRows.length;
    if (doneExpanded) {
      const done = scopedDone ?? machinesChats(doneLists, true);
      done.forEach((chat) => sidebarRows.push({ kind: "done", ...chat }));
      const firstDoneList = doneLists.find((_, index) => listReachable(index)) ?? doneLists[0];
      pushListStatus(firstDoneList, !done.length, m.chat_inbox_done_empty());
    }

    const seen = new Set<string>();
    const unique = sidebarRows.filter((row) => !("session" in row) || (!seen.has(sidebarRowKey(row)) && Boolean(seen.add(sidebarRowKey(row)))));
    sidebarRows.splice(0, sidebarRows.length, ...unique);

    const heightOf = (rows: SidebarRow[]) => rows.reduce((total, row) => total + sidebarRowHeight(row), 0);
    const height = heightOf(sidebarRows.slice(0, doneStart)) + Math.min(heightOf(sidebarRows.slice(doneStart)), DONE_PREVIEW_HEIGHT);
    if (height < railHeight) sidebarRows.splice(inboxEnd, 0, { kind: "spacer", height: railHeight - height });
  }
  const sidebarScrollable = sidebarGrouping !== "projects" || sidebarExpanded || Boolean(filteredProject) || hasGroupedHosts;
  const inboxPinned = sidebarScrollable && sidebarRows[inboxEnd]?.kind === "spacer";
  const initialRows = sidebarScrollable ? [] : fitSidebarRows(sidebarRows, railHeight, railActiveId);
  const showProjectMore = sidebarGrouping === "projects" && !sidebarExpanded && !filteredProject && (
    (ownMachineVisible && shownProjects.length < sortedProjects.length) || (!sidebarScrollable && initialRows.length < sidebarRows.length)
  );
  const defaultRows = !sidebarScrollable && showProjectMore
    ? fitSidebarRows(sidebarRows, Math.max(0, railHeight - 38), railActiveId) : initialRows;
  const defaultRowsHeight = defaultRows.reduce((height, row) => height + sidebarRowHeight(row), 0);
  const sidebarVirtualizer = useVirtualizer({
    useFlushSync: false,
    count: sidebarRows.length,
    getScrollElement: () => railBodyRef.current,
    getItemKey: (index) => sidebarRowKey(sidebarRows[index]),
    estimateSize: (index) => sidebarRowHeight(sidebarRows[index]),
    overscan: 5,
    rangeExtractor: (range) => {
      const pinned = sidebarRows.flatMap((row, index) => row.kind === "section" || (inboxPinned && index < inboxEnd) ? [index] : []);
      const indexes = [...new Set([...pinned, ...railFlightIndexes, ...defaultRangeExtractor(range)])].sort((a, b) => a - b);
      const focused = sidebarRows.findIndex((row) => sidebarRowKey(row) === focusedSidebarRow);
      return focused < 0 || indexes.includes(focused) ? indexes : [...indexes, focused].sort((a, b) => a - b);
    },
    enabled: sidebarScrollable && railOpen && !embedded,
  });

  let railTop = 0;
  const railTops = sidebarRows.map((row) => (railTop += sidebarRowHeight(row)) - sidebarRowHeight(row));
  const railLayout = new Map(sidebarRows.map((row, index) => [sidebarRowKey(row), { row, top: railTops[index] }]));
  const railCommitted = useRef<{ grouping: SidebarGrouping; filter: string; layout: typeof railLayout; scrollTop: number } | null>(null);
  const railGhosts = useRef(new Map<string, { row: SidebarRow; top: number }>());
  const [, setRailGhostsSettled] = useState(0);
  const railReducedMotion = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const railFilter = `${filteredProject?.id ?? ""}\0${allMachineKeys.filter(machineSelection.isMachineVisible).join("\0")}`;
  const railSameList = railCommitted.current?.grouping === sidebarGrouping && railCommitted.current.filter === railFilter && sidebarScrollable && !railReducedMotion;
  if (!railSameList) railGhosts.current.clear();
  const railFlight = useRef(new Map<string, number>());
  const railReturns = useRef(new Map<string, number>());
  const now = performance.now();
  for (const [key, until] of railFlight.current) if (until < now) railFlight.current.delete(key);
  for (const [key, ghost] of railGhosts.current) {
    if (!railLayout.has(key)) continue;
    railGhosts.current.delete(key);
    railReturns.current.set(key, ghost.top);
    railFlight.current.set(key, now + RAIL_MOVE_MS);
  }
  if (railSameList && railSettled(railCommitted.current!.layout)) {
    const viewTop = sidebarVirtualizer.scrollOffset ?? 0;
    for (const [key, was] of railCommitted.current?.layout ?? []) {
      const onScreen = was.top < viewTop + railHeight && was.top + sidebarRowHeight(was.row) > viewTop;
      if (!onScreen || was.row.kind === "spacer") continue;
      const next = railLayout.get(key);
      if (!next) railGhosts.current.set(key, was);
      else if (next.top !== was.top) railFlight.current.set(key, now + RAIL_MOVE_MS);
    }
  }
  const railFlightIndexes = sidebarRows.flatMap((row, index) => railFlight.current.has(sidebarRowKey(row)) ? [index] : []);
  const sidebarVirtualItems = sidebarVirtualizer.getVirtualItems();

  const railReveal = useRef<RailSection | null>(null);
  const railRest = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const previous = railCommitted.current;
    const body = railBodyRef.current;
    railCommitted.current = { grouping: sidebarGrouping, filter: railFilter, layout: railLayout, scrollTop: body?.scrollTop ?? 0 };
    if (!body) return;

    const reveal = railReveal.current;
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === reveal);
    if (reveal && start >= 0) {
      railReveal.current = null;
      let end = start;
      while (end + 1 < sidebarRows.length && sidebarRows[end + 1].kind !== "section") end++;
      const sectionTop = railTops[start];
      const shown = Math.min(railTops[end] + sidebarRowHeight(sidebarRows[end]), sectionTop + sidebarRowHeight(sidebarRows[start]) + DONE_PREVIEW_HEIGHT);
      const target = Math.min(sectionTop, shown + railStickyBottom(reveal) - body.clientHeight);
      if (target > body.scrollTop) body.scrollTo({ top: target, behavior: railReducedMotion ? "instant" : "smooth" });
    }

    const viewTop = body.getBoundingClientRect().top;
    syncRailPins();
    const pinned = [...railPins.current?.querySelectorAll<HTMLElement>("[data-pin]") ?? []].filter((pin) => pin.style.visibility === "visible");
    const shown = [
      ...[...body.querySelectorAll<HTMLElement>("[data-rail-key]")].filter((el) => el.style.visibility !== "hidden").map((el) => ({ el, key: el.dataset.railKey! })),
      ...pinned.map((el) => ({ el, key: `section:${el.dataset.pin}` })),
    ];
    const rows = shown.map(({ el, key }) => {
      const transform = el.getAnimations().length ? getComputedStyle(el).transform : "none";
      const drawn = transform === "none" ? 0 : new DOMMatrixReadOnly(transform).m42;
      return { el, key, drawn, at: el.getBoundingClientRect().top - viewTop - drawn };
    });
    const before = railRest.current;
    railRest.current = new Map(rows.map(({ key, at }) => [key, at]));

    if (!previous || previous.grouping !== sidebarGrouping || previous.filter !== railFilter || previous.layout === railLayout || !railSettled(previous.layout)) return;
    const changed = previous.layout.size !== railLayout.size || [...railLayout].some(([key, { top }]) => previous.layout.get(key)?.top !== top);
    if (!changed) return;
    if (railReducedMotion) return;

    const delay = 0;

    const moves: { el: HTMLElement; key: string; at: number; offset: number; from: number | undefined }[] = [];
    for (const { el, key, drawn, at } of rows) {
      const known = previous.layout.get(key)?.top;
      const returning = railReturns.current.get(key);
      const was = returning !== undefined ? returning - previous.scrollTop : before.get(key) ?? (known === undefined ? undefined : known - previous.scrollTop);
      if (was === undefined) {
        el.animate([{ opacity: 0 }, { opacity: 1 }], { id: "rail-arrive", duration: RAIL_FADE_MS, delay, easing: "ease-out", fill: "backwards" });
        continue;
      }
      if (el.getAnimations().some((animation) => animation.id === "rail-arrive")) continue;
      moves.push({ el, key, at, offset: was + drawn - at, from: returning ?? known });
    }

    const move = { duration: RAIL_MOVE_MS, delay, easing: RAIL_EASE, fill: "backwards" } as const;
    const heightOf = (key: string) => sidebarRowHeight(railLayout.get(key)!.row);
    const offsets = new Map(moves.map(({ key, offset }) => [key, offset]));
    for (const { el, key, at, offset, from } of moves) {
      el.getAnimations().forEach((animation) => animation.cancel());
      if (Math.abs(offset) < 0.5) continue;
      el.animate([{ transform: `translateY(${offset}px)` }, { transform: "none" }], move);

      const to = railLayout.get(key)!.top;
      const passed = from === undefined ? 0 : [...railLayout].filter(([other, { top }]) => {
        const otherWas = previous.layout.get(other)?.top;
        return other !== key && otherWas !== undefined && (otherWas < from) !== (top < to);
      }).length;
      if (passed < 2) continue;
      const height = heightOf(key);
      const frames = Array.from({ length: 25 }, (_, step) => {
        const progress = railEase(step / 24);
        const top = at + offset * (1 - progress);
        const covered = rows.reduce((sum, other) => {
          if (other.key === key) return sum;
          const otherTop = other.at + (offsets.get(other.key) ?? 0) * (1 - progress);
          return sum + Math.max(0, Math.min(top + height, otherTop + heightOf(other.key)) - Math.max(top, otherTop));
        }, 0);
        return { offset: step / 24, opacity: 1 - 0.8 * Math.min(1, covered / height) };
      });
      el.animate(frames, { ...move, easing: "linear" });
    }

    railReturns.current.clear();

    const scrolled = previous.scrollTop - body.scrollTop;
    for (const el of body.querySelectorAll<HTMLElement>("[data-rail-ghost]:not([data-fading])")) {
      el.dataset.fading = "";
      const key = el.dataset.railGhost!;
      const held = `translateY(${-scrolled}px)`;
      el.animate([{ opacity: 1, transform: held }, { opacity: 0, transform: held }], { duration: RAIL_FADE_MS / 2, easing: "ease-out", fill: "forwards" }).finished.then(() => {
        railGhosts.current.delete(key);
        setRailGhostsSettled((settled) => settled + 1);
      }, () => {});
    }

    if (railFlight.current.size) {
      const landed = window.setTimeout(() => setRailGhostsSettled((settled) => settled + 1), RAIL_MOVE_MS + 20);
      return () => window.clearTimeout(landed);
    }
  });
  const pendingSidebarFocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (pendingSidebarFocus.current === null) return;
    const rows = railBodyRef.current?.parentElement?.querySelectorAll<HTMLElement>(`[data-index="${pendingSidebarFocus.current}"] [data-sidebar-keyboard-row]`) ?? [];
    const row = [...rows].find((el) => getComputedStyle(el).visibility !== "hidden");
    if (row) {
      pendingSidebarFocus.current = null;
      row.focus();
    }
  });
  const lastVisibleIndex = sidebarVirtualizer.range?.endIndex ?? -1;
  const listReachableRef = useRef(listReachable);
  listReachableRef.current = listReachable;
  useEffect(() => {
    if (!railOpen || embedded || sidebarGrouping === "projects" || filteredProject) return;
    const page = (query: typeof flatSessions, end: number) => {
      if (lastVisibleIndex >= end - 6 && query.hasNextPage && !query.isFetching && !query.isError) void query.fetchNextPage();
    };
    if (!collapsedInbox.includes("inbox")) openLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, openEnd); });
    if (doneExpanded) doneLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, sidebarRows.length); });
  }, [sidebarGrouping, filteredProject, railOpen, embedded, lastVisibleIndex, openEnd, openLists, collapsedInbox, doneExpanded, doneLists, sidebarRows.length]);
  const sidebarMachine = (id: string | null) => sidebarMachines.find((machine) => machine.id === id) ?? null;
  const showOn = (machine: string, href: string) => {
    machineSelection.open(machine, href).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  };
  const toggleCollapsed = (group: string) => {
    const next = collapsedProjects.includes(group) ? collapsedProjects.filter((id) => id !== group) : [...collapsedProjects, group];
    setCollapsedProjects(next);
    try { localStorage.setItem(collapsedProjectsKey, JSON.stringify(next)); } catch {}
  };
  const sidebarActions = useRef<SidebarActions>(null!);
  sidebarActions.current = {
    toggleProjectCollapsed: (project, machine) => {
      const group = `${machine ? `${machine}\0` : ""}${sidebarGroup(project)}`;
      toggleCollapsed(group);
    },
    pinProject: (project, machine) => {
      const key = machine ? `${machine}\0${project.id}` : project.id;
      const next = pinnedProjects.includes(key) ? pinnedProjects.filter((id) => id !== key) : [...pinnedProjects, key];
      setPinnedProjects(next);
      try { localStorage.setItem(pinnedProjectsKey, JSON.stringify(next)); } catch {}
    },
    projectRemoved: (project, machine) => { if (!machine && project.id === projectId) void navigate({ to: "/projects" }); },
    openProjectSettings: (project, machine) => {
      if (machine) showOn(machine, projectSettingsLocation(project.id));
      else void navigate({ href: projectSettingsLocation(project.id) });
    },
    newProjectChat: (project, machine) => {
      if (machine) {
        const target = sidebarMachine(machine);
        if (project.unnamed && target) {
          void mutCreateScratchProject.runAsHeadlessPromise(target.workspace, {}).then((created) => {
            requestNewChatFocus(created.id);
            showOn(machine, taskLocation(created.id, null));
          }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
        } else {
          showOn(machine, taskLocation(project.id, null));
        }
        return;
      }
      if (project.unnamed) startNewProject();
      else if (project.id === projectId) startProjectTask();
      else void navigate({ to: "/projects/$projectId/tasks/new", params: { projectId: project.id } });
    },
    openSession: (s, project, machine) => {
      if (machine) { showOn(machine, taskLocation(project.id, s.id)); return; }
      onActiveSessionChange(s.id, { projectId: project.id });
      if (project.id === DEMO_PROJECT_ID) {
        markDemoSessionRead(s.id);
        const experiment = DEMO_EXPERIMENT_LABELS[s.id];
        if (experiment) {
          captureUiEvent({
            name: "demo_experiment_started",
            kind: "curated",
            experiment,
          });
          captureUiEvent({
            name: "first_action",
            surface: "demo",
            action: "open_experiment",
          });
        }
      }
    },
    openExperiment: (s, targetProjectId, experimentId, machine) => {
      const href = taskLocation(targetProjectId, targetProjectId === s.projectId ? s.id : null, { kind: "experiment", experimentId, view: "overview" });
      if (machine) showOn(machine, href);
      else void navigate({ href });
    },
    openChatProjectSettings: (project, machine) => {
      if (machine) showOn(machine, projectSettingsLocation(project.id));
      else sidebarActions.current.openProjectSettings(project, null);
    },
    rename: (s, title, machine) => rename(s, title, sidebarMachine(machine)),
    setArchived: (s, archived, working, machine) => setArchived(s, archived, working, sidebarMachine(machine)),
    markBelowDone: (session, machine) => void markBelowDone(session, sidebarMachine(machine)),
    markIdleDone: async () => (await idleChats()).forEach((chat) => setArchived(chat.session, true, false, chat.machine)),
    moveToProject: (s, project, machine) => {
      const target = sidebarMachine(machine);
      if (target) showOn(target.id, taskLocation(project.id, s.id));
      showCreateProject(target?.workspace ?? workspace, project, s);
    },
    remove: (s, machine) => removeSession(s, sidebarMachine(machine)),
  };
  const openRuntimeDetails = useCallback(() => onSelectMainView("openresearch"), [onSelectMainView]);
  const openSettings = useCallback(() => {
    if (machineSelection.canSwitch) {
      machineSelection.setSettingsMachine(runtime.kind === "ssh" ? runtime.session.host : null);
    }
    onSelectMainView("general");
  }, [machineSelection, onSelectMainView, runtime]);

  const railStickyBottom = (section: RailSection) => {
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === section);
    return sidebarRows.slice(start + 1).reduce((height, row) => height + (row.kind === "section" ? sidebarRowHeight(row) : 0), 0);
  };
  const railGap = inboxPinned ? sidebarVirtualizer.measurementsCache[inboxEnd]?.size ?? 0 : 0;

  const railPins = useRef<HTMLDivElement>(null);
  const railPinState = useRef({ rows: sidebarRows, tops: railTops });
  railPinState.current = { rows: sidebarRows, tops: railTops };
  const syncRailPins = useCallback(() => {
    const body = railBodyRef.current;
    const pins = railPins.current;
    if (!body || !pins) return;
    const { rows, tops } = railPinState.current;
    const viewBottom = body.scrollTop + body.clientHeight;
    const pinned = new Set<string>();
    let below = 0;
    for (let index = rows.length - 1; index >= 0; index--) {
      const row = rows[index];
      if (row.kind !== "section") continue;
      if (tops[index] + sidebarRowHeight(row) <= viewBottom - below + 0.5) break;
      pinned.add(row.section);
      below += sidebarRowHeight(row);
    }
    for (const pin of pins.querySelectorAll<HTMLElement>("[data-pin]")) {
      const shown = pinned.has(pin.dataset.pin!);
      pin.style.visibility = shown ? "visible" : "hidden";
      const inList = body.querySelector<HTMLElement>(`[data-rail-key="section:${pin.dataset.pin}"]`);
      if (!inList) continue;
      inList.style.visibility = shown ? "hidden" : "";
      const [from, to] = shown ? [inList, pin] : [pin, inList];
      if (from.contains(document.activeElement)) to.querySelector<HTMLElement>("[data-sidebar-keyboard-row]")?.focus({ preventScroll: true });
    }
    body.style.setProperty("--rail-pinned", `${below}px`);
    body.toggleAttribute("data-pinned", below > 0);
  }, []);
  useEffect(() => {
    const body = railBodyRef.current;
    body?.addEventListener("scroll", syncRailPins, { passive: true });
    return () => body?.removeEventListener("scroll", syncRailPins);
  }, [syncRailPins, railHeight]);

  // Each row sits at the end of a wrapper that starts at the top of the list, so `sticky`
  // can hold the inbox at the top while the gap below it closes.
  // Wrappers stack in flow, each pulling the next back to the top with a negative margin;
  // WebKit doesn't stick inside absolutely positioned boxes.
  const placeRailRow = (row: SidebarRow, top: number, index: number, ghostKey?: string) => {
    if (row.kind === "spacer") return null;
    const key = sidebarRowKey(row);
    const height = sidebarRowHeight(row);
    const pinTop = !ghostKey && railGap > 0 && index < inboxEnd;
    const wrapper = top + height + (pinTop ? railGap : 0);
    return (
      <div key={ghostKey ? `ghost:${ghostKey}` : key} className={`pointer-events-none ${ghostKey ? "absolute inset-x-0 top-0" : "relative"}`}
        style={{ height: wrapper, marginBottom: ghostKey ? undefined : -wrapper }}>
        {/* A spacer, not a margin: sticky keeps a row's margin box inside its wrapper. */}
        <div style={{ height: top }} />
        <div data-rail-key={ghostKey ? undefined : key} data-rail-ghost={ghostKey} inert={Boolean(ghostKey)}
          className={`${pinTop ? "sticky" : "relative"} ${ghostKey ? "" : "pointer-events-auto"}`}
          style={{ height, top: pinTop ? top : undefined }}>
          {renderRailRow({ row, top, index })}
        </div>
      </div>
    );
  };

  const renderRailRow = ({ row, top, index }: { row: SidebarRow; top: number; index: number }) => {
    if (row.kind === "spacer") return null;
    if (row.kind === "section") {
      const setCollapsed = (collapsed: boolean) => {
        const next = collapsed ? [...collapsedInbox, row.section] : collapsedInbox.filter((id) => id !== row.section);
        setCollapsedInbox(next);
        try { localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(next)); } catch {}
      };
      const toggle = () => {
        const body = railBodyRef.current;
        const pinned = body && top + sidebarRowHeight(row) > body.scrollTop + body.clientHeight - railStickyBottom(row.section) + 1;
        if (row.collapsed || pinned) {
          setCollapsed(false);
          railReveal.current = row.section;
          if (!row.collapsed) setRailGhostsSettled((settled) => settled + 1);
          return;
        }
        setCollapsed(true);
      };
      return (
        <div key={sidebarRowKey(row)} data-index={index} className="relative" style={{ height: sidebarRowHeight(row) }}
          onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}>
          <button data-sidebar-keyboard-row aria-expanded={!row.collapsed} onClick={toggle}
            onPointerEnter={row.section === "done" ? prefetchDone : undefined} onFocus={row.section === "done" ? prefetchDone : undefined}
            className="group/section flex h-full w-full items-end gap-1 rounded-md px-2.25 pb-1.5 text-start text-sm font-medium text-subtext hover:text-text">
            <span>{row.section === "inbox" ? m.sidebar_inbox() : row.section === "working" ? m.chat_inbox_working() : m.chat_inbox_done()}</span>
            {row.section === "done"
              ? row.count > 0 && <span className={`tabular-nums text-muted ${row.collapsed ? "hidden group-hover/section:inline group-focus-visible/section:inline" : ""}`}>{fmtNumber(row.count)}</span>
              : row.collapsed && <span className="tabular-nums text-muted">{fmtNumber(row.count)}</span>}
            <ChevronRight size={14} aria-hidden="true"
              className={`mb-0.5 shrink-0 text-muted transition-transform duration-120 ease-standard motion-reduce:transition-none ${row.collapsed ? "" : "rotate-90"}`} />
            <span aria-hidden="true" className="mb-2.25 ms-1.5 h-px flex-1 bg-border-variant" />
          </button>
        </div>
      );
    }
    const sessionRow = (chat: InboxChat, variant: "list" | "inbox" | "done", leadRun: ShownRun | null, markBelowDone: boolean) => {
      const { machine, project, session: s } = chat;
      const element = (
        <SidebarSessionRow
          key={s.id}
          actions={sidebarActions}
          machine={machine?.id ?? null}
          project={project}
          session={s}
          cardHover={cardHover}
          projectName={sidebarGrouping !== "projects" ? projectLabel(project) : undefined}
          machineName={machine?.host ? machineSelection.machineName(machine.host) : !machine && sidebarMachines.length && runtime.kind === "ssh" ? machineSelection.machineName(runtime.session.host) : undefined}
          active={!machine && s.id === railActiveId && mainView === "chat"}
          busy={chatBusy(chat)}
          waiting={chatWaiting(chat)}
          runs={chatRuns(chat)}
          swarm={chatSwarm(chat)}
          leadRun={leadRun}
          markBelowDone={markBelowDone}
          variant={variant}
          revealTitle={machine ? undefined : titleReveals.get(s.id)}
        />
      );
      return machine ? <WorkspaceContext value={machine.workspace}>{element}</WorkspaceContext> : element;
    };
    if (row.kind === "machine") return (
      <MachineStatusRow
        key={sidebarRowKey(row)}
        index={index}
        machine={row.machine}
        error={row.error}
      />
    );
    if (row.kind === "host") return (
      <div data-index={index} className="h-full" onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}>
        <SidebarHostRow row={row} toggle={() => toggleCollapsed(`host:${row.host}`)} />
      </div>
    );
    const { project } = row;
    const s = row.kind === "chat" || row.kind === "inbox" || row.kind === "done" ? row.session : null;
    const nestedInHost = hasGroupedHosts && (row.machine ? row.machine.host !== null : runtime.kind === "ssh");
    return (
      <div
        key={sidebarRowKey(row)}
        data-index={index}
        onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}
        onBlurCapture={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget) && !(event.relatedTarget instanceof Element && event.relatedTarget.closest(`[data-session-hover-card="${sidebarRowKey(row)}"]`))) setFocusedSidebarRow(null);
        }}
        className={`relative${nestedInHost ? " ms-4" : ""}`}
        style={{ height: sidebarRowHeight(row) }}
      >
        {row.kind === "project" ? (() => {
          const rowMachine = row.machine ?? null;
          const otherIdx = rowMachine ? allOtherMachines.findIndex((entry) => entry.id === rowMachine.id) : -1;
          const activityList = otherIdx >= 0 ? (allOtherActivity[otherIdx]?.data ?? []) : projectActivity;
          const pinKey = rowMachine ? `${rowMachine.id}\0${project.id}` : project.id;
          const card = (
            <div className="group h-9 flex items-end gap-1 rounded-md px-2.25 text-text">
              <SidebarProjectCard
                actions={sidebarActions}
                machine={rowMachine?.id ?? null}
                project={project}
                chatCount={activityList.find((activity) => activity.projectId === project.id)?.totalAgents}
                collapsed={row.collapsed}
                busy={row.busy}
                pinned={pinnedProjects.includes(pinKey)}
              />
            </div>
          );
          return rowMachine ? <WorkspaceContext value={rowMachine.workspace}>{card}</WorkspaceContext> : card;
        })() : s ? (
          <div className={sidebarGrouping === "projects" && !project.unnamed ? "ms-5.5" : undefined}>
            {sessionRow({ machine: row.machine ?? null, project, session: s }, row.kind === "inbox" ? "inbox" : row.kind === "done" ? "done" : "list", row.kind === "inbox" ? row.run : null, row.kind === "inbox" && row.section === "inbox" && (!row.machine?.status || usable(row.machine.status)))}
          </div>
        ) : row.kind === "more" ? (() => {
          const moreGroup = `${machineRowPrefix(row.machine)}${sidebarGroup(project)}`;
          return (
            <Button variant="ghost" size="small" className="ms-5.5 font-normal text-subtext" aria-expanded={moreGroup in chatLimits} onClick={() => {
              setChatLimits((current) => {
                const next = { ...current };
                if (moreGroup in next) delete next[moreGroup];
                else next[moreGroup] = Infinity;
                return next;
              });
            }}>
              {moreGroup in chatLimits ? m.common_show_less() : m.common_show_more()}
            </Button>
          );
        })() : row.kind === "status" && (
          <div className={`flex h-full items-center px-2.25 text-sm text-subtext ${sidebarGrouping === "projects" ? "ms-5.5" : ""}`}>
            {row.error ? <Button size="small" onClick={row.retry}>{m.app_retry()}</Button>
              : row.pending ? <Spinner />
                : row.empty ?? (sessionFilter === "archived" ? m.chat_no_archived_sessions() : m.chat_no_sessions_yet())}
          </div>
        )}
      </div>
    );
  };

  const rail = (
    <aside style={mobileRail ? undefined : { width: railWidth }} className="session-rail relative shrink-0 flex flex-col bg-background min-h-0 [&_.rail-body]:flex-1 [&_.rail-body]:min-h-0 [&_.rail-body]:pt-0 [&_.rail-body]:pb-0 [&_.rail-body]:ps-1 [&_.rail-body]:pe-1 border-e border-e-border overflow-visible">
      {!mobileRail && <div
        className="rail-resizer absolute -end-1 top-0 bottom-0 w-1.5 z-30 cursor-col-resize [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover"
        onPointerDown={onResizeRail}
      />}
      {railHeader}
      <div data-titlebar-drag className="rail-section-head @container flex items-center justify-between gap-2 shrink-0 pt-0 pe-2 pb-0.5 ps-3.25 select-none mac-titlebar:-mt-1">
        <div className="rail-section-label min-w-0 truncate p-0 text-sm font-medium text-subtext">
          {sidebarGrouping === "projects" ? m.projects_home_projects() : m.sidebar_chats()}
        </div>
        <div className="rail-section-actions flex shrink-0 items-center gap-1">
          {sidebarGrouping === "projects" && <Tooltip interactive content={m.projects_home_new_project()} className="rounded-sm">
            <IconButton size="small" className="text-subtext" aria-label={m.projects_home_new_project()} onClick={startNewProject}>
              <FolderPlus size={16} className="text-subtext" />
            </IconButton>
          </Tooltip>}
          <Button variant="ghost" size="small" className="px-2 font-normal text-subtext hover:text-text" aria-label={m.chat_panel_new_chat()} onClick={() => { void startNewTask(); }}>
            <SquarePen size={14} aria-hidden="true" />
            {/* Beside the new project button, a rail at its narrowest has room for the icon only. */}
            <span className={sidebarGrouping === "projects" ? "@max-[16.5rem]:hidden" : "@max-[14.5rem]:hidden"}>{m.chat_panel_new_chat()}</span>
          </Button>
          {ownMachineVisible && <SidebarProjectFilter
            projects={sortedProjects}
            activity={projectActivity}
            selected={filteredProject}
            onSelect={selectProjectFilter}
          />}
          <SidebarViewMenu value={sessionFilter} onChange={setSessionFilter} grouping={sidebarGrouping} onGroupingChange={(grouping) => {
            setGroupingChosen(true);
            setSidebarGrouping(grouping);
            if (grouping === "inbox") void offerInboxCleanup();
            setSidebarExpandedAll(false);
            setChatLimits({});
            if (railBodyRef.current) railBodyRef.current.scrollTop = 0;
          }} workingPlace={workingPlace} onWorkingPlaceChange={(place) => {
            setWorkingPlace(place);
          }} />
        </div>
      </div>
      <div className="relative flex-1 min-h-0"
        onKeyDown={(event) => {
          if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
          const { target } = event;
          if (!(target instanceof HTMLElement) || (target !== railBodyRef.current && !target.hasAttribute("data-sidebar-keyboard-row"))) return;
          const rows = sidebarScrollable ? sidebarRows : defaultRows;
          const indexes = rows.flatMap((row, index) => row.kind === "project" || row.kind === "chat" || row.kind === "inbox" || row.kind === "section" || row.kind === "done" || row.kind === "host" ? [index] : []);
          if (indexes.length === 0) return;
          const rowIndex = Number(target.closest("[data-index]")?.getAttribute("data-index") ?? -1);
          const position = indexes.indexOf(rowIndex);
          let next: number;
          if (event.key === "ArrowDown") next = position < 0 ? 0 : Math.min(position + 1, indexes.length - 1);
          else if (event.key === "ArrowUp") next = position < 0 ? indexes.length - 1 : Math.max(position - 1, 0);
          else if (event.key === "Home") next = 0;
          else if (event.key === "End") next = indexes.length - 1;
          else if (target instanceof HTMLButtonElement && event.key === "ArrowRight" && target.getAttribute("aria-expanded") === "false") {
            event.preventDefault();
            target.click();
            return;
          } else if (target instanceof HTMLButtonElement && event.key === "ArrowLeft" && target.getAttribute("aria-expanded") === "true") {
            event.preventDefault();
            target.click();
            return;
          } else return;
          event.preventDefault();
          const index = indexes[next];
          if (index === rowIndex) return;
          pendingSidebarFocus.current = index;
          setFocusedSidebarRow(sidebarRowKey(rows[index]));
          const body = railBodyRef.current;
          if (sidebarScrollable && body && rows[index].kind !== "section") {
            const covered = Number.parseFloat(body.style.getPropertyValue("--rail-pinned")) || 0;
            const top = railTops[index];
            const bottom = top + sidebarRowHeight(rows[index]);
            if (top < body.scrollTop) body.scrollTop = top;
            else if (bottom > body.scrollTop + body.clientHeight - covered) body.scrollTop = bottom - body.clientHeight + covered;
          }
        }}>
      <div ref={setRailBody} tabIndex={-1}
        className={`rail-body h-full overflow-x-hidden ${sidebarScrollable ? "overflow-y-auto" : "overflow-y-hidden"} data-pinned:mask-b-from-[calc(100%-var(--rail-pinned)-0.75rem)] data-pinned:mask-b-to-[calc(100%-var(--rail-pinned)+0.25rem)]`}>
        {allMachinesHidden ? (
          <div className="flex flex-col items-start gap-2 px-3 py-4 text-sm text-subtext">
            <p className="m-0">{m.machines_all_hidden()}</p>
            <Button type="button" size="small" onClick={machineSelection.showAllMachines}>{m.machines_show_all()}</Button>
          </div>
        ) : (
        <div className="relative" style={{ height: (sidebarScrollable ? sidebarVirtualizer.getTotalSize() : defaultRowsHeight) + (showProjectMore ? 38 : 0) + (sidebarExpandedAll ? 46 : 0) }}>
          {sidebarScrollable
            ? <>
              {sidebarVirtualItems.map((item) => placeRailRow(sidebarRows[item.index], item.start, item.index))}
              {/* Clipped, so leaving rows don't hold the list at its old height. */}
              <div className="pointer-events-none absolute inset-0 overflow-hidden">
                {[...railGhosts.current].map(([key, ghost]) => placeRailRow(ghost.row, ghost.top, -1, key))}
              </div>
            </>
            : defaultRows.map((row, index) => renderRailRow({ row, top: 0, index }))}
          {(showProjectMore || sidebarExpandedAll) && (
            <div className="absolute start-0 flex h-9.5 w-full items-center pt-1" style={{ top: sidebarScrollable ? sidebarVirtualizer.getTotalSize() : defaultRowsHeight }}>
              <Button variant="ghost" size="small" className="text-subtext" aria-expanded={sidebarExpandedAll} onClick={() => {
                if (sidebarExpandedAll) {
                  setChatLimits({});
                  setFocusedSidebarRow(null);
                  if (railBodyRef.current) {
                    railBodyRef.current.scrollTop = 0;
                    railBodyRef.current.focus();
                  }
                }
                setSidebarExpandedAll(!sidebarExpandedAll);
              }}>{sidebarExpandedAll ? m.common_show_less() : m.common_show_more()}</Button>
            </div>
          )}
        </div>
        )}
      </div>
      {sidebarScrollable && !allMachinesHidden && (
        <div ref={railPins} className="pointer-events-none absolute inset-x-0 bottom-0 ps-1 pe-1">
          {sidebarRows.flatMap((row, index) => row.kind === "section" ? [
            <div key={sidebarRowKey(row)} data-pin={row.section} className="pointer-events-auto invisible">{renderRailRow({ row, top: railTops[index], index })}</div>,
          ] : [])}
        </div>
      )}
      </div>
      <StatusStrip runtime={runtime} onDetails={openRuntimeDetails} settingsOpen={mainView !== "chat" && mainView !== "project"} onSettings={openSettings} onPreloadSettings={preloadSettings} />
    </aside>
  );

  const headerClass = `chat-header flex items-center gap-2 py-0 px-4 bg-background shrink-0 h-12 mac-titlebar:h-titlebar relative z-4 w-full max-w-readable my-0 mx-auto [&::after]:content-[''] [&::after]:absolute [&::after]:top-full [&::after]:start-0 [&::after]:end-0 [&::after]:h-6 [&::after]:bg-[linear-gradient(to_bottom,_var(--base),_transparent)] [&::after]:pointer-events-none`;
  const displayedRail = mobileRail ? (
    <Dialog.Root open={railOpen} onOpenChange={(open) => { if (!open) onCloseMobileRail?.(); }}>
      <Dialog.Portal container={portalContainer}>
        <Dialog.Backdrop className="fixed inset-0 z-70 bg-modal-backdrop" />
        <Dialog.Popup aria-modal="true" aria-label={m.chat_panel_show_sidebar()} className="mobile-rail-dialog fixed inset-y-0 start-0 z-80 outline-none">{rail}</Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  ) : railOpen ? rail : null;
  const railReopen = (!railOpen || mobileRail) && !embedded && (
    <SidebarToggle open={false} onClick={onShowRail} className="ms-2.5 max-md:ms-1 mac-titlebar:invisible mac-titlebar:ms-titlebar-inset" />
  );
  const railClosedControls = railReopen && (
    <div className="flex items-center gap-1">
      {railReopen}
      <Tooltip interactive content={m.chat_panel_new_chat()} className="rounded-md">
        <IconButton aria-label={m.chat_panel_new_chat()} onClick={() => { void startNewTask(); }}><SquarePen size={16} /></IconButton>
      </Tooltip>
    </div>
  );

  if (mainView !== "chat") {
    return (
      <>
        {displayedRail}
        <section inert={contentInert} className="chat-pane flex-1 min-w-0 flex flex-col bg-background min-h-0">
          {mainView === "project" && (!railOpen || mobileRail) && <div className="mac-titlebar-spacer flex h-12 mac-titlebar:h-titlebar shrink-0 items-center">{railClosedControls}</div>}
          {mainView !== "project" && <SettingsHeader active={mainView} onSelect={onSelectMainView} onPreload={preloadSettingsTab} leading={railReopen} />}
          {/* Keyed per view so no tab inherits the chat thread's or another tab's scroll offset. */}
          <div key={mainView} className="settings-view-scroll flex-1 min-h-0 overflow-y-auto [scrollbar-gutter:stable_both-edges]">
            {contentError ? <div role="alert" className="p-6 text-subtext">{contentError}<Button onClick={onRetryContent}>{m.app_retry()}</Button></div>
              : contentLoading ? <LoadingRow className="p-6"><Spinner />{m.chat_panel_loading_conversation()}</LoadingRow> : children}
          </div>
        </section>
      </>
    );
  }

  return (
    <>
      {displayedRail}
      <section inert={contentInert} data-side-chat={embedded || undefined} className="chat-pane relative flex-1 min-w-0 flex flex-col bg-background min-h-0">
        {/* Header — session title on the left, end-pane view switchers on the
          right, fading into the chat below (sessions live in the rail). */}
        <div className={railOpen && !mobileRail || embedded ? "contents" : "chat-heading-row grid shrink-0 grid-cols-[4.875rem_minmax(0,1fr)_4.875rem] mac-titlebar:grid-cols-titlebar-chat items-center"}>
          {railClosedControls}
          <div className={headerClass}>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            {activeSession && <>
              {ancestors.length > 0 && (
                <nav aria-label={m.chat_parent_chats()} className="-me-1 flex min-w-0 shrink items-center gap-1">
                  {ancestors.map((ancestor) => {
                    const label = ancestor.title?.trim() || (ancestor.delegate ? delegateModelLabel(ancestor, modelName) : m.chat_untitled());
                    return (
                      <Fragment key={ancestor.id}>
                        <button
                          type="button"
                          dir="auto"
                          className="min-w-8 max-w-48 cursor-pointer truncate rounded-sm text-base text-subtext transition-colors duration-120 ease-standard hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
                          title={label}
                          onClick={() => onOpenDelegate?.(ancestor.id)}
                        >
                          {label}
                        </button>
                        <ChevronRight size={14} className="shrink-0 text-muted rtl:rotate-180" aria-hidden="true" />
                      </Fragment>
                    );
                  })}
                </nav>
              )}
              {titleDraft?.sessionId === activeSession.id ? (
                <>
                  <input
                    autoFocus
                    onFocus={(event) => event.currentTarget.select()}
                    aria-label={m.side_chat_title()}
                    value={titleDraft.text}
                    onChange={(event) => setTitleDraft({ sessionId: activeSession.id, text: event.target.value })}
                    onBlur={() => {
                      const next = titleDraft.text.trim();
                      setTitleDraft(null);
                      if (next && next !== (activeSession.title?.trim() || "")) rename(activeSession, next);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229) {
                        event.preventDefault();
                        event.currentTarget.blur();
                      }
                    }}
                    className="h-7 min-w-0 flex-1 rounded-sm border border-focus-border bg-background px-1.5 text-base text-text outline-none"
                  />
                  <EscapeScope onEscape={() => setTitleDraft(null)} />
                </>
              ) : activeSession.title?.trim() ? (
                <PaperTitle variant="header" className="flex-initial" title={activeSession.title.trim()}>
                  <TitleReveal
                    key={activeTitleReveal ?? "static"}
                    title={activeSession.title.trim()}
                    animate={activeTitleReveal !== undefined}
                  />
                </PaperTitle>
              ) : busy ? <Spinner /> : null}
              {savesProject ? null : activeSession.pendingProject ? <PendingProjectMove session={activeSession} /> : (
                <span className="min-w-0 truncate rounded-md border border-border bg-surface px-2.5 py-0.5 text-sm font-normal text-subtext" title={projectName}>
                  {projectName}
                </span>
              )}
            </>}
          </div>
          {embedded && activeSession?.sideParentSessionId && !hideDelete && titleDraft?.sessionId !== activeSession.id && (
            <IconButton aria-label={m.side_chat_rename()} data-tip={m.side_chat_rename()} onClick={() => setTitleDraft({ sessionId: activeSession.id, text: activeSession.title?.trim() || "" })}>
              <Pencil size={16} />
            </IconButton>
          )}
          {embedded && activeSession && !hideDelete && (
            <IconButton aria-label={m.side_chat_delete()} data-tip={m.side_chat_delete()} onClick={() => removeSession(activeSession)}>
              <Trash2 size={16} />
            </IconButton>
          )}
          {embedded && activeSession && confirmStop && (
            <Tooltip interactive content={m.swarm_stop()}>
              <Button
                type="button"
                size="small"
                variant="ghost"
                disabled={!busy}
                aria-label={m.swarm_stop()}
                className="h-7 gap-1 px-2 text-xs text-accent-red"
                onClick={() => {
                  const name = activeSession.title?.trim() || "agent";
                  showConfirmDialog({
                    title: m.swarm_member_stop_confirm_title({ name: autoDir(name) }),
                    description: m.swarm_member_stop_confirm_description(),
                    confirmLabel: m.swarm_member_stop_confirm_action(),
                    destructive: true,
                    onCancel: "close",
                    onConfirm: () => stop(),
                  });
                }}
              >
                <Square size={12} aria-hidden="true" />
                <span>{m.swarm_stop()}</span>
              </Button>
            </Tooltip>
          )}
          {embedded && <IconButton aria-label={m.chat_search_title()} data-tip={findRequest === null ? m.chat_search_title() : undefined} aria-expanded={findRequest !== null} aria-keyshortcuts="Control+f Meta+f" onClick={openFind}><Search size={16} /></IconButton>}
          </div>
        </div>

        <span role="status" className="sr-only">{firstTurnStarting ? statusLine : null}</span>
        {findRequest !== null && <div className="relative z-30 shrink-0 px-4">
          <ChatSearch key={sessionsOptions.queryKey[1]} projectId={projectId} sessionId={activeId} projects={sidebarProjects} assistantLabel={assistantLabel} focusRequest={findRequest} embedded={embedded}
            onOpen={onOpenSearchHit} onClose={closeFind} branchReturn={branchReturn?.sessionId === activeId && !busy ? restoreSearchBranch : undefined}
            pendingMessageId={busy && focusedMessage?.sessionId === activeId && !messages.some((message) => message.id === focusedMessage.messageId) ? focusedMessage.messageId : undefined} />
        </div>}
        {contentError ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-5 text-subtext" role="alert">
            <p>{contentError}</p><Button onClick={onRetryContent}>{m.app_retry()}</Button>
          </div>
        ) : historyError ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-5 text-subtext" role="alert">
            <p>{historyError.message}</p>
            <Button onClick={() => void historyQuery.refetch()}>{m.app_retry()}</Button>
          </div>
        ) : (historyLoading || (contentLoading && activeId)) && !launching ? (
          <div className="chat-loading flex-1 min-h-0 overflow-hidden [scrollbar-gutter:stable_both-edges]" role="status" aria-label={m.chat_panel_loading_conversation()} aria-busy="true">
            <div aria-hidden="true" className="mx-auto flex h-full w-full max-w-readable flex-col gap-6 px-4 pb-8 pt-4 motion-safe:animate-pulse">
              <div className="ms-auto h-14 w-3/5 shrink-0 rounded-lg bg-panel" />
              <div className="flex shrink-0 flex-col gap-3">
                {["w-5/6", "w-full", "w-11/12", "w-2/3", "w-full", "w-3/4", "w-1/2"].map((width, index) => (
                  <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />
                ))}
              </div>
              <div className="ms-auto h-10 w-2/5 shrink-0 rounded-lg bg-panel" />
              <div className="flex shrink-0 flex-col gap-3">
                {["w-full", "w-11/12", "w-3/4", "w-5/6", "w-1/2", "w-full", "w-5/6", "w-11/12", "w-2/3", "w-3/4", "w-1/3"].map((width, index) => (
                  <div key={index} className={`h-3 rounded-xs bg-panel ${width}`} />
                ))}
              </div>
              <div className="ms-auto h-16 w-1/2 shrink-0 rounded-lg bg-panel" />
            </div>
          </div>
        ) : !threadMounted && (activeSession?.sideParentSessionId || sideParentSessionId) ? (
          <div className="chat-empty min-h-0 flex flex-1 flex-col items-center justify-center-safe gap-3 overflow-y-auto px-8 before:h-5 before:shrink-0 after:h-5 after:shrink-0 text-center text-subtext">
            <MessagesSquare size={22} />
            <p className="m-0 text-balance">{m.side_chat_empty()}</p>
          </div>
        ) : !threadMounted ? (
          <div className="chat-empty min-h-0 flex-1 flex flex-col items-center justify-center-safe overflow-y-auto text-text px-8 before:h-8 before:shrink-0 after:h-8 after:shrink-0 text-center [&_h2]:m-0 [&_h2]:text-5xl [&_h2]:font-medium [&_h2]:tracking-tight [&_h2]:text-text">
            <div className="chat-empty-mark w-10.5 h-10.5 mb-5.5 [&_svg]:block [&_svg]:w-full [&_svg]:h-full">
              <BrandMark />
            </div>
            <h2>{m.chat_panel_what_should_we_research()}</h2>
            {starterLoading && (
              <>
                <div className={STARTER_GRID_CLASS} aria-hidden="true">
                  {STARTER_ICONS.map((Icon, index) => (
                    <div
                      key={index}
                      className={`flex min-h-22 animate-pulse flex-col items-start justify-center gap-2.5 rounded-xl border bg-background px-5 py-4 ${STARTER_TONES[index].box}`}
                    >
                      <span className={`flex w-full items-center gap-2.5 ${STARTER_TONES[index].icon}`}>
                        <Icon size={16} />
                        <span className="h-3.5 w-2/5 rounded-xs bg-panel" />
                      </span>
                      <span className="h-3 w-4/5 rounded-xs bg-panel" />
                    </div>
                  ))}
                </div>
                <LoadingRow className="mt-3" role="status">
                  <Spinner />
                  <span>{m.chat_panel_starter_generating()}</span>
                </LoadingRow>
              </>
            )}
            {starterPrompts && starterPrompts.length > 0 && (
              <div className={STARTER_GRID_CLASS} role="group" aria-label={m.chat_panel_starter_prompts()} inert={connection !== null}>
                {starterPrompts.map((item, index) => {
                  const Icon = STARTER_ICONS[index];
                  const tone = STARTER_TONES[index];
                  const pickStarter = (edit: boolean) => {
                    captureUiEvent({ name: "project_starter_clicked", slot: index + 1 });
                    captureUiEvent({
                      name: "first_action",
                      surface: telemetrySurface,
                      action: "starter_click",
                    });
                    const composerEmpty = !draft.trim() && annotations.length === 0;
                    if (edit || !activeHarness?.agentReady || !composerEmpty) applyStarterPrompt(item.prompt);
                    else void send({ starter: item.prompt });
                  };
                  return (
                    <div key={index} className="relative min-w-0">
                      <button
                        type="button"
                        className={`flex h-full min-h-22 w-full min-w-0 cursor-pointer flex-col items-start justify-center gap-1.5 rounded-xl border bg-background py-4 ps-5 pe-11 text-start font-sans transition-colors duration-120 ease-standard hover:bg-surface ${tone.box}`}
                        onClick={() => pickStarter(false)}
                      >
                        <span className="flex items-center gap-2.5 text-base font-medium text-text">
                          <Icon size={16} className={tone.icon} />
                          {item.title}
                        </span>
                        <span className="w-full truncate text-sm text-subtext">{item.prompt}</span>
                      </button>
                      <Tooltip interactive content={m.chat_panel_starter_edit({ title: item.title })} className="absolute end-2.5 top-2.5">
                        <IconButton
                          size="small"
                          className="[&:hover:not(:disabled)]:bg-surface-bright"
                          aria-label={m.chat_panel_starter_edit({ title: item.title })}
                          onClick={() => pickStarter(true)}
                        >
                          <Pencil size={14} />
                        </IconButton>
                      </Tooltip>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        ) : (
          <div
            className="chat-thread flex-1 min-h-0 overflow-y-auto [overflow-anchor:none] [scrollbar-gutter:stable_both-edges]"
            ref={threadRef}
            tabIndex={0}
            role="region"
            aria-label={activeSession?.title?.trim() || m.chat_untitled()}
            onScroll={(event) => {
              updateTranscriptBottom(event.currentTarget);
              transcriptSelection.dismiss();
            }}
          >
            {/* Clips the rows' bleed, and the launch rise at the composer, since a transform still extends the scroll range. */}
            <div className="min-h-full overflow-hidden supports-[overflow:clip]:overflow-clip">
            <div className="chat-thread-inner max-w-readable my-0 mx-auto pt-4 px-4 pb-8 flex flex-col gap-4" ref={threadInnerRef}>
              <ChatImageScope projectId={projectId} sessionId={activeId}>
                <ChatLinksContext value={chatLinks}>
                <Transcript
                  key={`${sessionsOptions.queryKey[1]}:${activeId}`}
                  scrollRef={threadRef}
                  scrollToEndRef={scrollToEndRef}
                  stickToBottom={stickToBottom}
                  onPinToBottom={pinTranscriptToBottom}
                  messages={launchMessages ?? messages}
                  allMessages={launchMessages ?? allMessages}
                  canFork={canFork && !launching}
                  onFork={forkTurn}
                  onSelectFork={selectBranch}
                  busy={busy}
                  onOpenFile={openFileInSession}
                  onOpenRun={onOpenRun}
                  onOpenSpawnedSession={openSpawnedSessionInBackground}
                  runExperimentName={runExperimentName}
                  onOpenExperiment={onOpenExperiment}
                  experimentName={experimentName}
                  onRespond={respond}
                  onOpenPlan={openPlan}
                  onOpenSubagent={openSubagent}
                  recoveringTurnId={recoveringTurnId}
                  onRecover={limitRetry ? undefined : recoverFailedTurnInBackground}
                  failure={failureActions}
                  skills={transcriptSkills}
                  delegates={delegates}
                  onOpenDelegate={onOpenDelegate}
                  focusedMessageId={focusedMessage?.sessionId === activeId ? focusedMessage.messageId : null}
                  focusedPartId={focusedMessage?.spawnPartId ?? focusedMessage?.partId}
                  focusNonce={focusedMessage?.nonce}
                  searchQuery={!focusedMessage?.spawnPartId && searchedPart?.prompt?.kind !== "plan" ? focusedMessage?.query : undefined}
                  programmaticScroll={programmaticScroll}
                  highlightName={embedded ? "side-chat-search" : "chat-search"}
                  assistantLabel={assistantLabel}
                  checkinFrom={railActiveId === activeSessionId ? null : railActiveId}
                  onLeaveFeed={leaveTranscriptFeed}
                />
                </ChatLinksContext>
              {busy && awaitingInput && (
                <div className="flex items-center gap-2 text-subtext text-sm pt-0.5 px-0 pb-2 italic">{m.chat_panel_waiting_for_your_input()}</div>
              )}
              {statusLine && (
                <div ref={statusLineRef} className="text-base pt-0.5 px-1 pb-2">
                  <span className="tool-running-shimmer">{statusLine}</span>
                </div>
              )}
              {/* Below everything the turn shows until its agent reads them; each then moves to where it did. */}
              {pendingSent.length > 0 && (
                <div className="msg-steer-pending flex flex-col gap-4">
                  {pendingSent.map((item) => item.orx ? (
                    <ChatLinksContext key={item.id} value={chatLinks}>
                      <AgentMessageCard
                        part={{ id: item.id, type: "steer", text: item.text, orx: item.orx }}
                        runExperimentName={runExperimentName}
                        onOpenFile={openFileInSession}
                        onOpenRun={onOpenRun}
                      />
                    </ChatLinksContext>
                  ) : (
                    <div key={item.id} dir="auto" role="note" aria-label={m.chat_panel_you_mid_task()} className={`ms-auto w-fit max-w-[88%] ${USER_MESSAGE_BUBBLE_CLASS_NAME}`}>
                      {item.text}
                    </div>
                  ))}
                  {unreadSteers.length > 0 || !sentBehindCompaction ? (
                    <span role="status" className="tool-running-shimmer -mt-3 ms-auto px-1 text-xs">{m.chat_steering()}</span>
                  ) : (
                    <div className="-mt-3 ms-auto flex items-center gap-2 px-1 text-xs">
                      <span role="status" className="tool-running-shimmer">{m.chat_sends_after_compacting()}</span>
                      <button
                        onClick={() => cancelQueued(sentBehindCompaction.id)}
                        aria-label={m.a11y_remove_queued_message({ text: sentBehindCompaction.text })}
                        className="p-0 border-0 text-muted bg-transparent cursor-pointer [&:hover]:text-text"
                      >
                        {m.chat_panel_remove()}
                      </button>
                    </div>
                  )}
                </div>
              )}
              </ChatImageScope>
            </div>
            </div>
          </div>
        )}

        {transcriptSelection.action && (
          <Button
            type="button"
            size="small"
            className="chat-selection-action fixed z-50 shadow-control"
            style={{
              left: transcriptSelection.action.x,
              top: transcriptSelection.action.top,
              transform: "translateX(-50%)",
            }}
            onMouseDown={(event) => event.preventDefault()}
            onClick={transcriptSelection.add}
          >
            <MessageSquareQuote size={14} />
            {m.chat_panel_ask_about_this()}
          </Button>
        )}

        {/* Docked while a plan awaits a decision, so the approval controls never
          scroll away. Actions mirror the (now compact) inline card's wire. */}
        <div inert={contentLoading || Boolean(contentError) || historyLoading} className={`composer flex flex-col px-3 pb-3 ${questions.part ? "min-h-0" : "shrink-0"} relative z-4 bg-background w-full max-w-readable my-0 mx-auto`}>
          {threadMounted && (
            <Tooltip interactive content={m.chat_scroll_to_bottom()} className={`absolute bottom-full left-1/2 z-5 mb-6 -translate-x-1/2 transition-opacity duration-150 ease-standard ${transcriptAtBottom ? "pointer-events-none opacity-0" : "opacity-100"}`}>
              <IconButton
                className="h-9 w-9 rounded-full border border-border bg-background shadow-control"
                aria-label={m.chat_scroll_to_bottom()}
                inert={transcriptAtBottom}
                onClick={scrollToTranscriptBottom}
              >
                {busy && !awaitingInput ? (
                  <MoreHorizontal size={18} className="tool-running-shimmer-icon" />
                ) : (
                  <ArrowDown size={16} />
                )}
              </IconButton>
            </Tooltip>
          )}
          {activeId && (
            <RunBanner
              key={activeId}
              sessionId={activeId}
              agent={assistantLabel}
              members={swarmQuestions?.members}
              onOpenRun={onOpenRun}
              onOpenRunPage={onOpenRunPage}
            />
          )}
          {activeId && (
            <ChatImageScope projectId={projectId} sessionId={activeId}>
              <ChatLinksContext value={chatLinks}>
                <StatusReport
                  key={activeId}
                  sessionId={activeId}
                  onOpenFile={openFileInSession}
                  onOpenRunPage={onOpenRunPage}
                  onOpenSettings={() => onSelectMainView("agents")}
                  onTurnOff={() => window.requestAnimationFrame(() => composerRef.current?.focus())}
                />
              </ChatLinksContext>
            </ChatImageScope>
          )}
          {!busy && activeId && <BackgroundTaskBanner sessionId={activeId} background={activeSession?.background} />}
          {/* Inside the composer so the composer's popovers (mode/model pickers,
            z 50 within this stacking context) layer above the strip — as a
            sibling, the composer's own z-index: 4 capped them below it. */}
          {/* Hidden while a submitted revision is in flight so the outgoing
            card never sits there looking actionable; the revised card swaps
            in when it arrives (effect above). The transcript status covers
            the interim ("Waiting for your input…" for a beat until the old
            card's resolve broadcast lands, then Working…). */}
          {pendingPlan && !(revisingPlan && pendingPlan.promptId === revisingPlan.promptId) && (
            <PlanStrip
              synthesized={pendingPlan.synthesized}
              agentLabel={assistantLabel}
              showResumeModes={activeSession?.harness === "claude-code"}
              onView={(intent) => openPlan?.(pendingPlan.plan, pendingPlan.promptId, intent)}
              onApprove={(resumeMode) => {
                void respond({
                  promptId: pendingPlan.promptId,
                  approve: true,
                  ...(resumeMode ? { resumeMode } : {}),
                });
              }}
              onReject={() => { void respond({ promptId: pendingPlan.promptId, approve: false }); }}
              onRevise={(note) => {
                if (activeId) setRevising({ sessionId: activeId, promptId: pendingPlan.promptId });
                void respond({ promptId: pendingPlan.promptId, approve: false, note });
              }}
            />
          )}
          {parked.length > 0 && (
            <div className="composer-queued flex flex-col gap-1 mb-2.5">
              {parked.map((q, index) => (
                <div
                  key={q.id}
                  className="queued-chip flex flex-wrap items-center gap-x-2 gap-y-1 py-1.5 px-2.5 text-sm text-subtext bg-background border border-border rounded-sm"
                  title={q.error ? `${q.text}\n\n${q.error}` : q.text}
                >
                  {q.dispatchState === "blocked"
                    ? <TriangleAlert size={14} className="shrink-0 text-accent-amber" />
                    : <Clock size={14} className="shrink-0 text-muted" />}
                  <span className="flex-1 overflow-hidden text-ellipsis whitespace-nowrap text-text">
                    {q.text}
                  </span>
                  {q.dispatchState !== "blocked" && (
                    <span className="shrink-0 text-sm text-muted">
                      {q.dispatchState === "retrying" ? queuedRetryLabel(q.nextRetryAt, queueClock)
                        : limitTimerStopped || (limitTurn && !usageLimit) ? m.chat_queued_waiting()
                        : usageLimit ? m.chat_queued_sends_at({ time: fmtClock(usageLimit.resetAt) })
                        : m.chat_queued()}
                    </span>
                  )}
                  {q.dispatchState === "blocked" ? (
                    <>
                      <button
                        onClick={() => retryQueued(q.id)}
                        aria-label={m.a11y_retry_queued_message({ text: q.text })}
                        className="shrink-0 px-1.5 py-0.5 border border-border rounded-sm text-sm text-text bg-background cursor-pointer [&:hover]:border-border-hover-strong"
                      >
                        {m.app_retry()}
                      </button>
                      <button
                        onClick={() => cancelQueued(q.id)}
                        aria-label={m.a11y_remove_queued_message({ text: q.text })}
                        className="shrink-0 px-1.5 py-0.5 border-0 text-sm text-muted bg-transparent cursor-pointer [&:hover]:text-text"
                      >
                        {m.chat_panel_remove()}
                      </button>
                      {index === firstBlockedQueueIndex && index < parked.length - 1 && (
                        <span className="basis-full ps-5 text-sm text-muted">
                          {m.chat_panel_later_queued_messages_will_wait_until_this_is()}
                        </span>
                      )}
                    </>
                  ) : (
                    <>
                      {canSteerTurn && q.dispatchState === "queued" && q.canSteer === true && (
                        <Button
                          type="button"
                          size="compact"
                          onClick={() => steerQueued(q.id)}
                          aria-label={m.a11y_steer_queued_message({ text: autoDir(q.text) })}
                        >
                          {m.chat_queued_steer()}
                        </Button>
                      )}
                      <button
                        title={m.chat_panel_remove_queued_message()}
                        aria-label={m.chat_panel_remove_queued_message()}
                        onClick={() => cancelQueued(q.id)}
                        className="shrink-0 inline-flex items-center justify-center w-4 h-4 p-0 border-0 rounded-full text-muted cursor-pointer [&:hover]:bg-text [&:hover]:text-background"
                      >
                        <X size={12} />
                      </button>
                    </>
                  )}
                </div>
              ))}
            </div>
          )}
          {demoHintVisible && (
            <div
              id={demoHintId}
              role="note"
              className={`composer-demo-hint ${COMPOSER_HINT_CLASS}`}
            >
              <span className="flex-1" dir="auto">
                <FlaskConical size={16} className="inline-block align-text-bottom me-2 text-subtext" />
                {m.chat_panel_demo_hint_body()}
              </span>
              <Tooltip interactive content={m.chat_panel_dismiss_demo_hint()}>
                <IconButton
                  size="small"
                  aria-label={m.chat_panel_dismiss_demo_hint()}
                  onClick={() => {
                    setDemoHintDismissed(true);
                    composerRef.current?.focus();
                  }}
                >
                  <X size={14} />
                </IconButton>
              </Tooltip>
            </div>
          )}
          {!embedded && !activeId && !launching && onImportProject && (() => {
            const currentMachineId = runtime.kind === "ssh" ? runtime.session.id : "local";
            const machineGroups: MachineProjectGroup[] | undefined = machineSelection.canSwitch && machineSelection.hosts.length > 0
              ? [
                  (() => {
                    const localIsCurrent = workspace === machineSelection.owner;
                    const localOtherIndex = localIsCurrent ? -1 : allOtherMachines.findIndex((entry) => entry.id === "local");
                    return {
                      id: "local",
                      key: "local",
                      label: machineSelection.machineName("local"),
                      workspace: machineSelection.owner,
                      connected: true,
                      projects: localIsCurrent ? sidebarProjects : (allOtherProjects[localOtherIndex]?.data ?? EMPTY_PROJECTS),
                      activity: localIsCurrent ? projectActivity : (allOtherActivity[localOtherIndex]?.data ?? []),
                    };
                  })(),
                  ...machineSelection.savedHosts.map((saved): MachineProjectGroup => {
                    const session = machineSelection.sessions.find((entry) => entry.host === saved.host) ?? null;
                    const entry = session ? machineSelection.machines.find((candidate) => candidate.id === session.id) ?? null : null;
                    const isCurrent = entry?.workspace === workspace;
                    const otherIndex = !isCurrent && entry ? allOtherMachines.findIndex((candidate) => candidate.id === entry.id) : -1;
                    const connected = Boolean(session && entry && usable(session.status));
                    return {
                      id: session?.id ?? `host:${saved.host}`,
                      key: saved.host,
                      label: machineSelection.machineName(saved.host),
                      workspace: entry?.workspace ?? null,
                      connected,
                      projects: isCurrent ? sidebarProjects : otherIndex >= 0 ? (allOtherProjects[otherIndex]?.data ?? EMPTY_PROJECTS) : EMPTY_PROJECTS,
                      activity: isCurrent ? projectActivity : otherIndex >= 0 ? (allOtherActivity[otherIndex]?.data ?? []) : [],
                    };
                  }),
                ]
              : undefined;
            return (
              <ComposerProjectPicker
                projects={sidebarProjects}
                activity={projectActivity}
                projectId={projectId}
                projectName={projectName}
                draftName={newProjectDraft?.name}
                onDraftNameChange={(name) => setNewProject({ projectId, name })}
                machineGroups={machineGroups}
                currentMachineId={currentMachineId}
                onNewProject={startNewProject}
                onImport={() => onImportProject(draft)}
                onOpenSettings={(project) => sidebarActions.current.openProjectSettings(project, null)}
                onOpenMachineProjectSettings={(machineId, project) => showOn(machineId, projectSettingsLocation(project.id))}
                onSelect={(id) => {
                  setNewProject(null);
                  requestNewChatFocus(id);
                  if (id !== projectId) void navigate({ to: "/projects/$projectId/tasks/new", params: { projectId: id } });
                }}
                onSelectMachineProject={(machineId, id) => {
                  requestNewChatFocus(id);
                  showOn(machineId, taskLocation(id, null));
                }}
                onConnectMachine={async (host) => {
                  const connected = await machineSelection.connectBackground(host);
                  if (sessionNeedsSetup(connected)) {
                    showRemoteHostDialog(workspace.dialogs, { initialHost: host });
                  }
                }}
                onSelectMachineForNewProject={(group) => {
                  if (group.id === currentMachineId) return;
                  if (group.connected && group.workspace) {
                    void mutCreateScratchProject.runAsHeadlessPromise(group.workspace, {}).then((created) => {
                      requestNewChatFocus(created.id);
                      showOn(group.id, taskLocation(created.id, null));
                    }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
                  } else {
                    showRemoteHostDialog(workspace.dialogs, {
                      initialHost: group.key,
                      onConnected: (session, remoteWorkspace) => {
                        void mutCreateScratchProject.runAsHeadlessPromise(remoteWorkspace, {}).then((created) => {
                          requestNewChatFocus(created.id);
                          showOn(session.id, taskLocation(created.id, null));
                        }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
                      },
                    });
                  }
                }}
              />
            );
          })()}
          {savesProject && activeSession && currentProject && !launching && (
            <div className="relative mb-2 flex w-fit max-w-full items-center gap-1.5">
              {activeSession.pendingProject ? <PendingProjectMove session={activeSession} /> : (
                <Button className="gap-2 font-normal" onClick={() => showCreateProject(workspace, currentProject, activeSession)}>
                  <FolderPlus size={14} aria-hidden="true" />{m.create_project_save()}
                </Button>
              )}
            </div>
          )}
          <RemoteConnectionStrip />
          {limitName && (
            <LimitBanner
              agent={autoDir(limitName)}
              resetAt={usageLimit?.resetAt ?? null}
              sessionId={activeId ?? undefined}
              stopped={limitTimerStopped && (!limitTurn || !!usageLimit)}
              queued={queued.length}
              plan={usageLimit?.model ? undefined : usage?.plans?.find(accountOf)}
              retry={limitRetry && {
                run: () => void recoverFailedTurn(limitRetry.turnId, limitRetry.action),
                busy: busy || recoveringTurnId !== null,
                recovering: recoveringTurnId === limitRetry.turnId,
              }}
              clear={!limitRetry && usageLimit ? {
                run: () => clearLimit.runWithOptions(workspace, usageLimit, {
                  onError: (error) => setSettingsError(m.chat_recover_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
                }),
                busy: clearLimit.isPending || agentSwitch.isPending,
              } : undefined}
            />
          )}
          {dockedSwarmProposal && (
            <SwarmProposalDock
              key={dockedSwarmProposal.partId}
              proposalKey={dockedSwarmProposal.key}
              proposal={dockedSwarmProposal.proposal}
              projectId={projectId}
              sourceSessionId={activeId}
              onOpenAgentSettings={() => onSelectMainView("agents")}
              onCancel={() => {
                for (const pending of pendingSwarmProposals) {
                  void respond({ promptId: pending.id, approve: false });
                }
              }}
              onLaunch={onLaunchSwarm ? (req) => {
                const promptIds = pendingSwarmProposals.map((pending) => pending.id);
                const approvedId = dockedSwarmProposal.partId;
                onLaunchSwarm({
                  ...req,
                  onCreated: () => {
                    for (const promptId of promptIds) {
                      void respond({ promptId, approve: promptId === approvedId });
                    }
                  },
                });
              } : undefined}
              onStarted={async (detail) => {
                for (const pending of pendingSwarmProposals) {
                  await respond({ promptId: pending.id, approve: pending.id === dockedSwarmProposal.partId });
                }
                if (onSwarmStarted) {
                  onSwarmStarted(detail);
                } else {
                  onActiveSessionChange(detail.swarm.sessionId);
                  onOpenSideChat?.(detail.swarm.sessionId, "");
                }
              }}
            />
          )}
          {composerTop}
          <div inert={connection !== null} className={`composer-frame flex flex-col min-h-0 rounded-xl bg-surface${connection ? " opacity-60" : ""}`} data-onboarding="composer">
            <div className={`composer-box relative flex flex-col min-h-0 rounded-xl border ${bashMode && !asking ? "border-accent-amber" : "border-border"} bg-background shadow-control-subtle`}>
              {draggingFiles && !asking && (
                <div aria-hidden="true" className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center gap-2 rounded-xl border-2 border-dashed border-accent-blue-border bg-background/85 text-accent-blue-strong">
                  <Plus size={18} />
                  <span className="text-sm font-medium">{m.chat_drop_to_attach()}</span>
                </div>
              )}
              {(!askingSwarm ? unconfirmedSend : activeSwarmUnconfirmedSend) !== null && (
                <div id={unconfirmedSendId} role="alert" className="flex items-start gap-2 pt-2 px-3 text-sm text-text">
                  <span className="flex-1" dir="auto">{m.chat_send_unconfirmed({ error: ltr((!askingSwarm ? unconfirmedSend : activeSwarmUnconfirmedSend) ?? "") })}</span>
                  <button type="button" className="underline cursor-pointer" onClick={() => {
                    if (askingSwarm && activeSwarmDraftKey) {
                      const key = activeSwarmDraftKey;
                      setSwarmUnconfirmedSends((prev) => {
                        if (!(key in prev)) return prev;
                        const next = { ...prev };
                        delete next[key];
                        return next;
                      });
                    } else {
                      composerLiveRef.current = { ...composerLiveRef.current, unconfirmedSend: null };
                      setUnconfirmedSend(null);
                    }
                    composerRef.current?.focus();
                  }}>
                    {m.chat_panel_dismiss_demo_hint()}
                  </button>
                </div>
              )}
              {activeHarness && (composerSignIn || !activeHarness.agentReady) && (
                <div className={`composer-harness-warning text-subtext text-sm leading-normal border-b border-b-border-variant [&_strong]:text-accent-amber [&_strong]:font-medium [&_code]:font-mono [&_code]:text-text ${composerSignIn ? "p-1.5 ps-3" : "py-2 px-3"}`}>
                  {composerSignIn ? (
                    <div className="flex items-center gap-3">
                      <span className="flex-1" role="status">{m.chat_failure_signed_out({ name: autoDir(agentName ?? activeHarness.name) })}</span>
                      <Button type="button" size="small" variant="primary" className="shrink-0" onClick={composerSignIn} disabled={busy || recoveringTurnId !== null} aria-haspopup="dialog">
                        {m.harness_setup_login()}
                      </Button>
                    </div>
                  ) : activeHarness.catalogPending ? (
                    <span>{activeHarness.name} — {m.onboarding_checking()}</span>
                  ) : (
                    <>
                      <strong>{activeHarness.name} {m.chat_panel_is_unavailable()}</strong>{" "}
                      {activeHarness.agentNote
                        ? renderNote(activeHarness.agentNote, onRunSetup && {
                          canRun: (command) => setupPath(command) !== undefined,
                          onRun: (command) => {
                            const path = setupPath(command);
                            if (path) onRunSetup(command, path);
                          },
                        })
                        : m.chat_recheck_setup()}
                    </>
                  )}
                </div>
              )}
              {skillMenuOpen && !asking && (
                <SkillMenu
                  skills={skillMatches}
                  activeIndex={activeSkillIdx}
                  onPick={pickSkill}
                  onHover={setSkillIdx}
                />
              )}
              {mentionMenuOpen && !asking && (
                <MentionMenu
                  matches={mentionMatches}
                  activeIndex={activeMentionIdx}
                  onPick={pickMention}
                  onHover={setMentionIdx}
                />
              )}
              {annotations.length > 0 && !asking && (
                <ComposerAnnotations
                  annotations={annotations}
                  onClear={() => {
                    setAnnotations([]);
                    window.requestAnimationFrame(() => composerRef.current?.focus());
                  }}
                  onRemove={(id) => {
                    const remaining = annotations.filter((annotation) => annotation.id !== id);
                    setAnnotations(remaining);
                    if (remaining.length === 0) {
                      window.requestAnimationFrame(() => composerRef.current?.focus());
                    }
                  }}
                />
              )}
              {(imageInputError ?? attachError) && (
                <div className="composer-attach-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {imageInputError ?? attachError}
                </div>
              )}
              {settingsError && (
                <div className="composer-settings-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
                  {settingsError}
                </div>
              )}
              {questions.part ? (
                <QuestionDock
                  key={questions.part.id}
                  part={questions.part}
                  index={questions.index}
                  total={questions.total}
                  picked={questions.answer.picked}
                  disabled={questions.busy}
                  hotkeys={!contentInert && !contentLoading && !contentError && !historyLoading && connection === null
                    && (embedded ? searchRegion === "right" : searchRegion !== "right")}
                  searchTarget={focusedMessage?.partId === questions.part.id}
                  onPick={questions.pick}
                />
              ) : activeSwarmPart && activeSwarmQuestion && (() => {
                const askerMember = activeSwarmQuestion.askerMemberId
                  ? swarmMemberById.get(activeSwarmQuestion.askerMemberId)
                  : undefined;
                const subscriberCount = activeSwarmQuestion.subscriberMemberIds?.length ?? 0;
                const showTitleInHeader = activeSwarmQuestion.body.trim() !== activeSwarmQuestion.title.trim();
                const swarmHeader = (
                  <>
                    {askerMember && (
                      <button
                        type="button"
                        onClick={() => swarmQuestions?.onInspectMember?.(askerMember)}
                        className="inline-flex shrink-0 cursor-pointer items-center gap-1 font-medium hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                      >
                        <AgentShapeMark shape={asAgentShape(askerMember.shape)} size={11} className={memberToneClasses(askerMember.tone).toneClass} />
                        <span className={memberToneClasses(askerMember.tone).toneClass}>@{autoDir(askerMember.name)}</span>
                      </button>
                    )}
                    {subscriberCount > 0 && (
                      <span className="shrink-0 text-xs text-muted">
                        {pluralMessage(subscriberCount, m.swarm_question_subscribers_one, m.swarm_question_subscribers_other)({ count: subscriberCount })}
                      </span>
                    )}
                    {askerMember && (
                      <span aria-hidden="true" className="text-muted">·</span>
                    )}
                    <span className="shrink-0 font-mono text-xs text-muted">{ltr(activeSwarmQuestion.id)}</span>
                    {showTitleInHeader && (
                      <>
                        <span aria-hidden="true" className="text-muted">·</span>
                        <span className="min-w-0 truncate">{autoDir(activeSwarmQuestion.title)}</span>
                      </>
                    )}
                  </>
                );
                const footnoteLines = [
                  activeSwarmQuestion.directorNote?.trim() || null,
                  activeSwarmQuestion.fallbackAction?.trim()
                    ? `${m.swarm_question_meanwhile()} ${activeSwarmQuestion.fallbackAction.trim()}`
                    : null,
                  swarmQuestionsPaused ? m.swarm_question_paused_hint() : null,
                ].filter((line): line is string => Boolean(line));
                return (
                  <QuestionDock
                    key={activeSwarmPart.id}
                    part={activeSwarmPart}
                    index={activeSwarmQuestionIndex}
                    total={openSwarmQuestions.length}
                    picked={activeSwarmDraft.picked}
                    disabled={swarmQuestionBusy || swarmQuestionsPaused}
                    hotkeys={!contentInert && !contentLoading && !contentError && !historyLoading && connection === null
                      && (embedded ? searchRegion === "right" : searchRegion !== "right")}
                    hotkeyScope="dock"
                    searchTarget={false}
                    header={swarmHeader}
                    footnote={footnoteLines.length > 0 ? footnoteLines.join("\n") : undefined}
                    onPick={pickSwarmOption}
                  />
                );
              })()}
              {/* The answer lines up with the question's text above it. */}
              <div className={`composer-input flex min-w-0 items-end ${asking ? "relative [--composer-pad-x:1rem]" : ""}`}>
                <ComposerEditor
                  ref={composerRef}
                  value={askingNative ? questions.answer.note : askingSwarm ? activeSwarmDraft.note : draft}
                  describedBy={[
                    demoHintVisible && demoHintId,
                    (!askingSwarm ? unconfirmedSend : activeSwarmUnconfirmedSend) !== null && unconfirmedSendId,
                  ].filter(Boolean).join(" ") || undefined}
                  placeholder={
                    askingNative
                      ? questions.answer.picked.length > 0
                        ? m.chat_question_add_note()
                        : questions.part?.prompt?.options?.length
                          ? m.chat_question_custom_response()
                          : m.chat_question_your_answer()
                      : askingSwarm
                        ? m.swarm_question_composer_placeholder()
                      : dockedSwarmProposal
                        ? m.swarm_proposal_composer_placeholder()
                      : composerSelection && !activeHarness?.agentReady
                        ? composerSignIn
                          ? m.add_agent_sign_in_title({ name: autoDir(agentName ?? activeHarness?.name ?? "") })
                          : m.chat_harness_unavailable({ harness: ltr(harnessLabel(composerSelection.harness, activeHarness?.name)) })
                        : newProjectDraft
                          ? m.chat_new_project_placeholder()
                          : activeId
                            ? m.chat_followup_placeholder()
                            : m.chat_new_chat_placeholder()
                  }
                  inlinePlaceholder={
                    asking || bashMode
                      ? undefined
                      : /^\s*\/swarm\s+$/i.test(draft)
                        ? m.swarm_composer_placeholder()
                        : /^\s*\/lit-review\s+$/i.test(draft)
                          ? m.lit_review_composer_placeholder()
                          : undefined
                  }
                  plain={bashMode && !asking}
                  readOnly={questions.busy || swarmQuestionBusy}
                  chipSource={chipSource}
                  projectId={projectId}
                  draftKey={askingNative && questions.part ? `question:${questions.part.id}` : askingSwarm && activeSwarmDraftKey ? `swarm-question:${activeSwarmDraftKey}` : stashKey}
                  resizeKey={embedded ? "orx:composer-height:side" : "orx:composer-height"}
                  onFiles={asking ? () => {} : addDropped}
                  onPaste={asking ? () => {} : onComposerPaste}
                  onChange={(v, cursor, typed) => {
                    if (askingNative) {
                      if (v !== questions.answer.note) questions.setNote(v);
                      return;
                    }
                    if (askingSwarm) {
                      if (v !== activeSwarmDraft.note) setSwarmQuestionNote(v);
                      return;
                    }
                    setComposerCursor(cursor);
                    if (v === draft) return;
                    const completedCommand =
                      typed && cursor > 0 && /\s/.test(v[cursor - 1]) && bashCommand(v) === null
                        ? slashCommandContext(v, cursor - 1)
                        : null;
                    const completedName = completedCommand && resolveComposerCommand(completedCommand.query);
                    const restOfDraft = completedCommand
                      ? (v.slice(0, completedCommand.start) + v.slice(completedCommand.end)).trim()
                      : "";
                    if (
                      completedCommand && completedName
                      && (completedName === "plan" || completedName === "goal" || (!takesArgument(completedName) && !restOfDraft))
                      && commands.some((command) => command.name === completedName)
                    ) {
                      activateComposerCommand(completedName, v, completedCommand);
                      return;
                    }
                    setDraft(v);
                    setSkillMenuDismissed(false);
                  }}
                  onKeyDown={(e) => {
                    if (asking) return;
                    if (skillMenuOpen) {
                      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                        e.preventDefault();
                        const delta = e.key === "ArrowDown" ? 1 : -1;
                        if (activeSkillIdx >= 0) {
                          const index = selectableSkillIndices.indexOf(activeSkillIdx);
                          setSkillIdx(selectableSkillIndices[(index + delta + selectableSkillIndices.length) % selectableSkillIndices.length]);
                        }
                        return;
                      }
                      if ((e.key === "Tab" || e.key === "Enter") && activeSkillIdx >= 0) {
                        e.preventDefault();
                        pickSkill(skillMatches[activeSkillIdx]);
                        return;
                      }
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        e.preventDefault();
                        setSkillMenuDismissed(true);
                        return;
                      }
                    }
                    if (mentionMenuOpen) {
                      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                        e.preventDefault();
                        const delta = e.key === "ArrowDown" ? 1 : -1;
                        setMentionIdx(
                          (activeMentionIdx + delta + mentionMatches.length) % mentionMatches.length,
                        );
                        return;
                      }
                      if (
                        e.key === "Tab"
                        || (mentionQuery !== "" && matchesKeyboardEvent(e, "Enter"))
                      ) {
                        e.preventDefault();
                        pickMention(mentionMatches[activeMentionIdx]);
                        return;
                      }
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        e.preventDefault();
                        setSkillMenuDismissed(true);
                        return;
                      }
                    }
                  }}
                  onSubmit={(e) => {
                    if (askingNative) questions.next();
                    else if (askingSwarm) void askDirectorFromSwarmQuestion();
                    else if (bashMode) void runShell();
                    else void send({ queue: matchesKeyboardEvent(e, "Mod+Enter") });
                  }}
                />
                <div className="flex shrink-0 items-center gap-1 p-1.5">
                  <input
                    ref={fileInputRef}
                    type="file"
                    multiple
                    hidden
                    onChange={(e) => {
                      addFiles(Array.from(e.target.files ?? []));
                      e.target.value = ""; // let the same file be re-picked
                    }}
                  />
                  {autoCompactOffered && (
                    <Tooltip interactive content={fullContext ? m.chat_full_context_tooltip() : m.chat_auto_compact_tooltip()}>
                      <Button
                        type="button"
                        role="switch"
                        aria-checked={!fullContext}
                        variant={fullContext ? "default" : "warning"}
                        className="rounded-full"
                        onClick={() => setFullContextSessionId(fullContext ? null : activeId)}
                      >
                        <Minimize2 size={16} />
                        {fullContext ? m.chat_full_context() : m.chat_auto_compact()}
                      </Button>
                    </Tooltip>
                  )}
                  {!asking && (
                    <Tooltip interactive content={m.chat_panel_attach_files()}>
                      <IconButton
                        type="button"
                        className="composer-attach"
                        aria-label={m.chat_panel_attach_files()}
                        onClick={() => fileInputRef.current?.click()}
                      >
                        <Paperclip size={16} />
                      </IconButton>
                    </Tooltip>
                  )}
                  {askingNative ? (
                    <>
                      <Tooltip interactive content={m.chat_question_skip()}>
                        <IconButton type="button" variant="filled" aria-label={m.chat_question_skip()} disabled={questions.busy} onClick={questions.skip}>
                          <X size={16} />
                        </IconButton>
                      </Tooltip>
                      {/* Stays put on the first question: Skip must not slide under a second click. */}
                      {questions.total > 1 && (
                        <Tooltip interactive content={m.chat_question_back()}>
                          <IconButton type="button" variant="filled" aria-label={m.chat_question_back()} disabled={questions.busy || questions.index === 0} onClick={questions.back}>
                            <ChevronLeft size={16} className="rtl:rotate-180" />
                          </IconButton>
                        </Tooltip>
                      )}
                      <Button type="button" variant="primary" className="min-w-20" disabled={questions.busy || !questions.answered} onClick={questions.next}>
                        {questions.last ? m.chat_panel_submit() : m.chat_question_next()}
                      </Button>
                    </>
                  ) : askingSwarm ? (
                    <>
                      <Button
                        type="button"
                        variant="default"
                        className="px-2.5"
                        disabled={swarmQuestionBusy || swarmQuestionsPaused || (activeSwarmDraft.picked.length === 0 && activeSwarmDraft.note.trim() === "")}
                        onClick={() => void submitSwarmAnswer(activeSwarmDraft.picked, activeSwarmDraft.note)}
                      >
                        {m.swarm_question_submit_to_swarm()}
                      </Button>
                      <Button
                        type="button"
                        variant="primary"
                        className="px-2.5"
                        disabled={swarmQuestionBusy || activeSwarmDraft.note.trim() === ""}
                        onClick={() => void askDirectorFromSwarmQuestion()}
                      >
                        {m.swarm_question_ask_director()}
                      </Button>
                    </>
                  ) : busy ? (
                    <Tooltip interactive content={m.chat_panel_stop()}>
                      <IconButton
                        className="send-btn"
                        variant="filled"
                        aria-label={m.chat_panel_stop()}
                        onClick={() => {
                          if (!confirmStop) {
                            stop();
                            return;
                          }
                          const name = activeSession?.title?.trim() || "agent";
                          showConfirmDialog({
                            title: m.swarm_member_stop_confirm_title({ name: autoDir(name) }),
                            description: m.swarm_member_stop_confirm_description(),
                            confirmLabel: m.swarm_member_stop_confirm_action(),
                            destructive: true,
                            onCancel: "close",
                            onConfirm: () => stop(),
                          });
                        }}
                      >
                        <X size={16} />
                      </IconButton>
                    </Tooltip>
                  ) : (
                    <Tooltip interactive content={bashMode ? m.chat_panel_run() : m.chat_panel_send()}>
                      <IconButton
                        className={`send-btn ${demoHintVisible && activeHarness?.agentReady ? "ring-2 ring-primary ring-offset-2 ring-offset-background" : ""}`}
                        variant="primary"
                        aria-label={bashMode ? m.chat_panel_run() : m.chat_panel_send()}
                        onClick={() => void (bashMode ? runShell() : send())}
                        disabled={
                          bashMode
                            ? switchingAgent || !shellCommand || (!activeId && !activeHarness?.agentReady)
                            : switchingAgent || !canRun ||
                              ((!draft.trim() || bareLitReview) && annotations.length === 0)
                        }
                      >
                        <CornerDownLeft size={16} />
                      </IconButton>
                    </Tooltip>
                  )}
                </div>
              </div>
            </div>
            <div className="composer-actions flex min-w-0 items-center gap-1 px-1.5 py-1">
              {composerLeading && (
                <div className="inline-flex shrink-0 items-center pe-1 me-0.5 border-e border-border-variant">
                  {composerLeading}
                </div>
              )}
              <div className="option-picker relative inline-flex shrink-0" ref={dataSources.ref}>
                <Tooltip interactive content={sourcesLabel}>
                  <IconButton
                    type="button"
                    size="small"
                    className={`composer-bare ${BAR_BUTTON}`}
                    aria-label={sourcesLabel}
                    aria-haspopup="dialog"
                    aria-expanded={dataSources.open}
                    onClick={() => dataSources.setOpen((open) => !open)}
                  >
                    <span className="relative inline-flex">
                      <LibraryBig size={16} />
                      {litSources.sources?.differs && <span aria-hidden="true" className="absolute -end-1 -top-1 size-1.5 rounded-full bg-accent-blue" />}
                    </span>
                  </IconButton>
                </Tooltip>
                {dataSources.open && (
                  <div className="composer-sources-menu absolute bottom-[calc(100%_+_8px)] start-0 z-50 flex min-w-55 flex-col gap-1 rounded-lg border border-border bg-background p-2 shadow-dropdown">
                    <ChatLitSources {...litSources} />
                  </div>
                )}
              </div>
              <LibraryPicker
                className={`composer-bare ${BAR_BUTTON}`}
                onAdd={(papers) => window.requestAnimationFrame(() => {
                  composerRef.current?.focus();
                  composerRef.current?.insertToken(papers.map(paperToken).join(" "));
                })}
              />
              {!embedded && !activeId && (
                <>
                  <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />
                  <Tooltip interactive content={m.swarm_composer_button_tooltip()}>
                    <Button
                      type="button"
                      size="small"
                      variant="ghost"
                      active={hasSwarmSkill || Boolean(dockedSwarmProposal)}
                      aria-pressed={hasSwarmSkill || Boolean(dockedSwarmProposal)}
                      className={BAR_BUTTON}
                      onClick={() => {
                        if (hasSwarmSkill) {
                          const next = draft.replace(/(^|\s)\/swarm(?=\s|$)\s*/i, "$1").trimStart();
                          composerRef.current?.setText(next, next.length);
                        } else if (bareLitReview) {
                          composerRef.current?.setText("/swarm ", "/swarm ".length);
                        } else {
                          const trimmed = draft.trimStart();
                          const next = trimmed ? `/swarm ${trimmed}` : "/swarm ";
                          composerRef.current?.setText(next, trimmed ? next.length : "/swarm ".length);
                        }
                        composerRef.current?.focus();
                      }}
                    >
                      <SwarmIcon size={15} />
                      <span>{m.swarm_mode_label()}</span>
                    </Button>
                  </Tooltip>
                  <Tooltip interactive content={m.lit_review_composer_button_tooltip()}>
                    <Button
                      type="button"
                      size="small"
                      variant="ghost"
                      active={hasLitReviewSkill}
                      aria-pressed={hasLitReviewSkill}
                      className={BAR_BUTTON}
                      onClick={() => {
                        if (hasLitReviewSkill) {
                          const next = draft.replace(/(^|\s)\/lit-review(?=\s|$)\s*/i, "$1").trimStart();
                          composerRef.current?.setText(next, next.length);
                        } else if (/^\s*\/swarm\s*$/i.test(draft)) {
                          composerRef.current?.setText("/lit-review ", "/lit-review ".length);
                        } else {
                          const trimmed = draft.trimStart();
                          const next = trimmed ? `/lit-review ${trimmed}` : "/lit-review ";
                          composerRef.current?.setText(next, trimmed ? next.length : "/lit-review ".length);
                        }
                        composerRef.current?.focus();
                      }}
                    >
                      <BookOpen size={15} strokeWidth={1.75} aria-hidden="true" />
                      <span>{m.lit_review_mode_label()}</span>
                    </Button>
                  </Tooltip>
                </>
              )}
              {steeringDelegate && activeSession && (
                <Tooltip interactive content={m.chat_notify_parent()}>
                  <IconButton
                    type="button"
                    size="small"
                    className={BAR_BUTTON}
                    aria-label={m.chat_notify_parent()}
                    aria-pressed
                    active
                    onClick={() => stopNotifyingParent(activeSession)}
                  >
                    <Bell size={16} />
                  </IconButton>
                </Tooltip>
              )}
              {(sessionGoal || goalArmed) && (
                <Tooltip interactive content={goalArmed ? m.goal_command_description() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}>
                  <Button
                    type="button"
                    size="small"
                    variant="purple"
                    active
                    className="group max-w-60"
                    aria-label={goalArmed ? m.chat_panel_goal() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}
                    onClick={() => {
                      setGoalScope(null);
                      if (sessionGoal) void setGoal("clear");
                    }}
                  >
                    <span className="relative size-4" aria-hidden="true">
                      <Goal className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
                      <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
                    </span>
                    <span className="truncate">{m.chat_panel_goal()}</span>
                  </Button>
                </Tooltip>
              )}
              {planActive && (
                <Tooltip interactive content={m.chat_panel_exit_plan_mode()}>
                  <Button
                    type="button"
                    size="small"
                    variant="amber"
                    active
                    className="group"
                    aria-label={m.chat_panel_exit_plan_mode()}
                    onClick={() => void exitPlanMode()}
                  >
                    <span className="relative size-4" aria-hidden="true">
                      <Lightbulb className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
                      <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
                    </span>
                    <span>{m.chat_panel_plan()}</span>
                  </Button>
                </Tooltip>
              )}
              {bashMode && (
                <Tooltip interactive content={m.chat_panel_exit_bash_mode()}>
                  <Button
                    type="button"
                    size="small"
                    variant="ghost"
                    active
                    className={`group ${BAR_BUTTON}`}
                    aria-label={m.chat_panel_exit_bash_mode()}
                    onClick={exitBashMode}
                  >
                    <span className="relative size-4" aria-hidden="true">
                      <SquareTerminal className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
                      <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
                    </span>
                    <span>{m.chat_panel_bash()}</span>
                  </Button>
                </Tooltip>
              )}
              <div className="min-w-0 flex-1" />
              <div className="flex min-w-0 items-center gap-0.5">
                <ModelPicker
                  sessionHarness={nativeSession?.harness.startsWith("acp:") ? activeHarness : undefined}
                  value={composerSelection}
                  onSelect={selectModel}
                  onOpenSettings={() => onSelectMainView("agents")}
                  permissionChoices={hidePermissions ? [] : (activeHarness?.agentReady ? withAutoReviewer(opts?.permissionModes ?? [], activeHarness, uiState?.opencodeReviewModel, composerSelection?.model) : [])}
                  defaultPermissionId={opts?.defaultPermissionMode ?? null}
                  onSelectPermission={setPermissionMode}
                  reasoningChoices={activeHarness?.agentReady ? reasoning.choices : []}
                  defaultReasoningId={reasoning.defaultId}
                  onSelectReasoning={setReasoningLevel}
                  disabled={switchingAgent || lockAgentSettings}
                  openRequest={modelPickerRequest}
                  canNudge={!embedded && !contentInert && !lockAgentSettings}
                  nativeOptions={openSession?.harness.startsWith("acp:") ? acpOptions.filter((option) => option.category !== "model") : []}
                  onSelectNativeOption={(optionId, value) => {
                    if (!openSession) return;
                    mutSetChatConfiguration.run(workspace, openSession, optionId, value);
                  }}
                />
                <UsageMenu
                  usage={openSession?.contextUsage ?? undefined}
                  busy={busy}
                  harness={composerSelection?.harness}
                  profile={composerSelection?.profile}
                  sessionId={openSession?.id ?? null}
                  remote={runtime.kind === "ssh"}
                  onCompact={activeHarness?.supportsCompaction && openSession ? () => void compactSession() : undefined}
                />
              </div>
            </div>
          </div>
        </div>
      </section>
      <EscapeScope enabled={dataSources.open} onEscape={() => dataSources.setOpen(false)} />
      <EscapeScope enabled={activeSwarmQuestion !== null && Boolean(swarmQuestions?.onHide)} onEscape={() => swarmQuestions?.onHide?.()} />
      <EscapeScope enabled={!asking && (skillMenuOpen || mentionMenuOpen)} onEscape={() => setSkillMenuDismissed(true)} />
    </>
  );
}

const BAR_BUTTON = "[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted";

const COMPOSER_HINT_CLASS =
  "flex items-center gap-2.5 mb-2.5 py-2 ps-3.5 pe-2 rounded-lg border border-border bg-surface text-text text-sm leading-normal";
const EMPTY_SKILLS: SkillInfo[] = [];

const EMPTY_HARNESSES: Harness[] = [];
