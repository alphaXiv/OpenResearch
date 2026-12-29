import { useEffect, useRef } from "react";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import { useMachines } from "@/hooks/useMachines";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useRequestedSettingsView(openView: (view: SettingsTab) => void, ownMachine: string | null) {
  const { hostConnect, settingsView } = useWorkspace().requests;
  const { openMachineSettings } = useMachines();
  useEffect(() => hostConnect.onSent(() => openMachineSettings(ownMachine, "compute")), [hostConnect, openMachineSettings, ownMachine]);
  const focusOpenedViewRef = useRef(openView);
  focusOpenedViewRef.current = openView;
  useEffect(() => {
    const take = () => {
      const requested = settingsView.take();
      if (requested) focusOpenedViewRef.current(requested);
    };
    take();
    return settingsView.onSent(take);
  }, [settingsView]);
}
