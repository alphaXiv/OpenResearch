import type { SwarmDetail } from "@/api/api";
import { SwarmProposalDock, type SwarmLaunchRequest } from "@/components/swarm/SwarmProposalDock";
import type { PendingPrompts } from "@/hooks/usePendingPrompts";
import type { Respond } from "@/hooks/useRespond";

export function PendingSwarmProposal({
  prompts, projectId, activeId, respond, onOpenAgentSettings, onLaunchSwarm, onSwarmStarted, onActiveSessionChange, onOpenSideChat,
}: {
  prompts: PendingPrompts;
  projectId: string;
  activeId: string | null;
  respond: Respond;
  onOpenAgentSettings: () => void;
  onLaunchSwarm?: (request: SwarmLaunchRequest) => void;
  onSwarmStarted?: (detail: SwarmDetail) => void;
  onActiveSessionChange: (sessionId: string) => void;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
}) {
  const { dockedSwarmProposal, pendingSwarmProposals } = prompts;
  if (!dockedSwarmProposal) return null;
  return (
    <SwarmProposalDock
      key={dockedSwarmProposal.partId}
      proposalKey={dockedSwarmProposal.key}
      proposal={dockedSwarmProposal.proposal}
      projectId={projectId}
      sourceSessionId={activeId}
      onOpenAgentSettings={onOpenAgentSettings}
      onCancel={() => {
        for (const pending of pendingSwarmProposals) {
          void respond({ promptId: pending.id, approve: false });
        }
      }}
      onLaunch={onLaunchSwarm ? (req) => {
        const promptIds = pendingSwarmProposals.map((pending) => pending.id);
        const approvedId = dockedSwarmProposal.partId;
        onLaunchSwarm({
          ...req,
          onCreated: () => {
            for (const promptId of promptIds) {
              void respond({ promptId, approve: promptId === approvedId });
            }
          },
        });
      } : undefined}
      onStarted={async (detail) => {
        for (const pending of pendingSwarmProposals) {
          await respond({ promptId: pending.id, approve: pending.id === dockedSwarmProposal.partId });
        }
        if (onSwarmStarted) {
          onSwarmStarted(detail);
        } else {
          onActiveSessionChange(detail.swarm.sessionId);
          onOpenSideChat?.(detail.swarm.sessionId, "");
        }
      }}
    />
  );
}
