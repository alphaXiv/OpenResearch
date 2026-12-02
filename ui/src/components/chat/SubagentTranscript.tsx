import { m } from "../../paraglide/messages.js";
import type { ChatPart } from "../../api";
import { isParentUpdate, partsTailToolId } from "../../chatRendering";
import { toolActivity } from "../../worklog/activity";
import type { OpenTranscriptFile, OpenTranscriptTarget } from "../../worklog/ActivityLabel";
import { Md } from "../Md";
import { TOOL_OUTPUT_CLASS_NAME, cleanToolError, AgentUpdateRow, type OpenSubagent } from "./ToolRows";
import { renderParts } from "./AssistantTurn";

/** A sub-agent spawn row's display title — what its tab is named. */
export function spawnRowTitle(part: ChatPart): string {
  return toolActivity(part).label;
}

/** The spawn tool result that stands in for a prose-less sub-agent transcript
 * (a sync Claude agent's final report is delivered as the tool output). The
 * async-launch acknowledgement is internal metadata, not a report — newly
 * stored parts omit it, and the prefix guard covers older transcripts. */
function spawnFinalReport(part: ChatPart): string {
  const output = part.state?.status === "completed" ? (part.state.output ?? "") : "";
  return output.startsWith("Async agent launched") || output.startsWith("The subagent is working in the background") ? "" : output;
}

/** The sub-agent's transcript, rendered standalone in the end-pane tab (the
 * only place the transcript is shown — the inline row just opens this). Reuses
 * `renderParts`, so nested sub-agents are themselves click-to-open rows. */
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
  // Gate the empty state on what actually renders, not the raw part count — a
  // stored transcript of nothing but invisible parts must still read as empty.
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
    // Same contract as the main transcript's streamTailTool: while the
    // sub-agent runs, its tail tool (completed or not) keeps the group lit.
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
