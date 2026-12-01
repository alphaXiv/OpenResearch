import type { HarnessModel, ModelName } from "../src/api.ts";

/** A catalog model as `/api/harnesses` sends it. The server's reading of its name defaults to one model per id; `parsed` overrides it. */
export const model = (id: string, displayName?: string, parsed: Partial<ModelName> = {}): HarnessModel => ({
  id,
  ...(displayName ? { displayName } : {}),
  parsed: {
    key: id,
    family: id,
    series: id,
    version: null,
    label: displayName ?? id,
    variant: { effort: null, speed: null, fast: false, thinking: false, context: null },
    variantRank: 0,
    ...parsed,
  },
});
