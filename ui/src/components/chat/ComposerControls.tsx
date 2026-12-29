import { useRef } from "react";
import { ChevronLeft, CornerDownLeft, Minimize2, Paperclip, Play, Square, X } from "lucide-react";
import { Button, IconButton, Tooltip } from "@/components/ui";
import type { ActiveChat } from "@/hooks/useActiveChat";
import type { AgentSelectionState } from "@/hooks/useAgentSelection";
import type { SwarmAnswer } from "@/hooks/useAnswerSwarmQuestion";
import type { ComposerDraft } from "@/hooks/useComposerDraft";
import type { SendMessage } from "@/hooks/useSendMessage";
import type { TurnControls } from "@/hooks/useTurnControls";
import { m } from "@/paraglide/messages.js";
import type { useQuestions } from "./QuestionDock";

export function ComposerControls({
  chat, composer, agent, questions, swarm, turn, shellCommand, bareLitReview, researching, demoHintVisible, autoCompactOffered, fullContext,
  onToggleFullContext, onAttach, send, runShell,
}: {
  chat: ActiveChat;
  composer: ComposerDraft;
  agent: AgentSelectionState;
  questions: ReturnType<typeof useQuestions>;
  swarm: SwarmAnswer;
  turn: TurnControls;
  shellCommand: string | null;
  bareLitReview: boolean;
  researching: boolean;
  demoHintVisible: boolean;
  autoCompactOffered: boolean;
  fullContext: boolean;
  onToggleFullContext: () => void;
  onAttach: (files: File[]) => void;
  send: SendMessage;
  runShell: () => Promise<void>;
}) {
  const { activeId, busy, paused } = chat;
  const { draft, attachments, annotations } = composer;
  const { activeHarness, switchingAgent, canRun } = agent;
  const { activeSwarmDraft, swarmQuestionBusy, swarmQuestionsPaused, submitSwarmAnswer, askDirectorFromSwarmQuestion } = swarm;
  const { stopTurnOrResearch, resume, resuming } = turn;
  const bashMode = shellCommand !== null;
  const askingNative = questions.part !== null;
  const askingSwarm = !askingNative && swarm.activeSwarmPart !== null;
  const asking = askingNative || askingSwarm;
  const composerEmpty = !bashMode && !draft.trim() && attachments.length === 0 && annotations.length === 0;
  const fileInputRef = useRef<HTMLInputElement>(null);
  return (
    <div className="flex shrink-0 items-center gap-1 p-1.5">
      <input
        ref={fileInputRef}
        type="file"
        multiple
        hidden
        onChange={(e) => {
          onAttach(Array.from(e.target.files ?? []));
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
            onClick={() => onToggleFullContext()}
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
            disabled={swarmQuestionBusy || swarmQuestionsPaused || (activeSwarmDraft.picked.length === 0 && activeSwarmDraft.draft.trim() === "")}
            onClick={() => void submitSwarmAnswer(activeSwarmDraft.picked, activeSwarmDraft.draft)}
          >
            {m.swarm_question_submit_to_swarm()}
          </Button>
          <Button
            type="button"
            variant="primary"
            className="px-2.5"
            disabled={swarmQuestionBusy || activeSwarmDraft.draft.trim() === ""}
            onClick={() => void askDirectorFromSwarmQuestion(send)}
          >
            {m.swarm_question_ask_director()}
          </Button>
        </>
      ) : busy || (researching && composerEmpty) ? (
        <Tooltip interactive content={m.chat_panel_stop()}>
          <IconButton
            className="send-btn"
            variant="filled"
            aria-label={m.chat_panel_stop()}
            onClick={stopTurnOrResearch}
          >
            <Square size={14} className="fill-current text-subtext" />
          </IconButton>
        </Tooltip>
      ) : paused && composerEmpty ? (
        <Tooltip interactive content={m.chat_panel_resume()}>
          <IconButton
            className="send-btn"
            variant="primary"
            aria-label={m.chat_panel_resume()}
            onClick={() => void resume()}
            disabled={switchingAgent || !canRun || resuming}
          >
            <Play size={16} className="fill-current" />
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
  );
}
