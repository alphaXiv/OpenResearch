import { useCallback, useRef, useState } from "react";
import { m } from "@/paraglide/messages.js";
import { mutRecoverChatTurn } from "@/mutations/chat";
import { recoveryTurnOptions } from "@/utils/chat/chatRecovery";
import type { ComposerSettings } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";
import { useOnChatChange } from "./useOnChatChange";
import { useWorkspace } from "./useWorkspace";

const EMPTY_RECOVERY_OVERRIDES = {};

export function useTurnRecovery({ activeId, reseedSession, setSettingsError }: {
  activeId: string | null;
  reseedSession: (sessionId: string) => Promise<void>;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const [recoveryOverrides, setRecoveryOverrides] = useState<ComposerSettings>(EMPTY_RECOVERY_OVERRIDES);
  const [recoveringTurnId, setRecoveringTurnId] = useState<string | null>(null);
  const recoveringTurnRef = useRef(false);
  const clearRecoveryOverrides = useCallback(() => setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES), []);
  useOnChatChange(activeId, clearRecoveryOverrides);
  const recoverFailedTurn = useCallback(
    async (turnId: string, action: "retry" | "continue") => {
      if (!activeId || recoveringTurnRef.current) return;
      recoveringTurnRef.current = true;
      setSettingsError(null);
      setRecoveringTurnId(turnId);
      try {
        const turnOpts = recoveryTurnOptions({
          model: recoveryOverrides.model,
          serviceTier: recoveryOverrides.serviceTier,
          permissionMode: recoveryOverrides.permissionMode,
          planMode: recoveryOverrides.planMode,
          reasoningLevel: recoveryOverrides.reasoningLevel,
        });
        const sessionId = activeId;
        const response = await mutRecoverChatTurn.runAsHeadlessPromise(workspace, sessionId, turnId, action, turnOpts, {});
        if (response.turn.existing) await reseedSession(sessionId);
        setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES);
      } catch (error) {
        setSettingsError(m.chat_recover_failed({ error: ltr(errorText(error)) }));
      } finally {
        recoveringTurnRef.current = false;
        setRecoveringTurnId(null);
      }
    },
    [workspace, activeId, recoveryOverrides, reseedSession, setSettingsError],
  );
  const recoverFailedTurnInBackground = useCallback((turnId: string, action: "retry" | "continue") => { void recoverFailedTurn(turnId, action); }, [recoverFailedTurn]);
  return { recoveringTurnId, recoverFailedTurn, recoverFailedTurnInBackground, setRecoveryOverrides, clearRecoveryOverrides };
}
