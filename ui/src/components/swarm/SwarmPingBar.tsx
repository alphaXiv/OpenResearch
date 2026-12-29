import { AtSign, ChevronDown, ChevronUp, Zap } from "lucide-react";
import { Fragment, useMemo, useState } from "react";
import type { SwarmPost } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { IconButton } from "@/components/ui";
import { isBreakthrough, mentionsOperator } from "./SwarmBoardContext";

type PingKind = "mention" | "breakthrough";

function pingCountLabel(kind: PingKind, count: number): string {
  const one = new Intl.PluralRules(getLocale()).select(count) === "one";
  if (kind === "mention") return one ? m.swarm_ping_mentions_one({ count }) : m.swarm_ping_mentions_other({ count });
  return one ? m.swarm_ping_breakthroughs_one({ count }) : m.swarm_ping_breakthroughs_other({ count });
}

export function SwarmPingBar({
  posts,
  lastReadPostId,
  onJumpToMessage,
}: {
  posts: SwarmPost[];
  lastReadPostId: number;
  onJumpToMessage: (postId: number) => void;
}) {
  const [pingCursor, setPingCursor] = useState<Partial<Record<PingKind, number>>>({});

  const pingGroups = useMemo(() => {
    const groups: { kind: PingKind; posts: SwarmPost[] }[] = [
      { kind: "mention", posts: posts.filter(mentionsOperator) },
      { kind: "breakthrough", posts: posts.filter((post) => isBreakthrough(post.meta)) },
    ];
    return groups.filter((group) => group.posts.length > 0);
  }, [posts]);

  function flipPing(kind: PingKind, list: SwarmPost[], step: 1 | -1) {
    const at = list.findIndex((post) => post.id === pingCursor[kind]);
    const firstUnread = list.findIndex((post) => post.id > lastReadPostId);
    const next = at === -1
      ? (firstUnread === -1 ? list.length - 1 : firstUnread)
      : (at + step + list.length) % list.length;
    const target = list.at(next);
    if (!target) return;
    setPingCursor((prev) => ({ ...prev, [kind]: target.id }));
    onJumpToMessage(target.id);
  }

  if (pingGroups.length === 0) return null;

  return (
    <div
      role="toolbar"
      aria-label={m.swarm_pings_label()}
      className="flex max-w-full items-center gap-0.5 self-start overflow-x-auto rounded-xl border border-border bg-background p-0.5 text-xs"
    >
      {pingGroups.map((group, idx) => {
        const isMention = group.kind === "mention";
        const at = group.posts.findIndex((post) => post.id === pingCursor[group.kind]);
        const fresh = group.posts.filter((post) => post.id > lastReadPostId).length;
        const position = { index: at + 1, count: group.posts.length };
        return (
          <Fragment key={group.kind}>
            {idx > 0 && <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />}
            <button
              type="button"
              onClick={() => flipPing(group.kind, group.posts, 1)}
              className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-lg px-2 py-1 font-medium text-text transition-colors duration-120 ease-standard hover:bg-hover-subtle focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
            >
              {isMention
                ? <AtSign size={12} className="shrink-0 text-accent-blue" aria-hidden="true" />
                : <Zap size={12} className="shrink-0 text-ink-green" aria-hidden="true" />}
              <span aria-live="polite" className="tabular-nums">
                {at === -1
                  ? pingCountLabel(group.kind, group.posts.length)
                  : isMention
                    ? m.swarm_ping_mention_position(position)
                    : m.swarm_ping_breakthrough_position(position)}
              </span>
              {fresh > 0 && (
                <span className="size-1.5 shrink-0 rounded-full bg-accent-blue">
                  <span className="sr-only">{m.swarm_ping_new({ count: fresh })}</span>
                </span>
              )}
            </button>
            <IconButton
              type="button"
              size="small"
              className="size-6 shrink-0 rounded-md"
              aria-label={isMention ? m.swarm_ping_previous_mention() : m.swarm_ping_previous_breakthrough()}
              onClick={() => flipPing(group.kind, group.posts, -1)}
            >
              <ChevronUp size={13} />
            </IconButton>
            <IconButton
              type="button"
              size="small"
              className="size-6 shrink-0 rounded-md"
              aria-label={isMention ? m.swarm_ping_next_mention() : m.swarm_ping_next_breakthrough()}
              onClick={() => flipPing(group.kind, group.posts, 1)}
            >
              <ChevronDown size={13} />
            </IconButton>
          </Fragment>
        );
      })}
    </div>
  );
}
