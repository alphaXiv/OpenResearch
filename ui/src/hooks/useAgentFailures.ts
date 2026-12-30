import type { ChatMessage, Harness } from "@/api/api";
import type { FailureActions, FailureInput } from "@/components/chat/ToolRows";
import type { TurnControls } from "@/hooks/useTurnControls";
import { isSignInFailure } from "@/utils/chat/chatRendering";
import { recoveryAction } from "@/utils/chat/chatRecovery";
import { harnessKey, selectionHarness } from "@/utils/chat/modelSelection";

export function useAgentFailures({ messages, harnesses, activeHarness, openModelPicker, recoverTurn, compactSession, signIn }: {
  messages: ChatMessage[];
  harnesses: Harness[];
  activeHarness: Harness | undefined;
  openModelPicker: () => void;
  recoverTurn: TurnControls["recoverTurn"];
  compactSession: () => Promise<void>;
  signIn: (harness: Harness | undefined, onReady?: () => void) => (() => void) | undefined;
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
