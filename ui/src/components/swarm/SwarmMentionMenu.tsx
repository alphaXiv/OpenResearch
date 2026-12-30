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
      {options.map((option, idx) => {
        const active = idx === activeIndex;
        const tones = option.member ? memberToneClasses(option.member.tone) : null;
        return (
          <button
            key={option.handle}
            type="button"
            role="option"
            aria-selected={active}
            onMouseDown={(event) => {
              event.preventDefault();
              onChoose(option);
            }}
            onMouseEnter={() => onActivate(idx)}
            className={cn(
              "flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs transition-colors duration-100 ease-standard",
              active ? "bg-surface text-text" : "text-subtext hover:bg-surface/60",
            )}
          >
            {option.member ? (
              <AgentShapeMark
                shape={asAgentShape(option.member.shape)}
                size={12}
                className={tones?.toneClass}
              />
            ) : (
              <SwarmIcon size={12} className="shrink-0 text-ink-amber" />
            )}
            <span
              className={cn(
                "font-medium",
                option.member ? tones?.toneClass : "text-ink-amber",
              )}
            >
              {autoDir(option.handle)}
            </span>
            {option.member ? (
              <span className="inline-flex min-w-0 items-center gap-1 truncate text-subtext">
                <ModelMark model={{ id: option.member.model }} harness={option.member.harness} size={11} />
                <span className="truncate">{autoDir(option.prettyModel ?? option.member.model)}</span>
              </span>
            ) : (
              <span className="truncate text-2xs text-muted">
                {m.swarm_mention_all_description()}
              </span>
            )}
            {option.member && (
              <span
                className={cn(
                  "ms-auto size-1.5 shrink-0 rounded-full",
                  option.member.busy ? "bg-accent-green" : "bg-border-strong",
                )}
                aria-hidden="true"
              />
            )}
          </button>
        );
      })}
    </div>
  );
}
