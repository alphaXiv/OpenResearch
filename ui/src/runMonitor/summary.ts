import { autoDir, fmtNumber, ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { fillSentence } from "./format";
import type { RunModel, Tone } from "./model";
import type { ChatWatch } from "./types";
import { remainingText } from "./words";

function wordsOf(title: string) {
  return [...title.matchAll(/(?:^|[\s_-])((?:[+-](?=\d|\.\d))?(?:[^\s_-]*?\d[eE][+-]?\d+[^\s_-]*|[^\s_-]+))/gu)].map((match) => {
    const text = match[1];
    const start = match.index + match[0].length - text.length;
    return { text, start, end: start + text.length };
  });
}

type Words = ReturnType<typeof wordsOf>;

function shared(titles: Words[]): { start: number; end: number } {
  const shortest = Math.min(...titles.map((words) => words.length));
  const agree = (pick: (words: Words) => string) => titles.every((words) => pick(words) === pick(titles[0]));
  let prefix = 0;
  while (prefix < shortest && agree((words) => words[prefix].text)) prefix += 1;
  let suffix = 0;
  while (prefix + suffix < shortest && agree((words) => words[words.length - 1 - suffix].text)) suffix += 1;
  return { start: prefix, end: suffix };
}

const DANGLING = /[\s,;:.、。，；：]+$/u;

export function shortLabels(titles: string[]): { labels: string[]; groups: (number | null)[]; context: { whole: string; short: string } | null } {
  const distinct = [...new Set(titles.map((title) => title.normalize("NFC")))];
  const words = distinct.map(wordsOf);
  const cut = (group: number[]) => shared(group.map((index) => words[index]));

  const family = distinct.map((_, index) => index);
  const root = (index: number): number => family[index] === index ? index : root(family[index]);
  for (let a = 0; a < distinct.length; a += 1) {
    for (let b = a + 1; b < distinct.length; b += 1) {
      const { start, end } = cut([a, b]);
      if (start + end > 0) family[root(b)] = root(a);
    }
  }

  const label = new Map<string, { text: string; group: number | null }>();
  let context: { whole: string; short: string } | null = null;
  for (const head of new Set(distinct.map((_, index) => root(index)))) {
    const group = distinct.flatMap((_, index) => root(index) === head ? [index] : []);
    const { start, end } = group.length > 1 ? cut(group) : { start: 0, end: 0 };
    for (const index of group) {
      const own = words[index];
      const text = group.length < distinct.length || start + end === 0 || start + end >= own.length ? distinct[index] : distinct[index].slice(own[start].start, own[own.length - 1 - end].end).replace(DANGLING, "");
      label.set(distinct[index], start + end === 0 ? { text: distinct[index], group: null } : { text: text || distinct[index], group: head });
    }
    if (group.length === distinct.length && start + end > 0) {
      const [title, own] = [distinct[group[0]], words[group[0]]];
      const before = title.slice(0, own[start]?.start ?? title.length).replace(/[\s_\-\p{Ps}\p{Pi}]+$/u, "");
      const after = title.slice(own[own.length - 1 - end]?.end ?? 0).replace(/^[\s_\-\p{Pe}\p{Pf},;:.、。，；：]+/u, "");
      const between = new Intl.ListFormat(getLocale(), { type: "unit", style: "short" }).format(group.map((index) => label.get(distinct[index])!.text));
      const clause = !after && DANGLING.test(before) ? before.replace(DANGLING, "") : null;
      context = { whole: [before, between, after].filter(Boolean).join(" "), short: clause ?? [before, "…", after].filter(Boolean).join(" ") };
    }
  }
  const of = (title: string) => label.get(title.normalize("NFC"));
  return { labels: titles.map((title) => of(title)?.text ?? title), groups: titles.map((title) => of(title)?.group ?? null), context };
}

export interface SummaryPart {
  tone: Tone;
  who?: string;
  text: string;
}

function urgency(model: RunModel): number {
  if (model.needsChoice) return 0;
  if (model.tone === "flag") return 1;
  if (model.tone === "revising") return 2;
  if (model.tone === "failed") return 3;
  if (model.tone === "lost") return 4;
  if (model.tone === "stopped" && model.run.outcome && model.run.outcome.by !== "user") return 5;
  return Infinity;
}

const PROGRESS: { tone: Tone; words: (count: string) => string }[] = [
  { tone: "starting", words: (count) => m.run_summary_starting({ count }) },
  { tone: "running", words: (count) => m.run_summary_running({ count }) },
  { tone: "done", words: (count) => m.run_summary_done({ count }) },
  { tone: "stopped", words: (count) => m.run_summary_stopped({ count }) },
];

function leader(models: RunModel[]): RunModel | null {
  const headed = models.filter((model) => model.headline?.known);
  const first = headed[0]?.headline;
  if (!first?.better || headed.some((model) => model.headline?.name !== first.name || model.headline.better !== first.better)) return null;
  const ranked = headed.filter((model) => model.headline?.number !== null);
  if (ranked.length < 2) return null;
  const score = (model: RunModel) => (model.headline?.number ?? 0) * (first.better === "lower" ? 1 : -1);
  const best = Math.min(...ranked.map(score));
  const leaders = ranked.filter((model) => score(model) === best);
  return leaders.length === 1 ? leaders[0] : null;
}

function watcherSummary(models: RunModel[], labels: string[], watch: ChatWatch | null | undefined, now: number): SummaryPart | null {
  const live = models.filter((model) => model.live).map((model) => model.run.id).sort();
  if (!watch?.summary || now - watch.at > 3 * 60_000 || live.length < 2 || [...watch.runIds].sort().join(" ") !== live.join(" ")) return null;
  const runOf = (key: string) => models.find((model) => model.run.id === watch.keys[key]);
  const { template } = watch.summary;
  const bold = /\*\*[^*]*?\{(r\d+)[:}]/u.exec(template)?.[1];
  const tone = (bold && runOf(bold)?.tone) || "running";
  const text = template.replace(/\{(r\d+)(?::([^{}]+))?\}/gu, (_token, key: string, rest?: string) => {
    const model = runOf(key);
    if (!model) return "—";
    if (rest === undefined) return autoDir(labels[models.indexOf(model)]);
    const summary = model.run.monitor;
    return summary ? fillSentence(`{${rest}}`, summary.bindings, summary.signals) : "—";
  });
  return { tone, text };
}

export function summarize(models: RunModel[], { labels, groups }: { labels: string[]; groups: (number | null)[] }, watch?: ChatWatch | null, now = Date.now(), rowsOpen = false): { parts: SummaryPart[]; firstDone: string | null } {
  const name = (model: RunModel) => autoDir(labels[models.indexOf(model)]);
  const urgent = models.reduce<RunModel | null>((most, model) => urgency(model) < (most ? urgency(most) : Infinity) ? model : most, null);
  const leaders = [...new Set(groups)].flatMap((group) => {
    const found = group === null ? null : leader(models.filter((_, index) => groups[index] === group));
    return found ? [{ found, group }] : [];
  });
  const leading = urgent || leaders.length !== 1 ? null : leaders[0];
  const why = urgent && (urgent.sentence.text || urgent.note);
  const countedSetup = models.find((model) => model.settingUp && model.sentence.stage?.count);
  const watched = urgent || countedSetup ? null : watcherSummary(models, labels, watch, now);
  const attention = !urgent ? null
    : rowsOpen && (urgent.notice || urgent.tone === "flag" && urgent.sentence.watcher)
      ? { tone: urgent.tone, who: m.run_status_for({ status: autoDir(urgent.status), name: name(urgent) }), text: "" }
    : why ? { tone: urgent.tone, who: m.run_summary_attention({ name: name(urgent), state: urgent.status }), text: why }
    : { tone: urgent.tone, who: m.run_summary_attention_ended({ name: name(urgent), ended: urgent.eta }), text: "" };
  const parts: SummaryPart[] | null = attention ? [attention]
    : countedSetup?.sentence.stage ? [{
      tone: countedSetup.tone,
      who: name(countedSetup),
      text: [countedSetup.sentence.stage.name, countedSetup.sentence.stage.count].join(" "),
    }]
    : watched ? [watched]
    : leading?.found.headline ? [{
      tone: leading.found.tone,
      text: (models.some((model) => model.live && groups[models.indexOf(model)] === leading.group) ? m.run_summary_leads : m.run_summary_leads_all_done)({
        name: name(leading.found),
        label: autoDir(leading.found.headline.label),
        value: `**${leading.found.headline.value}**`,
      }),
    }]
    : null;

  const live = models.filter((model) => model.live);
  const floor = live.some((model) => model.etaFloor);
  const timed = live.flatMap((model) => model.leftMs !== null ? [model.leftMs] : []);
  const soonest = floor && timed.length !== live.length ? undefined : timed.sort((a, b) => a - b)[0];
  const after = models.some((model) => !model.live);
  const finish = floor
    ? after ? m.run_summary_next_floor : m.run_summary_first_floor
    : after ? m.run_summary_next_done : m.run_summary_first_done;
  const firstDone = soonest === undefined ? null : finish({ duration: `**${remainingText(soonest)}**` });

  const summary = parts ?? PROGRESS.flatMap(({ tone, words }) => {
    const count = models.filter((model) => model.tone === tone).length;
    return count > 0 ? [{ tone, text: words(`**${ltr(fmtNumber(count))}**`) }] : [];
  });
  return { parts: summary, firstDone };
}
