import type { ChatActiveRun, ChatSession, Swarm } from "@/api/api";
import { isUsageLimitError } from "./chatRendering";
import { runActive } from "@/utils/runs/runDisplay";

export type ChatStatus =
  | { kind: "input" }
  | { kind: "swarm"; running: boolean; endsAt: number | null; since: number }
  | { kind: "queued"; since: number; runs: number }
  | { kind: "running"; since: number; runs: number }
  | { kind: "working"; since: number | null }
  | { kind: "background"; since: number; tasks: number }
  | { kind: "limited" }
  | { kind: "failed"; error: string | null }
  | { kind: "done"; since: number };

export const chatStatusWorking = (status: ChatStatus) =>
  (status.kind === "swarm" && status.running)
  || status.kind === "queued"
  || status.kind === "running"
  || status.kind === "working"
  || status.kind === "background";

export function chatStatus(
  session: ChatSession,
  busy: boolean,
  waiting: boolean,
  runs: readonly ChatActiveRun[],
  swarm?: Swarm | null,
): ChatStatus {
  if (waiting) return { kind: "input" };

  if (swarm) {
    const running = swarm.status === "running";
    return {
      kind: "swarm",
      running,
      endsAt: running ? (swarm.endsAt ?? null) : null,
      since: running ? swarm.startedAt : (swarm.endedAt ?? swarm.updatedAt),
    };
  }

  const live = runs.filter((item) => runActive(item.run.status));
  const running = live.filter((item) => item.run.status === "running");
  if (running.length) {
    const since = Math.min(...running.map((item) => item.run.startedAt ?? item.run.createdAt));
    return { kind: "running", since, runs: running.length };
  }
  if (live.length) return { kind: "queued", since: Math.min(...live.map((item) => item.run.createdAt)), runs: live.length };

  const turn = session.lastTurn;
  const turnLive = turn && (turn.state === "preparing" || turn.state === "retrying" || turn.state === "running");
  if (busy) return { kind: "working", since: turnLive ? turn.startedAt : null };
  if (session.background) return { kind: "background", since: session.background.since, tasks: session.background.count };

  if (turn?.state === "failed") {
    return isUsageLimitError(turn.errorKind, turn.error ?? "") ? { kind: "limited" } : { kind: "failed", error: turn.error };
  }
  return { kind: "done", since: session.updatedAt };
}
