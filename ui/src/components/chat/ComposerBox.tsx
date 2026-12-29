import type { ReactNode, RefObject } from "react";
import { Plus, X } from "lucide-react";
import { IconButton, Tooltip } from "@/components/ui";
import type { ActiveChat } from "@/hooks/useActiveChat";
import type { AgentFailures } from "@/hooks/useAgentFailures";
import type { AgentSelectionState } from "@/hooks/useAgentSelection";
import type { SwarmAnswer } from "@/hooks/useAnswerSwarmQuestion";
import type { CommandCompletions } from "@/hooks/useCommandCompletions";
import type { ComposerAttachments } from "@/hooks/useComposerAttachments";
import type { ComposerDraft } from "@/hooks/useComposerDraft";
import type { MentionCompletions } from "@/hooks/useMentionCompletions";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { autoDir, ltr } from "@/utils/i18n";
import { ComposerAnnotations } from "./Annotations";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "./ComposerEditor";
import { MentionMenu } from "./MentionMenu";
import { harnessLabel, knownHarness } from "./ModelPicker";
import type { useQuestions } from "./QuestionDock";
import { SkillMenu } from "./SkillMenu";

export function ComposerBox({
  projectId, embedded, chat, composer, composerRef, agent, failures, attachmentState, commandCompletions, mentionCompletions, chipSource,
  questions, swarm, bashMode, swarmProposed, settingsError, demoHintId, notice, questionDock, controls, onSubmit,
}: {
  projectId: string;
  embedded: boolean;
  chat: ActiveChat;
  composer: ComposerDraft;
  composerRef: RefObject<ComposerEditorHandle | null>;
  agent: AgentSelectionState;
  failures: AgentFailures;
  attachmentState: ComposerAttachments;
  commandCompletions: CommandCompletions;
  mentionCompletions: MentionCompletions;
  chipSource: ChipSource;
  questions: ReturnType<typeof useQuestions>;
  swarm: SwarmAnswer;
  bashMode: boolean;
  swarmProposed: boolean;
  settingsError: string | null;
  demoHintId: string | undefined;
  notice: ReactNode;
  questionDock: ReactNode;
  controls: ReactNode;
  onSubmit: (event: KeyboardEvent) => void;
}) {
  const { composers } = useWorkspace();
  const { activeId } = chat;
  const { stashKey, draft, annotations, missing, newProject, edit } = composer;
  const { composerSelection, activeHarness } = agent;
  const { agentName, composerSignIn } = failures;
  const { addDropped, onComposerPaste, draggingFiles, attachmentError } = attachmentState;
  const { skillMatches, skillMenuOpen, activeSkillIdx, setSkillIdx, pickSkill, onDraftChange, onSkillMenuKeyDown } = commandCompletions;
  const { mentionMatches, mentionMenuOpen, activeMentionIdx, setMentionIdx, pickMention, onMentionMenuKeyDown } = mentionCompletions;
  const { activeSwarmDraftKey, activeSwarmDraft, activeSwarmPart, swarmQuestionBusy } = swarm;
  const askingNative = questions.part !== null;
  const askingSwarm = !askingNative && activeSwarmPart !== null;
  const asking = askingNative || askingSwarm;
  const composerKey = questions.key ?? activeSwarmDraftKey ?? stashKey;
  const composerText = askingNative ? questions.answer.draft : askingSwarm ? activeSwarmDraft.draft : draft;
  return (
    <div className={`composer-box relative flex flex-col min-h-0 rounded-xl border ${bashMode && !asking ? "border-accent-amber" : "border-border"} bg-background shadow-control-subtle`}>
      {draggingFiles && !asking && (
        <div aria-hidden="true" className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center gap-2 rounded-xl border-2 border-dashed border-accent-blue-border bg-background/85 text-accent-blue-strong">
          <Plus size={18} />
          <span className="text-sm font-medium">{m.chat_drop_to_attach()}</span>
        </div>
      )}
      {notice}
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
            edit({ annotations: [] });
            window.requestAnimationFrame(() => composerRef.current?.focus());
          }}
          onRemove={(id) => {
            const remaining = annotations.filter((annotation) => annotation.id !== id);
            edit({ annotations: remaining });
            if (remaining.length === 0) {
              window.requestAnimationFrame(() => composerRef.current?.focus());
            }
          }}
        />
      )}
      {attachmentError && (
        <div className="composer-attach-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
          {attachmentError}
        </div>
      )}
      {missing.length > 0 && !asking && (
        <div className="flex items-center gap-2 pt-1.5 ps-3 pe-1.5 text-sm text-accent-red">
          <span role="alert" className="min-w-0 flex-1 wrap-anywhere">
            {m.chat_attach_again({ names: new Intl.ListFormat(getLocale()).format(missing.map(ltr)) })}
          </span>
          <Tooltip interactive content={m.chat_panel_dismiss_demo_hint()}>
            <IconButton
              size="small"
              aria-label={m.chat_panel_dismiss_demo_hint()}
              onClick={() => {
                edit({ missing: [] });
                composerRef.current?.focus();
              }}
            >
              <X size={14} />
            </IconButton>
          </Tooltip>
        </div>
      )}
      {settingsError && (
        <div className="composer-settings-error pt-1.5 px-3 pb-0 text-sm text-accent-red" role="alert">
          {settingsError}
        </div>
      )}
      {questionDock}
      {/* The answer lines up with the question's text above it. */}
      <div className={`composer-input flex min-w-0 items-end ${asking ? "relative [--composer-pad-x:1rem]" : ""}`}>
        <ComposerEditor
          ref={composerRef}
          value={composerText}
          describedBy={demoHintId}
          placeholder={
            askingNative
              ? questions.answer.picked.length > 0
                ? m.chat_question_add_note()
                : questions.part?.prompt?.options?.length
                  ? m.chat_question_custom_response()
                  : m.chat_question_your_answer()
              : askingSwarm
                ? m.swarm_question_composer_placeholder()
              : swarmProposed
                ? m.swarm_proposal_composer_placeholder()
              : composerSelection && !knownHarness(composerSelection.harness)
                ? m.chat_harness_needs_update({ harness: ltr(harnessLabel(composerSelection.harness, activeHarness?.name)) })
              : composerSelection && !activeHarness?.agentReady && !activeHarness?.catalogPending
                ? composerSignIn
                  ? m.add_agent_sign_in_title({ name: autoDir(agentName ?? activeHarness?.name ?? "") })
                  : m.chat_harness_unavailable({ harness: ltr(harnessLabel(composerSelection.harness, activeHarness?.name)) })
                : newProject !== null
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
          draftKey={composerKey}
          resizeKey={embedded ? "orx:composer-height:side" : "orx:composer-height"}
          onFiles={asking ? () => {} : addDropped}
          onPaste={asking ? () => {} : onComposerPaste}
          onChange={(v, cursor, typed) => {
            if (asking) {
              if (v !== composerText) composers.edit(composerKey, { draft: v });
              return;
            }
            onDraftChange(v, cursor, typed);
          }}
          onKeyDown={(e) => {
            if (asking) return;
            if (!onSkillMenuKeyDown(e)) onMentionMenuKeyDown(e);
          }}
          onSubmit={onSubmit}
        />
        {controls}
      </div>
    </div>
  );
}
