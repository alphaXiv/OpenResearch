import type { HarnessModel, ModelVariant } from "@/api/api";

export const VARIANT_EFFORTS = ["none", "minimal", "low", "medium", "high", "xhigh", "max"] as const;

const VARIANT_FIELDS = ["effort", "speed", "fast", "thinking", "context"] as const satisfies (keyof ModelVariant)[];

export const CLAUDE_TIERS = ["mythos", "fable", "opus", "sonnet", "haiku"];

function compareVersions(a: number[], b: number[]) {
  for (let index = 0; index < Math.max(a.length, b.length); index++) {
    const difference = (a[index] ?? 0) - (b[index] ?? 0);
    if (difference) return difference;
  }
  return 0;
}

export interface ModelOffer<Tile> {
  tile: Tile;
  model: HarnessModel;
}

export interface ModelLine<Tile> {
  key: string;
  family: string;
  series: string;
  version: number[] | null;
  label: string;
  offers: ModelOffer<Tile>[];
  older: boolean;
}

export function groupModelLines<Tile>(offers: ModelOffer<Tile>[]): ModelLine<Tile>[] {
  const lines = new Map<string, ModelLine<Tile>>();
  const families = new Set<string>();
  const newest = new Map<string, number[]>();
  for (const offer of offers) {
    const { key, family, series, version, label } = offer.model.parsed;
    const line = lines.get(key) ?? { key, family, series, version, label, offers: [], older: false };
    line.offers.push(offer);
    lines.set(key, line);
    families.add(family);
    const best = newest.get(series);
    if (version && (!best || compareVersions(version, best) > 0)) newest.set(series, version);
  }
  const spelled = (label: string) => label.split(/[\s_-]+/).length;
  const familyOrder = [...families];
  return [...lines.values()]
    .map((line) => {
      const best = newest.get(line.series);
      const label = line.offers.map((offer) => offer.model.parsed.label).reduce((a, b) => (spelled(b) > spelled(a) ? b : a));
      return { ...line, label, older: Boolean(line.version && best && compareVersions(line.version, best) < 0) };
    })
    .sort((a, b) => familyOrder.indexOf(a.family) - familyOrder.indexOf(b.family) || compareVersions(b.version ?? [Infinity], a.version ?? [Infinity]));
}

export function defaultOffer<Tile>(offers: ModelOffer<Tile>[]): ModelOffer<Tile> | undefined {
  const rank = (offer: ModelOffer<Tile>) => offer.model.parsed.variantRank;
  return offers.reduce<ModelOffer<Tile> | undefined>((best, offer) => (!best || rank(offer) < rank(best) ? offer : best), undefined);
}

export function variantOffer<Tile>(offers: ModelOffer<Tile>[], from: ModelVariant, change: Partial<ModelVariant>): ModelOffer<Tile> | undefined {
  const want = { ...from, ...change };
  const fits = offers.filter((offer) => VARIANT_FIELDS.every((field) => !(field in change) || offer.model.parsed.variant[field] === want[field]));
  const kept = (offer: ModelOffer<Tile>) => VARIANT_FIELDS.filter((field) => offer.model.parsed.variant[field] === want[field]).length;
  return fits.reduce<ModelOffer<Tile> | undefined>((best, offer) => (!best || kept(offer) > kept(best) ? offer : best), undefined);
}

export function localDay(day: string) {
  const [year, month, date] = day.split("-").map(Number);
  return new Date(year, month - 1, date);
}

export function dayPassed(day: string, now = Date.now()) {
  const last = localDay(day);
  return now >= new Date(last.getFullYear(), last.getMonth(), last.getDate() + 1).getTime();
}

export const NEW_FOR = 7 * 24 * 60 * 60 * 1000;

export function newLines<Tile>(lines: ModelLine<Tile>[], releases: Readonly<Record<string, string>>, now: number) {
  return lines
    .flatMap((line) => {
      const released = releases[line.key.replace(/:free$/, "")];
      if (!released) return [];
      const at = localDay(released).getTime();
      return !line.older && at <= now && now - at < NEW_FOR ? [{ line, at }] : [];
    })
    .sort((a, b) => b.at - a.at)
    .map(({ line }) => line);
}
