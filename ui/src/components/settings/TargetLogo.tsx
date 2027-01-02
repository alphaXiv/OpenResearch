import { useMachines } from "@/hooks/useMachines";
import { useContext } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { TARGET_LABELS } from "@/utils/computeTargets";
import { Server } from "lucide-react";
import type { ComputeTargetId } from "@/api/api";
import { RuntimeContext } from "@/components/layout/RemoteRuntime";
import { BackendLogo } from "./BackendLogos";

const TARGET_KIND: Record<ComputeTargetId, string> = {
  local: "local_job",
  tinker: "tinker_job",
  hf: "hf_job",
  modal: "modal_job",
  k8s: "k8s_job",
  ssh: "ssh_job",
  slurm: "slurm_job",
  ray: "ray_job",
  vercel: "vercel_job",
  kaggle: "kaggle_job",
  openresearch: "openresearch_job",
};

function useTargetHost() {
  const machines = useMachines();
  const { identity } = useWorkspace();
  const runtime = useContext(RuntimeContext);
  const session = machines.machines.find((entry) => entry.workspace.identity === identity)?.session;
  const standaloneHost = machines.oneMachine && runtime?.kind === "ssh" ? runtime.session.host : null;
  return session?.host ?? standaloneHost;
}

export function useTargetLabel() {
  const machine = useMachines().machineName(useTargetHost() ?? "local");
  return (id: ComputeTargetId) => id === "local" ? machine : TARGET_LABELS[id]();
}

export function TargetLogo({ id, size }: { id: ComputeTargetId; size: number }) {
  const { LocalIcon } = useMachines();
  const host = useTargetHost();
  if (id !== "local") return <BackendLogo kind={TARGET_KIND[id]} size={size} />;
  const Icon = host ? Server : LocalIcon;
  return <Icon size={size} strokeWidth={1.5} aria-hidden="true" />;
}
