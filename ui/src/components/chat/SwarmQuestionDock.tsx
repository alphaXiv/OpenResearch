import type { SwarmMember } from "@/api/api";
import { AgentShapeMark } from "@/components/swarm/AgentShapeMark";
import type { SwarmAnswer } from "@/hooks/useAnswerSwarmQuestion";
import { m } from "@/paraglide/messages.js";
import { autoDir, ltr, pluralMessage } from "@/utils/i18n";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { QuestionDock } from "./QuestionDock";

export function SwarmQuestionDock({ swarm, hotkeys, onInspectMember }: {
  swarm: SwarmAnswer;
  hotkeys: boolean;
  onInspectMember?: (member: SwarmMember) => void;
}) {
  const {
    openSwarmQuestions, activeSwarmQuestionIndex, activeSwarmQuestion, activeSwarmDraft, activeSwarmPart, askerMember,
    swarmQuestionBusy, swarmQuestionsPaused, pickSwarmOption,
  } = swarm;
  if (!activeSwarmPart || !activeSwarmQuestion) return null;
  const subscriberCount = activeSwarmQuestion.subscriberMemberIds?.length ?? 0;
  const showTitleInHeader = activeSwarmQuestion.body.trim() !== activeSwarmQuestion.title.trim();
  const swarmHeader = (
    <>
      {askerMember && (
        <button
          type="button"
          onClick={() => onInspectMember?.(askerMember)}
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
      hotkeys={hotkeys}
      hotkeyScope="dock"
      searchTarget={false}
      header={swarmHeader}
      footnote={footnoteLines.length > 0 ? footnoteLines.join("\n") : undefined}
      onPick={pickSwarmOption}
    />
  );
}
