import type { LocalHardware } from "@/api/api.gen";
import { fmtMemory } from "./i18n";
import { m } from "@/paraglide/messages.js";

export function localMachineFacts(hw: LocalHardware) {
  return {
    processor: hw.chip ?? `${hw.os}/${hw.arch}`,
    cores: hw.cpuCount > 0 ? hw.cpuCount : null,
    memory: hw.memBytes === null ? null : fmtMemory(hw.memBytes),
    gpus: hw.gpus.length,
  };
}

export function defaultLocalName(hw: LocalHardware | undefined) {
  return hw?.laptop ? m.machine_this_laptop() : m.machine_this_computer();
}

export function localMachineSummary(hw: LocalHardware) {
  const { processor, cores, memory, gpus } = localMachineFacts(hw);
  return [processor, cores === null ? null : m.settings_cpu_cores({ count: cores }), memory, gpus === 0 ? null : m.settings_gpu_count({ count: gpus })]
    .filter(Boolean)
    .join(" · ");
}
