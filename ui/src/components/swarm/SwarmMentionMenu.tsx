import type { MentionOption } from "@/hooks/useSwarmMentionCompletion";
import { ModelMark } from "@/components/settings/HarnessLogo";
import { cn } from "@/components/ui/cn";
import { m } from "@/paraglide/messages.js";
import { autoDir } from "@/utils/i18n";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { AgentShapeMark } from "./AgentShapeMark";
import { SwarmIcon } from "./SwarmIcon";

export function SwarmMentionMenu({ options, activeIndex, onActivate, onChoose }: {
  options: MentionOption[];
  activeIndex: number;
  onActivate: (index: number) => void;
  onChoose: (option: MentionOption) => void;
}) {
  return (
    <div
      role="listbox"
      aria-label={m.swarm_mention_action()}
      className="absolute inset-x-0 bottom-full z-40 mb-1.5 max-h-60 overflow-y-auto rounded-xl border border-border bg-background p-1.5 shadow-menu"
    >
      {options.map(({ handle, member, modelName }, idx) => {
        const active = idx === activeIndex;
        const toneClass = member ? memberToneClasses(member.tone).toneClass : "text-ink-amber";
        return (
          <button
            key={handle}
            type="button"
            role="option"
            aria-selected={active}
            onMouseDown={(event) => {
              event.preventDefault();
              onChoose({ handle, member, modelName });
            }}
            onMouseEnter={() => onActivate(idx)}
            className={cn(
              "flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs transition-colors duration-100 ease-standard",
              active ? "bg-surface text-text" : "text-subtext hover:bg-surface/60",
            )}
          >
            {member
              ? <AgentShapeMark shape={asAgentShape(member.shape)} size={12} className={toneClass} />
              : <SwarmIcon size={12} className="shrink-0 text-ink-amber" />}
            <span className={cn("font-medium", toneClass)}>{autoDir(handle)}</span>
            {member ? (
              <>
                <span className="inline-flex min-w-0 items-center gap-1 truncate text-subtext">
                  <ModelMark model={{ id: member.model }} harness={member.harness} size={11} />
                  <span className="truncate">{autoDir(modelName ?? member.model)}</span>
                </span>
                <span
                  className={cn("ms-auto size-1.5 shrink-0 rounded-full", member.busy ? "bg-accent-green" : "bg-border-strong")}
                  aria-hidden="true"
                />
              </>
            ) : (
              <span className="truncate text-2xs text-muted">{m.swarm_mention_all_description()}</span>
            )}
          </button>
        );
      })}
    </div>
  );
}
