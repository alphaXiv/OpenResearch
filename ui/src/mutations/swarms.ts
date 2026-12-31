import type { Workspace } from "@/hooks/useWorkspace";
import { mutations } from "./client";

export const mutPostSwarmMessage = mutations.define({
  id: "swarm/post",
  mutate: (ws: Workspace, swarmId: string, body: string, replyTo: number | null) => ws.call("swarms.post", { id: swarmId }, { body, replyTo }).then((r) => r.post),
  optimistic: () => {},
  key: ({ args: [ws, swarmId] }) => [ws.identity, swarmId],
  describe: "post the message",
  describeResult: null,
});

export const mutMarkSwarmRead = mutations.define({
  id: "swarm/read",
  mutate: (ws: Workspace, swarmId: string, postId: number) => ws.call("swarms.markRead", { id: swarmId }, { postId }),
  optimistic: () => {},
  key: ({ args: [ws, swarmId, postId] }) => [ws.identity, swarmId, String(postId)],
  describe: "mark the messages as read",
  describeResult: null,
});
