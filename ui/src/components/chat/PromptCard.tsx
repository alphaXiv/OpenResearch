import { useMachines } from "../../machineSelection";
import { useContext, useRef, useState } from "react";
import { WorkspaceDomContext } from "../../WorkspaceDom";
import { useWorkspace } from "../../workspace";
import { AgentMessageCard } from "../AgentMessageCard";
import { EnvRequestCard } from "../EnvRequestCard";
import { InstructionsProposalCard } from "../InstructionsProposalCard";
import { useQueries } from "@tanstack/react-query";
import { m } from "../../paraglide/messages.js";
import { ltr } from "../../i18n";
import { ArrowUpRight, Check, ChevronRight, FileText, Pencil, TriangleAlert, X } from "lucide-react";
import type { ChatPart, PromptAnswer } from "../../api";
import type { ComposerAnnotation } from "../../composerStash";
import { LitSourceLogo, paperUrl } from "../LitSourceLogo";
import {
  ALPHAXIV_TOOL,
  alphaxivApprovalLabel,
  exactInputStringArray,
  inputString,
  permissionActivityLabel,
} from "../../worklog/activity";
import type { OpenTranscriptFile } from "../../worklog/ActivityLabel";
import { Md } from "../Md";
import { tabOpenGestureHandlers, type TabOpenIntent } from "../../tabPreview";
import { Button } from "../ui";
import { AnnotationsPopover } from "./Annotations";
import { Disclosure } from "./Disclosure";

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

export const PROMPT_ACTIONS_CLASS_NAME = "prompt-actions flex flex-wrap gap-2";

/** The body of an alphaXiv write's approval card: what it writes, with each paper linked by title. */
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

/** Interactive card for a plan / permission prompt, and the record of an
 * answered question. Approving resumes the session. Once resolved, cards
 * mirror Claude Code: a permission leaves no trace, a plan collapses to an expandable
 * "Proposed plan" row, a question collapses to a compact record of the
 * chosen answer — all inline at the card's chronological position. */
export function PromptCard({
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
  onRespond?: (answer: PromptAnswer) => Promise<boolean>;
  onOpenFile?: OpenTranscriptFile;
  onOpenPlan?: (plan: string, promptId: string, intent: TabOpenIntent) => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const p = part.prompt;
  const [submitting, setSubmitting] = useState(false);
  const allowRef = useRef<HTMLButtonElement>(null);
  if (!p) return null;
  // Read-only host (no onRespond): actions disabled or hidden, card visible.
  const done = !onRespond || submitting;

  const respond = async (answer: Omit<PromptAnswer, "promptId">) => {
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

  // Resolved rendering, keyed off `resolved` alone (`done` also covers
  // read-only hosts, where an *unresolved* card must stay visible).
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
    // With a plan-strip host (onOpenPlan), the docked strip owns the approval
    // actions and the full plan lives in the right pane — the inline card is a
    // compact, clamped in-transcript record. Without one, it keeps its own
    // buttons (approving leaves plan mode; resumeMode values are
    // harness-agnostic permission-mode wire ids).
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
    // Codex approval cards ship a human-readable reason (and fileChange cards
    // carry nothing else) — show it so the user knows what they're granting.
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
                // A declined confirmation remounts this button after its dialog let focus go.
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

  // An open question is answered from the composer (`QuestionDock`).
  return null;
}
