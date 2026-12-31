import { useCallback } from "react";
import { useQuery } from "@tanstack/react-query";
import type { AgentIcon, AgentSelection, FoundProvider, Harness, LocalModelConnection, OpenCodeProvider } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { groupModelLines, type ModelOffer } from "@/utils/chat/modelLines";
import { harnessDisplayName, harnessKey, selectionHarness } from "@/utils/chat/modelSelection";
import { useWorkspace } from "@/hooks/useWorkspace";
import { BRAND_ICON, type Logo } from "@/components/settings/AgentIcon";
import { profileTile, providerRank, providerTile } from "@/utils/agentProviders";
import { sortHarnesses } from "@/utils/harnesses";
import { TileMark } from "@/components/settings/AgentTiles";
import { HarnessLogo, logoMark } from "@/components/settings/HarnessLogo";
import { EndpointMark, endpointServer } from "@/components/settings/LocalModelSetup";
import { foundProviderLook, hostLogo } from "@/components/settings/providerIdentity";
import { FREE, lineName, offerOn, SectionMark } from "./ModelList";

export interface PickerAgent {
  key: string;
  name: string;
  icon: AgentIcon;
  brand: Logo;
  harness: Harness;
  provider?: string;
}

const FREE_PROVIDER = "opencode";
const HOSTED_PREFIX = "openresearch-";

const modelProvider = (model: string) => {
  const provider = model.split("/")[0];
  return provider.startsWith(HOSTED_PREFIX) ? FREE_PROVIDER : provider;
};

interface AgentMark {
  icon: AgentIcon;
  brand: Logo;
}

export function harnessMark(h: Harness): AgentMark {
  if (h.profile) {
    const tile = profileTile(h.id);
    return { icon: h.profile.icon ?? BRAND_ICON, brand: logoMark(h.profile.logo) ?? ((size) => <TileMark tile={tile} size={size} />) };
  }
  return { icon: h.label?.icon ?? BRAND_ICON, brand: logoMark(h.label?.logo) ?? ((size) => <HarnessLogo harness={h.id} logo={h.logo} size={size} />) };
}

export function providerMark(provider: OpenCodeProvider): AgentMark {
  const { tile } = providerTile(provider);
  return { icon: provider.icon ?? BRAND_ICON, brand: logoMark(provider.logo) ?? ((size) => <TileMark tile={tile} size={size} />) };
}

export function endpointMark(connection: LocalModelConnection): AgentMark {
  const server = endpointServer(connection);
  const remote = server?.icon ? undefined : logoMark(hostLogo(connection.baseUrl));
  return { icon: connection.icon ?? BRAND_ICON, brand: logoMark(connection.logo) ?? remote ?? ((size) => <EndpointMark server={server} size={size} />) };
}

export const FREE_MODELS_MARK: AgentMark = { icon: BRAND_ICON, brand: (size) => <SectionMark id={FREE} size={size} /> };

export function foundProviderMark(provider: FoundProvider): AgentMark & { name: string } {
  const { tile } = providerTile({ id: provider.id, name: provider.id });
  const known = "letter" in tile.mark ? undefined : { name: tile.name, logo: (size: number) => <TileMark tile={tile} size={size} /> };
  return foundProviderLook(provider, known);
}

export function agentOff(h: Harness) {
  return h.id === "opencode" ? Boolean(h.offProviders?.includes(FREE_PROVIDER)) : Boolean(h.off);
}

export function listedSignedOut(h: Harness) {
  return h.id !== "opencode" && h.installed && !h.installBroken && h.authState === "needsLogin" && Boolean(h.profile || h.hasChats);
}

export function pickerAgents(harnesses: Harness[], providers: OpenCodeProvider[], endpoints: LocalModelConnection[], kept?: Picked | null): PickerAgent[] {
  const keptProvider = kept?.harness === "opencode" ? kept.model && modelProvider(kept.model) : undefined;
  const off = (h: Harness) => h.off && !(kept && h.id === kept.harness && (h.profile?.id ?? null) === (kept.profile ?? null));
  return sortHarnesses(harnesses).filter((h) => h.agentReady && (h.id === "opencode" || !off(h))).flatMap((h) => {
    if (h.id !== "opencode") return [{ key: harnessKey(h), name: h.profile?.name ?? harnessDisplayName(h), ...harnessMark(h), harness: h }];
    const used = new Set(h.models.map((model) => modelProvider(model.id)));
    const named = new Set([...providers.map((provider) => provider.id), ...endpoints.map((connection) => connection.id), FREE_PROVIDER]);
    const found = h.foundProviders ?? [...used].filter((provider) => !named.has(provider)).map((id): FoundProvider => ({ id, sources: ["catalog"], removable: false }));
    const turnedOff = new Set(h.offProviders ?? (h.off ? found.map((provider) => provider.id) : []));
    const shown = (provider: string) => used.has(provider) && (!turnedOff.has(provider) || provider === keptProvider);
    const records = [...providers].sort((a, b) => providerRank(a) - providerRank(b)).filter((provider) => shown(provider.id));
    const connections = endpoints.filter((connection) => shown(connection.id));
    return [
      ...records.map((provider) => ({ key: `opencode:${provider.id}`, name: provider.name, ...providerMark(provider), harness: h, provider: provider.id })),
      ...connections.map((connection) => ({ key: `opencode:${connection.id}`, name: connection.name, ...endpointMark(connection), harness: h, provider: connection.id })),
      ...(shown(FREE_PROVIDER) ? [{ key: `opencode:${FREE_PROVIDER}`, name: m.settings_free_models(), ...FREE_MODELS_MARK, harness: h, provider: FREE_PROVIDER }] : []),
      ...found.filter((provider) => shown(provider.id)).map((provider) => ({ key: `opencode:${provider.id}`, ...foundProviderMark(provider), harness: h, provider: provider.id })),
    ];
  });
}

export function agentFor(agents: PickerAgent[], h: Harness, model: string | null): PickerAgent | undefined {
  if (h.id !== "opencode") return agents.find((agent) => agent.key === harnessKey(h));
  const provider = model && modelProvider(model);
  return agents.find((agent) => agent.harness.id === "opencode" && agent.provider === provider);
}

export function agentOffers(agent: PickerAgent, kept?: string | null): ModelOffer<PickerAgent>[] {
  const h = agent.harness;
  const models = agent.provider ? h.models.filter((model) => modelProvider(model.id) === agent.provider) : h.models;
  return models.filter((model) => !model.parsed.superseded || model.id === kept).map((model) => ({ tile: agent, model }));
}

type PickerCatalog = {
  catalog: Harness[];
  providers: OpenCodeProvider[];
  endpoints: LocalModelConnection[];
  hiddenModels: readonly string[];
};

type Picked = Pick<AgentSelection, "harness" | "profile" | "model">;

export function pickerLines({ catalog, providers, endpoints, hiddenModels }: PickerCatalog, value: Picked | null | undefined, sessionHarness?: Harness) {
  const position = (h: Harness) => catalog.findIndex((other) => other.id === h.id);
  const offered = catalog
    .filter((h) => h.profile || h.agentReady || !catalog.some((other) => other.profile && other.id === h.id))
    .sort((a, b) => position(a) - position(b));
  const harnesses = sessionHarness ? [sessionHarness, ...offered.filter((h) => h.id !== sessionHarness.id)] : offered;

  const agents = pickerAgents(harnesses, providers, endpoints, value);
  const selectedHarness = selectionHarness(harnesses, value);
  const selectedModel = value?.model ?? null;
  const selectedAgent = selectedHarness ? agentFor(agents, selectedHarness, selectedModel) : undefined;
  const offers = agents.flatMap((agent) => agentOffers(agent, agent === selectedAgent ? selectedModel : null));

  const hidden = new Set(hiddenModels);
  const lines = groupModelLines(offers.filter((offer) => !hidden.has(offer.model.parsed.key) || (offer.tile === selectedAgent && offer.model.id === selectedModel)));
  const selectedLine = lines.find((line) => offerOn(line, selectedAgent, selectedModel));
  return { harnesses, agents, offers, selectedHarness, selectedModel, selectedAgent, lines, selectedLine };
}

const NONE: never[] = [];

const pickedNames = new WeakMap<Harness[], { catalog: PickerCatalog; listed: ReturnType<typeof pickerLines>; names: Map<string, string | null> }>();

const sameFields = (one: Record<string, unknown>, other: Record<string, unknown>) => Object.keys(one).every((field) => one[field] === other[field]);

function pickerModelName(catalog: PickerCatalog, value: Picked) {
  const known = pickedNames.get(catalog.catalog);
  const fresh = known && sameFields(catalog, known.catalog);
  const cached = fresh ? known : { catalog, listed: pickerLines(catalog, null), names: new Map<string, string | null>() };
  pickedNames.set(catalog.catalog, cached);
  const key = `${value.harness}\u0000${value.profile ?? ""}\u0000${value.model ?? ""}`;
  const kept = cached.names.get(key);
  if (kept !== undefined) return kept;

  const { listed } = cached;
  const h = selectionHarness(listed.harnesses, value);
  const agent = h && !h.off && agentFor(listed.agents, h, value.model);
  const line = (agent && listed.lines.find((line) => offerOn(line, agent, value.model))) || pickerLines(catalog, value).selectedLine;
  const name = line ? lineName(line) : null;
  cached.names.set(key, name);
  return name;
}

export function useModelName(): (value: Picked) => string | null {
  const { getHarnessesQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, getUiStateQuery } = useWorkspace().queries;
  const { data: catalog } = useQuery(getHarnessesQuery());
  const { data: providers = NONE } = useQuery(getOpenCodeProvidersQuery());
  const { data: endpoints = NONE } = useQuery(getLocalModelsQuery());
  const { data: uiState } = useQuery(getUiStateQuery());
  const hiddenModels = uiState?.hiddenModels ?? NONE;
  return useCallback(
    (value: Picked) => (catalog ? pickerModelName({ catalog, providers, endpoints, hiddenModels }, value) : null),
    [catalog, providers, endpoints, hiddenModels],
  );
}
