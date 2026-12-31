import { modelLabel, reasoningFor, reconcileReasoning, reconcileServiceTier, tidyModelName, type AgentSelection, type Harness, type HarnessId, type HarnessModel, type OptionChoice } from "@/api/api";
import { groupModelLines } from "./modelLines.ts";
import { fmtNumber } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";

export type ModelSelection = AgentSelection;

export const FREE_PROVIDER = "opencode";

const HARNESS_LABELS: Record<HarnessId, string> = {
  "claude-code": "Claude Code",
  codex: "Codex",
  opencode: "OpenCode",
  cursor: "Cursor",
  antigravity: "Google Antigravity",
};

export function knownHarness(id: HarnessId): boolean {
  return id in HARNESS_LABELS || id.startsWith("acp:");
}

export function harnessLabel(id: HarnessId, name?: string | null): string {
  return name || HARNESS_LABELS[id] || (id.startsWith("acp:") ? "ACP" : id);
}

function agentOff(h: Harness) {
  return h.id === "opencode" ? Boolean(h.offProviders?.includes(FREE_PROVIDER)) : Boolean(h.off);
}

export function defaultSelection(harnesses: Harness[]): ModelSelection | null {
  const ready = harnesses.find((h) => h.defaultModel && !agentOff(h));
  const model = ready?.defaultModel;
  if (!ready || !model) return null;
  return {
    harness: ready.id,
    profile: ready.profile?.id ?? null,
    model,
    serviceTier: reconcileServiceTier(ready, model, null),
    permissionMode: ready.options?.defaultPermissionMode ?? null,
    reasoningLevel: reasoningFor(ready, model).defaultId,
  };
}

export function skipTurnedOffAgent(harnesses: Harness[], selection: ModelSelection): ModelSelection {
  const harness = selectionHarness(harnesses, selection);
  return (harness && agentOff(harness) ? defaultSelection(harnesses) : null) ?? selection;
}

export function selectionHarness(harnesses: Harness[], selection: Pick<AgentSelection, "harness" | "profile"> | null | undefined): Harness | undefined {
  return selection ? harnesses.find((h) => h.id === selection.harness && (h.profile?.id ?? null) === (selection.profile ?? null)) : undefined;
}

type Agent = { harness: string; profile?: string | null };
export const sameAgent = (a: Agent, b: Agent) => a.harness === b.harness && (a.profile ?? null) === (b.profile ?? null);

export function harnessKey(h: Harness): string {
  return h.profile?.id ?? h.id;
}

export function keptInstall(h: Harness): boolean {
  return Boolean(h.managed && !h.profile && !["claude-code", "codex", "opencode"].includes(h.id));
}

export function modelsAvailable(count: number) {
  const message = new Intl.PluralRules(getLocale()).select(count) === "one" ? m.settings_models_available_one : m.settings_models_available;
  return message({ count: fmtNumber(count) });
}

export function agentModelLines(harness: string, models: HarnessModel[]) {
  const lines = groupModelLines(models.filter((model) => !model.parsed.superseded).map((model) => ({ tile: harness, model })));
  return [...lines.filter((line) => !line.older), ...lines.filter((line) => line.older)];
}

export function withAutoReviewer(choices: OptionChoice[], harness: Harness | undefined, reviewModel: string | null | undefined, chatModel: string | null | undefined): OptionChoice[] {
  if (harness?.id !== "opencode") return choices;
  const named = reviewModel && !chatModel?.startsWith("orx-local-") && tidyModelName(harness.models.find((model) => model.id === reviewModel)?.displayName ?? modelLabel(reviewModel));
  return choices.map((choice) => choice.id !== "auto" ? choice : { ...choice, description: named ? m.opencode_auto_model({ model: named }) : m.opencode_auto_same_model() });
}

export function harnessDisplayName(h: Harness): string {
  if (!h.profile) return h.label?.name ?? h.name;
  return h.profile.name.toLowerCase().includes(h.name.toLowerCase()) ? h.profile.name : `${h.name} · ${h.profile.name}`;
}

export function keepsUnlistedModel(harness: Harness | undefined): boolean {
  if (!harness || harness.id === "opencode" || harness.catalogEmpty) return false;
  return Boolean(harness.catalogPending) || (harness.agentReady && harness.models.length === 0);
}

export function deriveComposerSelection(
  rawSelection: AgentSelection | null,
  activeHarness: Harness | undefined,
): AgentSelection | null {
  if (!rawSelection) return null;
  const readyHarness = activeHarness?.catalogPending || keepsUnlistedModel(activeHarness)
    ? undefined
    : activeHarness;
  return {
    ...rawSelection,
    serviceTier: reconcileServiceTier(readyHarness, rawSelection.model, rawSelection.serviceTier),
    reasoningLevel: reconcileReasoning(readyHarness, rawSelection.model, rawSelection.reasoningLevel),
  };
}
