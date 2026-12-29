import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { fillSentence } from "./format";
import type { Flag, Look, Signals } from "@/api/runMonitorTypes";

export function lookText(look: Look, signals: Signals): string {
  if (look.said === "interrupted" || look.said === "error") return m.run_watch_look_failed();
  return look.template && look.bindings ? fillSentence(look.template, look.bindings, signals) : look.text;
}

export const listed = (names: string[]) =>
  new Intl.ListFormat(getLocale(), { type: "conjunction" }).format(names.map(autoDir));

export function tickText(look: Look, signals: Signals, clock: string): string {
  const said = `${clock} · ${lookText(look, signals).replaceAll("**", "")}`;
  return look.with.length ? `${said}\n${m.run_watch_with({ names: listed(look.with) })}` : said;
}

export interface JournalRow {
  look: Look;
  since: Look | null;
  count: number;
}

const ownRow = (look: Look) => Boolean(look.withheld.length || look.notedUnder);

export function journalRows(looks: Look[]): JournalRow[] {
  const rows: JournalRow[] = [];
  for (const look of looks) {
    if ((look.said === "new" || look.said === "same") && look.template === null && !look.text && !ownRow(look)) continue;
    const last = rows.at(-1);
    const keeps = last && look.said !== "flag" && last.look.said !== "flag" && last.look.said !== "error" && last.look.said !== "interrupted"
      && !ownRow(look) && !ownRow(last.look) && look.template !== null && look.template === last.look.template;
    if (keeps) {
      last.since ??= last.look;
      last.count += 1;
      last.look = { ...look, said: last.look.said };
      continue;
    }
    rows.push({ look, since: null, count: 1 });
  }
  return rows.reverse();
}

export function flagLook(flag: Flag): Look {
  return { id: `flag:${flag.id}`, at: flag.at, kind: "change", whole: flag.whole, said: "flag", text: flag.detail, template: null, bindings: null, with: [], why: "", stage: null, withheld: [] };
}

export const flagRow = (flag: Flag) => flag.lookId ?? `flag:${flag.id}`;

export function flagOutcome(flag: Flag, agent: string | null): string | null {
  const { choice } = flag;
  if (!choice) return null;
  const name = autoDir(agent ?? m.chat_the_agent());
  const byYou = choice.by === "user";
  if (flag.state === "kept") return byYou ? m.run_watch_kept() : choice.unsettled ? m.run_watch_kept_unsettled({ agent: name }) : m.run_watch_kept_by({ agent: name });
  if (flag.state === "stopped") {
    if (byYou) return m.run_watch_stopped_you();
    if (choice.by === "agent") return m.run_watch_stopped_by({ agent: name });
    if (choice.by === "rule") return m.run_watch_stopped_by_rule({ name: autoDir(choice.rule ?? "?") });
    return m.run_watch_stopped();
  }
  if (choice.c === "ask") return byYou ? (agent === null ? m.run_watch_asked_unnamed() : m.run_watch_asked({ agent: name })) : m.run_watch_left_to_you({ agent: name });
  return null;
}
