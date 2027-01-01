import { useMemo, type ReactNode } from "react";
import type { SwarmDetail } from "@/api/api";
import { SwarmMentions } from "./MentionChip";
import { SwarmBoardContext } from "./SwarmBoardContext";

export function SwarmScope({ detail, sessionId, onJumpToPost, children }: {
  detail: SwarmDetail | null;
  sessionId: string | null;
  onJumpToPost: (swarmId: string, postId: number) => void;
  children: ReactNode;
}) {
  const context = useMemo(() => detail && sessionId
    ? { detail, viewerSessionId: sessionId, onJumpToBoardPost: (postId: number) => onJumpToPost(detail.swarm.id, postId) }
    : null, [detail, sessionId, onJumpToPost]);
  return (
    <SwarmBoardContext value={context}>
      <SwarmMentions members={context?.detail.members}>{children}</SwarmMentions>
    </SwarmBoardContext>
  );
}
