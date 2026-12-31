import { useRef } from "react";
import { ChevronLeft, CornerDownLeft, Minimize2, Paperclip, Play, Square, X } from "lucide-react";
import { Button, Tooltip } from "@/components/ui";
import { TooltipIconButton } from "@/components/ui/TooltipIconButton";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { AutoCompact } from "@/hooks/useAutoCompact";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { SwarmQuestions } from "@/hooks/useSwarmQuestions";
import type { TurnControls } from "@/hooks/useTurnControls";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutStopResearch } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import type { useQuestions } from "./QuestionDock";

export function ComposerActions({
  chat: { activeId, busy, paused }, composer: { draft, attachments, annotations, bashMode, shellCommand, bareLitReview },
  agent: { activeHarness, canRun, switchingAgent }, turn, questions, swarm, autoCompact: { offered, fullContext, setFullContext },
  researching, confirmStop, highlightSend, onFiles, onSend, onRunShell, onAskDirector,
}: {
  chat: Chat;
  composer: Composer;
  agent: AgentChoice;
  turn: TurnControls;
  questions: ReturnType<typeof useQuestions>;
  swarm: SwarmQuestions;
  autoCompact: AutoCompact;
  researching: boolean;
  confirmStop: boolean;
  highlightSend: boolean;
  onFiles: (files: File[]) => void;
  onSend: () => void;
  onRunShell: () => void;
  onAskDirector: () => void;
}) {
  const workspace = useWorkspace();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const empty = !bashMode && !draft.trim() && attachments.length === 0 && annotations.length === 0;
  const answerEmpty = swarm.answer.draft.trim() === "";
  return (
    <div className="flex shrink-0 items-center gap-1 p-1.5">
      <input
        ref={fileInputRef}
        type="file"
        multiple
        hidden
        onChange={(e) => {
          onFiles(Array.from(e.target.files ?? []));
          e.target.value = ""; // let the same file be re-picked
        }}
      />
      {offered && (
        <Tooltip interactive content={fullContext ? m.chat_full_context_tooltip() : m.chat_auto_compact_tooltip()}>
          <Button
            type="button"
            role="switch"
            aria-checked={!fullContext}
            variant={fullContext ? "default" : "warning"}
            className="rounded-full"
            onClick={() => setFullContext(!fullContext)}
          >
            <Minimize2 size={16} />
            {fullContext ? m.chat_full_context() : m.chat_auto_compact()}
          </Button>
        </Tooltip>
      )}
      {!questions.part && !swarm.part && (
        <TooltipIconButton label={m.chat_panel_attach_files()} type="button" className="composer-attach" onClick={() => fileInputRef.current?.click()}>
          <Paperclip size={16} />
        </TooltipIconButton>
      )}
      {questions.part ? (
        <>
          <TooltipIconButton label={m.chat_question_skip()} type="button" variant="filled" disabled={questions.busy} onClick={questions.skip}>
            <X size={16} />
          </TooltipIconButton>
          {/* Stays put on the first question: Skip must not slide under a second click. */}
          {questions.total > 1 && (
            <TooltipIconButton
              label={m.chat_question_back()} type="button" variant="filled"
              disabled={questions.busy || questions.index === 0} onClick={questions.back}
            >
              <ChevronLeft size={16} className="rtl:rotate-180" />
            </TooltipIconButton>
          )}
          <Button type="button" variant="primary" className="min-w-20" disabled={questions.busy || !questions.answered} onClick={questions.next}>
            {questions.last ? m.chat_panel_submit() : m.chat_question_next()}
          </Button>
        </>
      ) : swarm.part ? (
        <>
          <Button
            type="button"
            variant="default"
            className="px-2.5"
            disabled={swarm.busy || swarm.paused || (swarm.answer.picked.length === 0 && answerEmpty)}
            onClick={() => void swarm.submit(swarm.answer.picked, swarm.answer.draft)}
          >
            {m.swarm_question_submit_to_swarm()}
          </Button>
          <Button type="button" variant="primary" className="px-2.5" disabled={swarm.busy || answerEmpty} onClick={onAskDirector}>
            {m.swarm_question_ask_director()}
          </Button>
        </>
      ) : busy || (researching && empty) ? (
        <TooltipIconButton
          label={m.chat_panel_stop()}
          className="send-btn"
          variant="filled"
          onClick={() => {
            if (busy) (confirmStop ? turn.confirmStop : turn.stop)();
            else if (activeId) mutStopResearch.run(workspace, activeId);
          }}
        >
          <Square size={14} className="fill-current text-subtext" />
        </TooltipIconButton>
      ) : paused && empty ? (
        <TooltipIconButton
          label={m.chat_panel_resume()} className="send-btn" variant="primary"
          disabled={switchingAgent || !canRun || turn.resuming} onClick={() => void turn.resume()}
        >
          <Play size={16} className="fill-current" />
        </TooltipIconButton>
      ) : (
        <TooltipIconButton
          label={bashMode ? m.chat_panel_run() : m.chat_panel_send()}
          className={`send-btn ${highlightSend ? "ring-2 ring-primary ring-offset-2 ring-offset-background" : ""}`}
          variant="primary"
          onClick={bashMode ? onRunShell : onSend}
          disabled={switchingAgent || (bashMode
            ? !shellCommand || (!activeId && !activeHarness?.agentReady)
            : !canRun || ((!draft.trim() || bareLitReview) && annotations.length === 0))}
        >
          <CornerDownLeft size={16} />
        </TooltipIconButton>
      )}
    </div>
  );
}
