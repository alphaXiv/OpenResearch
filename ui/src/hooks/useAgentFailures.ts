import { useMutate } from "@clo/react-mutation";
import { harnessModelLabel, type Harness } from "@/api/api";
import type { FailureActions, FailureInput } from "@/components/chat/ToolRows";
import { m } from "@/paraglide/messages.js";
import { mutClearUsageLimit } from "@/mutations/settings";
import { isSignInFailure } from "@/utils/chat/chatRendering";
import { recoveryAction as parseRecoveryAction } from "@/utils/chat/chatRecovery";
import { harnessDisplayName, harnessKey, selectionHarness } from "@/utils/chat/modelSelection";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import type { UsageLimits } from "./useUsageLimits";
import { useWorkspace } from "./useWorkspace";

export type AgentFailures = ReturnType<typeof useAgentFailures>;

export function useAgentFailures({ chat, agent, limits, signIn, recoverFailedTurn, compactSession, openModelPicker, setSettingsError }: {
  chat: ActiveChat;
  agent: AgentSelectionState;
  limits: UsageLimits;
  signIn: (harness: Harness | undefined, onReady?: () => void) => (() => void) | undefined;
  recoverFailedTurn: (turnId: string, action: "retry" | "continue") => Promise<void>;
  compactSession: () => Promise<void>;
  openModelPicker: () => void;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { messages } = chat;
  const { harnesses, composerSelection, activeHarness, selectedModel, agentSwitch } = agent;
  const { usage, limitTurn, limitFor } = limits;
  const agentName = activeHarness?.profile?.name ?? (activeHarness && harnessDisplayName(activeHarness));
  const accountOf = (entry: { harness: string; profile?: string | null }) =>
    activeHarness && entry.harness === activeHarness.id && (entry.profile ?? null) === (activeHarness.profile?.id ?? null);
  const usageLimit = composerSelection && limitFor(composerSelection);
  const limitName = usageLimit?.model && selectedModel ? harnessModelLabel(selectedModel) : usageLimit?.model ?? agentName;
  const unknownReset = limitTurn?.resetAt == null && limitTurn?.cause === "usage_limit";
  const limitRetry = activeHarness && limitTurn?.turnId && limitTurn.recoveryAction && (usageLimit || unknownReset)
    && (!limitTurn.harness
      || (limitTurn.harness === activeHarness.id && (limitTurn.profile ?? null) === (activeHarness.profile?.id ?? null)))
    ? { turnId: limitTurn.turnId, action: limitTurn.recoveryAction }
    : undefined;
  const clearLimit = useMutate(mutClearUsageLimit);

  const composerSignedOut = activeHarness?.authState === "needsLogin" && (activeHarness.id !== "claude-code" || Boolean(activeHarness.profile) || activeHarness.loginEligible);
  const signedOutTurn = composerSignedOut && messages.at(-1)?.parts.find((part) => part.id === "turn-recovery" && isSignInFailure(part));
  const signInTurn = signedOutTurn ? signedOutTurn.state?.input : undefined;
  const signInRecovery = parseRecoveryAction(signInTurn?.recoveryAction);
  const composerSignIn = composerSignedOut ? signIn(activeHarness, () => {
    if (signInTurn?.turnId && (signInRecovery === "retry" || signInRecovery === "continue")) {
      void recoverFailedTurn(signInTurn.turnId, signInRecovery);
    }
  }) : undefined;
  const failedAgent = (input: FailureInput) => input.harness
    ? selectionHarness(harnesses, { harness: input.harness, profile: input.profile ?? null }) ?? (input.harness === activeHarness?.id ? activeHarness : undefined)
    : activeHarness;
  const failureActions: FailureActions | undefined = activeHarness && {
    agent: failedAgent,
    fix: (cause, input) => {
      if (cause === "sign_in") {
        const agent = failedAgent(input);
        const action = parseRecoveryAction(input.recoveryAction);
        if (agent && harnessKey(agent) === harnessKey(activeHarness) && composerSignIn) return undefined;
        return signIn(agent, () => { if (input.turnId && (action === "retry" || action === "continue")) void recoverFailedTurn(input.turnId, action); });
      }
      if (cause === "model_unavailable" || cause === "usage_limit") return () => openModelPicker();
      if (cause === "context_full" && activeHarness.supportsCompaction) return () => void compactSession();
      return undefined;
    },
  };

  return {
    agentName, usageLimit, limitName, limitRetry, limitPlan: usageLimit?.model ? undefined : usage?.plans?.find(accountOf),
    clearLimit: !limitRetry && usageLimit ? {
      run: () => clearLimit.runWithOptions(workspace, usageLimit, {
        onError: (error) => setSettingsError(m.chat_recover_failed({ error: ltr(errorText(error)) })),
      }),
      busy: clearLimit.isPending || agentSwitch.isPending,
    } : undefined,
    composerSignIn, failureActions,
  };
}
