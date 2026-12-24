import { useMemo } from "react";
import type { SwarmDetail } from "../../api";
import { SwarmMentions } from "./MentionChip";
import { SwarmBoardContext, type SwarmBoardContextValue } from "./SwarmBoardContext";

export function SwarmScope({ detail, viewerSessionId, onJumpToBoardPost, children }: {
  detail: SwarmDetail | null;
  viewerSessionId: string | null;
  onJumpToBoardPost: (swarmId: string, postId: number) => void;
  children: React.ReactNode;
}) {
  const value = useMemo<SwarmBoardContextValue | null>(() => detail && viewerSessionId
    ? { detail, viewerSessionId, onJumpToBoardPost: (postId) => onJumpToBoardPost(detail.swarm.id, postId) }
    : null, [detail, viewerSessionId, onJumpToBoardPost]);
  return (
    <SwarmBoardContext value={value}>
      <SwarmMentions members={value?.detail.members}>{children}</SwarmMentions>
    </SwarmBoardContext>
  );
}
