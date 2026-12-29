import { Compass } from "lucide-react";
import { useMemo, type ReactNode } from "react";

import type { SwarmMember } from "@/api/api";
import { MentionContext } from "@/components/files/Md";
import { YouAvatar } from "./YouMark";
import { cn } from "@/components/ui/cn";
import { AgentShapeMark } from "./AgentShapeMark";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";

type MentionActions = {
  inspect: (member: SwarmMember) => void;
  openDirector: () => void;
};

export function MentionChip({
  token,
  tone,
  mark,
  onClick,
}: {
  token: string;
  tone: string;
  mark?: ReactNode;
  onClick?: () => void;
}) {
  const className = cn("mention-chip inline-flex items-center gap-0.5 whitespace-nowrap rounded-xs border border-transparent px-1 align-baseline font-medium leading-snug", tone);
  if (!onClick) {
    return <span className={className}>{mark}{token}</span>;
  }
  return (
    <button
      type="button"
      onClick={(event) => {
        event.stopPropagation();
        onClick();
      }}
      className={cn(className, "cursor-pointer transition-opacity duration-120 ease-standard hover:opacity-80 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus")}
    >
      {mark}
      {token}
    </button>
  );
}

export function memberMentionChip(member: Pick<SwarmMember, "name" | "shape" | "tone">, onClick?: () => void) {
  const tones = memberToneClasses(member.tone);
  return (
    <MentionChip
      token={`@${member.name}`}
      tone={tones.mentionClass}
      mark={<AgentShapeMark shape={asAgentShape(member.shape)} size={10} className={tones.toneClass} />}
      onClick={onClick}
    />
  );
}

export function swarmMention(token: string, membersByName: Map<string, SwarmMember>, actions?: MentionActions): ReactNode {
  const name = token.slice(1).toLowerCase();
  if (name === "all") {
    return <MentionChip token={token} tone="bg-accent-amber-subtle text-ink-amber" />;
  }
  if (name === "operator") {
    return (
      <MentionChip
        token={token}
        tone="bg-accent-blue-subtle text-accent-blue-strong"
        mark={<YouAvatar size={10} className="text-current" />}
      />
    );
  }
  if (name === "director") {
    return (
      <MentionChip
        token={token}
        tone="bg-accent-teal-subtle text-ink-teal"
        mark={<Compass size={10} className="shrink-0 text-accent-teal" aria-hidden="true" />}
        onClick={actions?.openDirector}
      />
    );
  }
  const member = membersByName.get(name);
  if (!member) return token;
  return memberMentionChip(member, actions && (() => actions.inspect(member)));
}

export function SwarmMentions({ members, children }: { members?: SwarmMember[]; children: ReactNode }) {
  const render = useMemo(() => {
    if (!members) return null;
    const byName = new Map(members.map((member) => [member.name.toLowerCase(), member]));
    return (token: string) => swarmMention(token, byName);
  }, [members]);
  return <MentionContext value={render}>{children}</MentionContext>;
}
