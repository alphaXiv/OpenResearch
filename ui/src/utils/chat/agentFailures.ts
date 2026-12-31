import type { ChatMessage, Harness } from "@/api/api";
import type { FailureActions, FailureInput } from "@/components/chat/ToolRows";
import type { AgentChoice } from "@/components/chat/useAgentSelection";
import type { TurnControls } from "@/components/chat/useTurnControls";
import { isSignInFailure } from "./chatRendering";
import { recoveryAction } from "./chatRecovery";
import { harnessKey, selectionHarness } from "./modelSelection";

export function agentFailures(messages: ChatMessage[], { harnesses, activeHarness, openModelPicker }: AgentChoice, { signIn, recoverTurn, compactSession }: {
  signIn: (harness: Harness | undefined, onReady?: () => void) => (() => void) | undefined;
  recoverTurn: TurnControls["recoverTurn"];
  compactSession: () => Promise<void>;
}) {
  const signInAndRecover = (agent: Harness | undefined, input: FailureInput | undefined) => signIn(agent, () => {
    const action = recoveryAction(input?.recoveryAction);
    if (input?.turnId && action) recoverTurn(input.turnId, action);
  });
  const signedOut = activeHarness?.authState === "needsLogin"
    && (activeHarness.id !== "claude-code" || Boolean(activeHarness.profile) || activeHarness.loginEligible);
  const composerSignIn = signedOut
    ? signInAndRecover(activeHarness, messages.at(-1)?.parts.find((part) => part.id === "turn-recovery" && isSignInFailure(part))?.state?.input)
    : undefined;
  const failedAgent = (input: FailureInput) => input.harness
    ? selectionHarness(harnesses, { harness: input.harness, profile: input.profile ?? null }) ?? (input.harness === activeHarness?.id ? activeHarness : undefined)
    : activeHarness;
  const failure: FailureActions | undefined = activeHarness && {
    agent: failedAgent,
    fix: (cause, input) => {
      if (cause === "sign_in") {
        const agent = failedAgent(input);
        if (agent && harnessKey(agent) === harnessKey(activeHarness) && composerSignIn) return undefined;
        return signInAndRecover(agent, input);
      }
      if (cause === "model_unavailable" || cause === "usage_limit") return openModelPicker;
      if (cause === "context_full" && activeHarness.supportsCompaction) return () => void compactSession();
      return undefined;
    },
  };
  return { composerSignIn, failure };
}
