import { AgentShapeMark } from "@/components/swarm/AgentShapeMark";
import type { SwarmQuestions } from "@/hooks/useSwarmQuestions";
import { m } from "@/paraglide/messages.js";
import { autoDir, ltr, pluralMessage } from "@/utils/i18n";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { QuestionDock } from "./QuestionDock";

export function SwarmQuestionDock({ swarm: { question, part, index, total, answer, busy, paused, pick, asker, onInspectMember }, hotkeys }: {
  swarm: SwarmQuestions;
  hotkeys: boolean;
}) {
  if (!question || !part) return null;
  const subscriberCount = question.subscriberMemberIds?.length ?? 0;
  const showTitleInHeader = question.body.trim() !== question.title.trim();
  const swarmHeader = (
    <>
      {asker && (
        <button
          type="button"
          onClick={() => onInspectMember?.(asker)}
          className="inline-flex shrink-0 cursor-pointer items-center gap-1 font-medium hover:underline focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
        >
          <AgentShapeMark shape={asAgentShape(asker.shape)} size={11} className={memberToneClasses(asker.tone).toneClass} />
          <span className={memberToneClasses(asker.tone).toneClass}>@{autoDir(asker.name)}</span>
        </button>
      )}
      {subscriberCount > 0 && (
        <span className="shrink-0 text-xs text-muted">
          {pluralMessage(subscriberCount, m.swarm_question_subscribers_one, m.swarm_question_subscribers_other)({ count: subscriberCount })}
        </span>
      )}
      {asker && (
        <span aria-hidden="true" className="text-muted">·</span>
      )}
      <span className="shrink-0 font-mono text-xs text-muted">{ltr(question.id)}</span>
      {showTitleInHeader && (
        <>
          <span aria-hidden="true" className="text-muted">·</span>
          <span className="min-w-0 truncate">{autoDir(question.title)}</span>
        </>
      )}
    </>
  );
  const footnoteLines = [
    question.directorNote?.trim() || null,
    question.fallbackAction?.trim()
      ? `${m.swarm_question_meanwhile()} ${question.fallbackAction.trim()}`
      : null,
    paused ? m.swarm_question_paused_hint() : null,
  ].filter((line): line is string => Boolean(line));
  return (
    <QuestionDock
      key={part.id}
      part={part}
      index={index}
      total={total}
      picked={answer.picked}
      disabled={busy || paused}
      hotkeys={hotkeys}
      hotkeyScope="dock"
      searchTarget={false}
      header={swarmHeader}
      footnote={footnoteLines.length > 0 ? footnoteLines.join("\n") : undefined}
      onPick={pick}
    />
  );
}
