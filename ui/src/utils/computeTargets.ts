import type { ComputeDefault, ComputeSettings, ComputeTargetId } from "@/api/api";
import { m } from "@/paraglide/messages.js";

export const TARGET_LABELS: Record<ComputeTargetId, () => string> = {
  local: m.compute_target_local,
  tinker: m.compute_target_tinker,
  hf: m.compute_target_hf,
  modal: m.compute_target_modal,
  k8s: m.compute_target_k8s,
  ssh: m.compute_target_ssh,
  slurm: m.compute_target_slurm,
  ray: m.compute_target_ray,
  vercel: m.compute_target_vercel,
  kaggle: m.kaggle_title,
  openresearch: m.compute_target_openresearch,
};

export function backendName(kind: string): string {
  switch (kind) {
    case "modal_job":
      return "Modal";
    case "kaggle_job":
      return m.kaggle_title();
    case "vercel_job":
      return "Vercel Sandbox";
    case "hf_job":
      return "Hugging Face";
    case "k8s_job":
      return "Kubernetes";
    case "ssh_job":
      return "SSH";
    case "slurm_job":
      return "Slurm";
    case "ray_job":
      return "Ray";
    case "openresearch_job":
      return "OpenResearch";
    case "local_job":
      return m.compute_target_local();
    case "tinker_job":
      return "Tinker";
    default:
      return kind || "—";
  }
}

export function machineDefault(settings: ComputeSettings): ComputeDefault {
  return {
    backend: settings.configuredDefaultBackend ?? settings.defaultBackend,
    flavor: settings.configuredDefaultFlavor ?? settings.defaultFlavor,
  };
}

export function computeLabel(target: ComputeDefault, targetLabel: (id: ComputeTargetId) => string) {
  const destination = targetLabel(target.backend);
  return target.flavor ? `${destination} · ${target.flavor}` : destination;
}
