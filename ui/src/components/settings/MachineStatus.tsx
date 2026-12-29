import type { RemoteSessionInfo } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { StatusIndicator } from "@/components/ui";
import { cn } from "@/components/ui/cn";

export function machineStatus(session: RemoteSessionInfo | null, connecting = false) {
  if (connecting || (session && ["connecting", "reconnecting", "applying", "restarting"].includes(session.status))) {
    return { state: "connecting", tone: "info", label: m.remote_machine_connecting(), action: null } as const;
  }
  if (session?.status === "connected") {
    return { state: "connected", tone: "success", label: m.remote_machine_connected(), action: null } as const;
  }
  if (session?.needsUser === "hostKeyChanged") {
    return { state: "hostKeyChanged", tone: "warning", label: m.remote_machine_host_key_changed(), action: m.run_details() } as const;
  }
  if (session?.needsUser) {
    return { state: "needsSignIn", tone: "warning", label: m.remote_machine_needs_sign_in(), action: m.settings_sign_in() } as const;
  }
  if (session && (session.status !== "disconnected" || session.repairCommand !== null)) {
    return { state: "needsSetup", tone: "warning", label: m.remote_machine_needs_setup(), action: m.remote_setup_action() } as const;
  }
  if (session?.error && !session.canStartNewHost) {
    return { state: "failed", tone: "danger", label: m.remote_machine_failed(), action: m.run_details() } as const;
  }
  return { state: "disconnected", tone: "neutral", label: m.remote_machine_disconnected(), action: null } as const;
}

export function MachineStatus({ status, className }: { status: ReturnType<typeof machineStatus>; className?: string }) {
  return (
    <StatusIndicator
      tone={status.tone}
      live={status.state === "connecting"}
      stale={status.state === "disconnected"}
      className={cn("shrink-0 text-xs font-normal text-subtext", className)}
    >
      {status.label}
    </StatusIndicator>
  );
}
