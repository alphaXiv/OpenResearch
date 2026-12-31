import type { Harness } from "@/api/api";

export type SetupAction = "install" | "update" | "login";
export type SetupPhase = "preview" | "running" | "checking" | "error";

export function setupAction(h: Pick<Harness, "installed" | "installBroken" | "authState" | "needsConfigRepair" | "adapterMissing">): SetupAction {
  if (h.adapterMissing || !h.installed || h.installBroken) return "install";
  return h.authState === "unsupported" && !h.needsConfigRepair ? "update" : "login";
}

export function initialPhase(h: Pick<Harness, "needsConfigRepair">, action: SetupAction, managed = false): SetupPhase {
  if (h.needsConfigRepair) return "error";
  return action === "login" || (action === "install" && managed) ? "running" : "preview";
}

export function recheckedAction(current: Harness | undefined, action: SetupAction): SetupAction | null {
  if (!current || current.needsConfigRepair) return null;
  const next = setupAction(current);
  return next === action ? null : next;
}
