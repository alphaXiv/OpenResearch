import type { ControlSwarmBody, SwarmConfig, SwarmDetail as GeneratedSwarmDetail } from "./api.gen";
import type { AgentSelection, SwarmDetail } from "./api";
import type { Requests } from "./requests";
import { withRun } from "./runs";

export function createSwarmsApi({ call }: Requests) {
  const listProjectSwarms = (projectId: string, signal?: AbortSignal) =>
    call("swarms.list", { id: projectId }, null, signal).then((r) => r.swarms);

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

  const postSwarmMessage = (swarmId: string, body: { body: string; replyTo?: number | null }) =>
    call("swarms.post", { id: swarmId }, body).then((r) => r.post);

  const markSwarmRead = (swarmId: string, postId: number) =>
    call("swarms.markRead", { id: swarmId }, { postId });

  const controlSwarm = (
    swarmId: string,
    action: "pause" | "resume" | "stop" | "limits",
    options?: Omit<ControlSwarmBody, "action">,
  ) =>
    call("swarms.control", { id: swarmId }, { action, ...options }).then(toSwarmDetail);

  const switchSwarmMemberAgent = (swarmId: string, memberId: string, agent: AgentSelection) =>
    call("swarms.switchMemberAgent", { id: swarmId, member_id: memberId }, { agent }).then(toSwarmDetail);

  const controlSwarmCheckin = (
    swarmId: string,
    action: "now" | "pause" | "resume" | "set_interval" | "ensure",
    intervalMs?: number,
  ) =>
    call("swarms.checkin", { id: swarmId }, {
      action,
      ...(intervalMs !== undefined ? { intervalMs } : {}),
    }).then(toSwarmDetail);

  const answerSwarmQuestion = (
    swarmId: string,
    questionId: string,
    body: { answers?: string[]; note?: string },
  ) =>
    call("swarms.answerQuestion", { id: swarmId, question_id: questionId }, body).then((r) => r.question);

  return {
    listProjectSwarms,
    createSwarm,
    getSwarm,
    getSessionSwarm,
    postSwarmMessage,
    markSwarmRead,
    controlSwarm,
    switchSwarmMemberAgent,
    controlSwarmCheckin,
    answerSwarmQuestion,
  };
}
