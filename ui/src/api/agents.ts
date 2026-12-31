import type { HarnessId } from "./api.gen";
import type { Requests } from "./requests";

export function createAgentsApi({ refuse, json, request, call }: Requests) {
  const getUsage = (chat: string | null, signal?: AbortSignal) =>
    request("usage.get", null, { chat }, { signal }).then((r) => r.status === 404 ? null : json(r, "usage.get"));

  const getHarnesses = (refresh = false, retryRejected = false, signal?: AbortSignal, harness?: HarnessId) => {
    const query = { refresh: refresh ? 1 : null, retry: retryRejected ? 1 : null, harness: harness ?? null };
    return call("harnesses.list", null, query, signal).then((r) => {
      for (const model of r.harnesses.flatMap((h) => h.models)) model.parsed.variant.speed ??= model.parsed.variant.fast ? "fast" : null;
      return r.harnesses;
    });
  };

  const removeHarnessInstall = (id: HarnessId) => request("harnesses.install.remove", { id }, null).then(async (response) => {
    if (!response.ok) await refuse(response);
  });

  const getComputeUsage = (signal?: AbortSignal, backend?: string) =>
    request("compute.usage", null, { backend }, { signal })
      .then((r) => r.status === 404 ? null : json(r, "compute.usage"));

  return {
    getUsage,
    getComputeUsage,
    getHarnesses,
    removeHarnessInstall,
  };
}
