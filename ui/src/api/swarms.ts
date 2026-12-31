import type { SwarmConfig, SwarmDetail as GeneratedSwarmDetail } from "./api.gen";
import type { SwarmDetail } from "./api";
import type { Requests } from "./requests";
import { withRun } from "./runs";

export function createSwarmsApi({ call }: Requests) {
  const toSwarmDetail = (detail: GeneratedSwarmDetail): SwarmDetail => ({ ...detail, shownRuns: detail.shownRuns.map(withRun) });

  const createSwarm = (
    projectId: string,
    body: { sessionId?: string; sourceSessionId?: string; title?: string; goal: string; config: SwarmConfig },
  ) => call("swarms.create", { id: projectId }, body).then(toSwarmDetail);

  const getSwarm = (swarmId: string, signal?: AbortSignal) =>
    call("swarms.get", { id: swarmId }, null, signal).then(toSwarmDetail);

  const getSessionSwarm = (sessionId: string, signal?: AbortSignal) =>
    (call("chats.swarm", { id: sessionId }, null, signal)).then(
      (r) => (r.swarm ? toSwarmDetail(r) : null),
    );

  return {
    createSwarm,
    getSwarm,
    getSessionSwarm,
  };
}
