import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, test } from "node:test";
import { fmtDuration, type EngineHost, type Run } from "../src/api.ts";
import { hostForRun, upsertEngineHost, worstPerAlias } from "../src/engineHosts.ts";
import { fmtClock } from "../src/i18n.ts";
import { m } from "../src/paraglide/messages.js";
import { applyMonitorEvent } from "../src/queries/Events.tsx";
import { fmtPercent, fmtSignal } from "../src/runMonitor/format.ts";
import { historySentence, runModel, sessionRunMark, type RunModel } from "../src/runMonitor/model.ts";
import { shortLabels, summarize } from "../src/runMonitor/summary.ts";
import type { ChatWatch, RunMonitor, RunMonitorEvent, RunMonitorSummary, SignalSpec, SignalValue } from "../src/runMonitor/types.ts";

const bare = (text: string) => text.replace(/[⁦-⁩]/g, "");
const json = <T>(url: URL): T => JSON.parse(readFileSync(url, "utf8"));
const fixture = (name: string): RunMonitor => json(new URL(`./fixtures/runMonitor/${name}.json`, import.meta.url));

describe("run monitor contract", () => {
  interface ContractState {
    run: Pick<Run, "status" | "createdAt" | "startedAt" | "updatedAt" | "endedAt" | "backend">;
    now: number;
    monitor: RunMonitor;
    summary: RunMonitorSummary;
    expect: {
      duration?: string;
      range?: [string, string];
      noEstimate?: "noProgress" | "noTotal" | "unknownLeft";
      measures?: Record<string, string>;
      declared?: { value: SignalValue; spec: SignalSpec; words: string }[];
      columns?: string[];
      headline?: string;
      delta?: string;
    };
  }

  /** What the server writes, pinned in `tests/contracts/` by its own test. */
  const contract = <T>(name: string): T => json(new URL(`../../tests/contracts/${name}.json`, import.meta.url));
  const { states } = contract<{ states: Record<string, ContractState> }>("run-monitor-api");
  const [reset, append] = contract<[RunMonitorEvent, RunMonitorEvent & { reset?: never }]>("run-monitor-events");
  const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

  /** One server state as a run every list carries, its summary on it. */
  const runOf = (name: string, state = states[name]): Run => {
    const { run, monitor, summary } = state;
    return { id: monitor.runId, experimentId: "exp", projectId: "p", contact: null, cancelling: false, lostReason: null, host: null, ...run, monitor: summary };
  };
  /** The line (no monitor) or the strip (`full`) of a server state, at the moment the server evaluated it. */
  const model = (name: string, full = true, monitor = states[name].monitor) => runModel({
    item: { sessionId: "s", run: runOf(name), experimentName: null, experimentSlug: "baseline" },
    monitor: full ? monitor : null, shown: true, agent: "Claude", now: states[name].now, nextRetryMs: null,
  });
  /** A server state's line or strip at `now`. */
  const at = (name: string, state: ContractState, full: boolean, now: number) => runModel({
    item: { sessionId: "s", run: runOf(name, state), experimentName: null, experimentSlug: "baseline" },
    monitor: full ? state.monitor : null, shown: true, agent: "Claude", now, nextRetryMs: null,
  });

  test("time left and its range read as `orx exp status` reads them, on the strip and the line", () => {
    const timing: Record<string, (inputs: { duration: string }) => string> = {
      ended: m.run_done_in, limit: m.run_eta_to_limit, stall: m.run_eta_silent_for, planned: ({ duration }) => m.run_eta_stage_left({ duration, stage: "train" }),
    };
    for (const [name, { expect, monitor }] of Object.entries(states)) {
      for (const full of [true, false]) {
        const view = model(name, full);
        if (expect.duration) {
          const message = timing[name] ?? (monitor.estimate?.floor ? m.run_eta_floor : m.run_eta_left);
          assert.equal(bare(view.eta || view.sentence.text), bare(message({ duration: expect.duration })), `${name} ${full}`);
        }
        if (expect.range) {
          const [lo, hi] = expect.range;
          assert.ok(bare(view.etaDetail).startsWith(bare(m.run_eta_range({ lo, hi }))), `${name} ${full}: ${view.etaDetail}`);
        }
      }
    }
  });

  test("with no total the stage reads as steps, from the full monitor and from the summary alone", () => {
    for (const full of [true, false]) {
      assert.equal(bare(model("open", full).sentence.text), `${m.status_running()} · ${capital(bare(m.run_progress_step({ done: "24" })))}`, `full: ${full}`);
      assert.equal(bare(model("running", full).sentence.text), `${m.status_running()} · ${capital(bare(m.run_progress_steps({ done: "200", of: "400" })))}`, `full: ${full}`);
    }
    assert.equal(bare(model("limit").sentence.text), `${m.status_running()} · ${capital(bare(m.run_progress_step({ done: "5" })))}`);
  });

  test("the caption says only what the sentence doesn't", () => {
    assert.equal(bare(model("running").progress), fmtPercent(0.5));
    const watched = { ...states.running.monitor, sentence: { template: "Loss **{loss}**, falling.", t: states.running.now } };
    assert.equal(bare(model("running", true, watched).progress), fmtPercent(0.5));
    assert.equal(bare(model("limit").progress), bare(m.run_progress_limit({ elapsed: "15m", limit: "1h 0m" })));
  });

  test("a run past its estimate with no progress since says how long it has been silent, never 0s left", () => {
    for (const full of [true, false]) {
      const view = model("stall", full);
      assert.equal(bare(view.eta), bare(m.run_eta_silent_for({ duration: states.stall.expect.duration ?? "" })), `full: ${full}`);
      assert.equal(view.leftMs, null, `full: ${full}: no countdown`);
    }
    const { monitor, now } = states.stall;
    const estimate = monitor.estimate;
    assert.ok(estimate);
    const going = model("stall", true, { ...monitor, estimate: { ...estimate, at: now - 1_000 } });
    assert.match(bare(going.eta), /left$/, "still within its estimate it counts down");
  });

  test("the bar's accessible text is one sentence, and elapsed time says it is elapsed", () => {
    for (const name of Object.keys(states)) {
      const { label } = model(name).bar;
      assert.ok(label.endsWith(".") && !/[.。]\s*[,.]/.test(label), `${name}: ${label}`);
    }
    assert.ok(bare(model("open").bar.label).includes(bare(m.run_elapsed({ duration: "20s" }))), model("open").bar.label);
  });

  test("a finished run says it finished", () => {
    for (const full of [true, false]) {
      const view = model("ended", full);
      assert.deepEqual(view.bar.segments, [{ weight: 1, fill: 1 }]);
      assert.equal(bare(view.sentence.text), bare(m.run_done_in({ duration: "10m" })), `full: ${full}`);
      assert.equal(view.eta, "", "said once");
    }
  });

  /** Why each state with no estimate has none, in the page's words for the reason `orx exp status` gives. */
  const reasons = { noProgress: m.run_eta_no_progress(), noTotal: m.run_eta_no_total(), unknownLeft: m.run_eta_unknown_left() };
  const noEstimate = Object.fromEntries(Object.entries(states).flatMap(([name, { expect, summary }]) =>
    expect.noEstimate && !summary.setup ? [[name, reasons[expect.noEstimate]]] : []
  ));

  test("every state with no estimate gives a reason both sides share", () => {
    assert.ok(noEstimate.open);
    assert.ok(Object.values(noEstimate).every(Boolean), JSON.stringify(noEstimate));
  });

  test("unknown whole-run progress reads the step, the time so far and why there is no estimate, on the strip and the line", () => {
    for (const [name, why] of Object.entries(noEstimate)) {
      for (const full of [true, false]) {
        const view = model(name, full);
        assert.equal(bare(view.etaDetail), view.settingUp || name === "open" ? "" : bare(why), `${name} ${full}`);
        assert.equal(bare(view.eta), bare(m.run_elapsed({ duration: bare(view.eta).split(" ")[0] })), `${name} ${full}: ${view.eta}`);
        assert.equal(view.bar.segments.length, 1, `${name} ${full}`);
        assert.ok(!bare(`${view.progress} ${view.eta}`).includes(fmtPercent(1)), `${name} ${full}: ${view.progress} ${view.eta}`);
      }
    }
    assert.equal(bare(model("full").sentence.text), `${m.status_running()} · ${capital(bare(m.run_progress_steps({ done: "4", of: "4" })))}`);
  });

  test("a run without stages or progress says it is running and shows its latest log line", () => {
    const { setup } = states.setup.summary;
    assert.equal(setup?.line, "Successfully downloaded shard_00001.parquet");
    for (const full of [true, false]) {
      const view = model("setup", full);
      assert.equal(bare(view.sentence.text), `${m.status_running()} · ${setup.line}`, `full: ${full}`);
      assert.equal(view.etaDetail, "", `full: ${full}: no fault to explain`);
      assert.match(bare(view.eta), /elapsed$/, `full: ${full}`);
      assert.deepEqual(view.bar.segments, [{ weight: 1, fill: null }], `full: ${full}`);
    }
  });

  test("a stage the run declared and has no step of yet keeps its own words over log chatter", () => {
    const { setup } = states.announced.summary;
    assert.equal(setup?.stage, "train");
    for (const full of [true, false]) {
      const view = model("announced", full);
      assert.equal(bare(view.sentence.text), `${m.run_stage_setup()} · ${bare(m.run_stage_started({ stage: "train" }))}`, `full: ${full}`);
      assert.equal(view.etaDetail, "", `full: ${full}`);
      assert.equal(view.eta, m.run_eta_none(), `full: ${full}: the time slot says there is no estimate`);
    }
    const printing = { ...setup, line: "Loading 9 shards" };
    const state = { ...states.announced, summary: { ...states.announced.summary, setup: printing } };
    assert.equal(bare(at("announced", state, false, state.now + 60 * 60_000).sentence.text), "Setup · train started");
  });

  test("elapsed time advances while the run has no recognised progress", () => {
    const state = states.setup;
    for (const full of [true, false]) {
      const view = at("setup", state, full, state.now + 16 * 60_000);
      assert.notEqual(view.eta, model("setup", full).eta, `full: ${full}`);
      assert.match(bare(view.eta), /elapsed$/, `full: ${full}`);
      assert.equal(view.etaDetail, "", `full: ${full}`);
    }
  });

  test("a detected counter times only its stage and promises no whole-run finish", () => {
    for (const full of [true, false]) {
      const view = model("detected", full);
      assert.equal(bare(view.eta), bare(m.run_eta_floor({ duration: states.detected.expect.duration ?? "" })));
      assert.equal(view.leftMs, states.detected.monitor.estimate?.midMs);
      assert.equal(view.etaFloor, true);
      assert.equal(view.etaDetail, m.run_eta_log_floor_detail());
      assert.equal(view.bar.whole, null);
    }
  });

  test("the line and the strip say the same whether the estimate waits on its pace or on progress never reported", () => {
    for (const [name, eta] of [["named", m.run_eta_estimating()], ["first", m.run_elapsed({ duration: "10s" })]]) {
      const [line, strip] = [model(name, false), model(name)];
      assert.equal(bare(line.eta), bare(eta), name);
      assert.deepEqual([line.eta, line.etaDetail], [strip.eta, strip.etaDetail], name);
    }
  });

  test("a run whose projection fails or whose signals can't be read is drawn as last seen, never counting down, wherever it is listed", () => {
    const { summary } = states.failing;
    assert.equal(summary.estimate, null);
    assert.notEqual(states.unreadable.summary.unavailable, summary.unavailable, "each cause in its own words");
    for (const name of ["failing", "unreadable"]) {
      const state = states[name];
      const { unavailable } = state.summary;
      assert.ok(unavailable);
      for (const later of [60_000, 600_000]) {
        for (const full of [true, false]) {
          const label = `${name} ${later} ${full}`;
          const view = at(name, state, full, state.now + later);
          assert.equal(view.eta, "", label);
          assert.ok(view.bar.frozen, label);
          assert.equal(view.stale?.state, "unavailable", label);
          assert.ok(view.stale.why.includes(unavailable), view.stale.why);
          assert.ok(!bare(view.bar.label).includes(bare(m.run_eta_left({ duration: "" })).trim()), view.bar.label);
        }
      }
    }
  });

  test("a failing line's clock stops where its data stopped", () => {
    for (const name of ["failing", "unreadable", "limit"]) {
      const state = name === "limit" ? { ...states.limit, summary: { ...states.limit.summary, unavailable: states.failing.summary.unavailable } } : states[name];
      for (const full of [true, false]) {
        assert.equal(JSON.stringify(at(name, state, full, state.now + 600_000)), JSON.stringify(at(name, state, full, state.now + 60_000)), `${name} ${full}`);
      }
    }
  });

  test("a run that ended while its projection fails is listed as ended, in the tone the server gives", () => {
    const state = states.failing_done;
    assert.equal(state.summary.tone, "done");
    for (const full of [true, false]) {
      const done = at("failing_done", state, full, state.now + 60_000);
      assert.equal(done.tone, "done", `full: ${full}`);
      assert.equal(bare(done.sentence.text), bare(m.run_done_in({ duration: "22s" })), `full: ${full}`);
    }
  });

  test("the server's events: a reset rereads, an append on the same basis extends each series once", () => {
    const { monitor } = states.running;
    assert.equal(applyMonitorEvent(monitor, { ...reset, generation: monitor.generation }), null);
    const next = applyMonitorEvent(monitor, append);
    assert.ok(next, "the append continues the monitor it was cut from");
    assert.equal(next.rev, append.rev);
    assert.equal(next.seriesRev, append.seriesRev);
    const steps = next.series.loss.map(([x]) => x);
    assert.equal(new Set(steps).size, steps.length, "each step once");
    assert.deepEqual(next.series.loss.slice(-2), append.append.loss);
    assert.equal(next.latest.loss, append.latest.loss);
    assert.equal(applyMonitorEvent(next, append), next, "a repeated event changes nothing");
  });

  test("a number no view gave digits reads by its size, as `orx exp status` reads it", () => {
    const { monitor, expect } = states.measures;
    for (const [name, words] of Object.entries(expect.measures ?? {})) {
      assert.equal(monitor.view.signals[name].digits, undefined, name);
      assert.equal(bare(fmtSignal(monitor.view.signals[name], monitor.latest[name])), words, name);
    }
    for (const { value, spec, words } of expect.declared ?? []) assert.equal(bare(fmtSignal(spec, value)), words, JSON.stringify(spec));
  });

  test("a table's columns come in the order the run printed them, and the headline is the run's own measure, never a row's column", () => {
    const { monitor, expect } = states.measures;
    const columns = expect.columns ?? [];
    const headline = expect.headline ?? "";
    const table = monitor.view.blocks.find((block) => "table" in block);
    assert.deepEqual(table && "columns" in table ? table.columns : undefined, columns);
    assert.deepEqual(monitor.view.headline, [headline]);
    assert.ok(!columns.includes(headline), headline);
    const first = monitor.view.blocks[0];
    assert.deepEqual("chart" in first ? first.chart : undefined, [headline], "the strip draws the headline's chart first");
    const statsBlock = monitor.view.blocks.find((block) => "stats" in block);
    const stats = statsBlock && "stats" in statsBlock ? statsBlock.stats : [];
    assert.ok(stats.every((name) => !columns.includes(name)), `a row's columns are no stats: ${stats}`);
    for (const full of [true, false]) assert.equal(model("measures", full).headline?.label, headline, `full: ${full}`);
  });

  test("declared stages keep their names next to capitalized counts", () => {
    for (const full of [true, false]) {
      assert.equal(bare(model("named", full).sentence.text), "train · Step **2,280** of **4,200**", `full: ${full}`);
      assert.equal(bare(model("measures", full).sentence.text), "round · Round **14** of **24**", `full: ${full}`);
    }
  });

  test("a run compared with its parent says by how much, as `orx exp status` says it", () => {
    const { expect } = states.compared;
    for (const full of [true, false]) {
      const { headline } = model("compared", full);
      assert.equal(headline?.label, "Loss", `full: ${full}`);
      assert.equal(headline.delta?.good, true, `full: ${full}`);
      assert.equal(bare(headline.delta.magnitude), expect.delta, `full: ${full}`);
    }
  });

  test("the floor expires below one second at the midpoint", () => {
    const state = states.detected;
    const { estimate } = state.monitor;
    assert.ok(estimate?.midMs);
    for (const full of [true, false]) {
      for (const [left, eta] of [[1000, m.run_eta_floor({ duration: "1s" })], [999, m.run_eta_none()]] as const) {
        const later = at("detected", state, full, estimate.at + estimate.midMs - left);
        assert.equal(bare(later.eta), bare(eta), `full: ${full}`);
        assert.equal(later.etaDetail, m.run_eta_log_floor_detail(), `full: ${full}`);
      }
    }
  });

  test("a timed floor that counts only the current stage names it, untimed stages in its detail, on one stage-local bar", () => {
    for (const full of [true, false]) {
      const view = model("planned", full);
      assert.ok(view.leftMs && view.leftMs > 0);
      assert.equal(bare(view.eta), bare(m.run_eta_stage_left({ duration: "5s", stage: "train" })));
      assert.ok(view.etaStage);
      assert.match(bare(view.etaDetail), /eval.*not timed/);
      assert.equal(view.bar.segments.length, 1);
      assert.equal(view.bar.whole, null);
    }
  });
});

describe("run model", () => {
  const running = fixture("running");
  const flagged = fixture("flagged");
  const now = running.asOf;
  const watcherSentence = running.sentence;
  const flaggedSentence = flagged.sentence;
  const firstFlag = flagged.flags[0];
  const runningEstimate = running.estimate;
  const runningProgress = running.progress;
  assert.ok(watcherSentence && flaggedSentence && runningEstimate && runningProgress);

  const run = (extra: Partial<Run> = {}): Run => ({
    id: "r1", experimentId: "e1", projectId: "p", status: "running", createdAt: now - 1_800_000, startedAt: now - 1_800_000, updatedAt: now,
    contact: null, cancelling: false, lostReason: null, host: null, backend: { kind: "modal_job", flavor: "A10G" }, ...extra,
  });
  const summary = (extra: Partial<RunMonitorSummary> = {}): RunMonitorSummary => ({
    tone: "running", whole: 0.248, headline: { name: "loss", label: "Loss", value: 2.31 }, sentence: { ...watcherSentence, t: now },
    bindings: { loss: 2.31 }, signals: running.view.signals, estimate: { loMs: 4_800_000, midMs: 5_400_000, hiMs: 6_000_000, at: now, pending: false, floor: false }, flag: null, rev: 1, generation: "g1", asOf: now, ...extra,
  }) as RunMonitorSummary;
  const model = (value: Run, { monitor = null, shown = true, at = now, retry = null }: { monitor?: RunMonitor | null; shown?: boolean; at?: number; retry?: number | null } = {}) => {
    const shaped = runModel({ item: { sessionId: "s", run: value, experimentName: "Rank 16", experimentSlug: "lr-3e-4" }, monitor, shown, agent: "Claude", now: at, nextRetryMs: retry });
    return { ...shaped, text: bare(shaped.sentence.text), eta: bare(shaped.eta), etaDetail: bare(shaped.etaDetail), progress: bare(shaped.progress), cost: bare(shaped.cost) };
  };

  test("against an older server a running run reads from its status alone", () => {
    const line = model(run(), { shown: false });
    assert.equal(line.tone, "running");
    assert.equal(line.text, bare(m.status_running()));
    assert.equal(line.eta, bare(m.run_elapsed({ duration: fmtDuration(1_800_000) })));
    assert.equal(line.lead, null);
    assert.ok(line.canStop && !line.canDismiss);
    assert.deepEqual(line.ticks, []);
    assert.equal(model(run({ status: "starting" }), { shown: false }).tone, "starting");
  });

  test("a watched run fills the watcher's words and counts down from the server's estimate", () => {
    const line = model(run({ monitor: summary() }), { monitor: { ...running, sentence: { ...watcherSentence, t: now + 600_000 } }, at: now + 600_000 });
    assert.equal(line.text, "train (2/2) · Step **1,240** of **5,000**. Loss **2.31**, falling steadily.");
    assert.equal(bare(line.sentence.watcher ?? ""), "Loss **2.31**, falling steadily.");
    assert.equal(line.eta, m.run_eta_left({ duration: fmtDuration(4_800_000) }));
    assert.equal(line.progress, "25%", "the count stays on the status line");
    assert.deepEqual(line.ticks.map((tick) => [tick.at, tick.flag]), [[0.16, false]]);
    assert.ok(line.headline?.inSentence);

    const fromSummary = model(run({ monitor: summary({ bindings: { loss: 2.2 } }) }));
    assert.equal(fromSummary.text, "Running. Loss **2.20**, falling steadily.");
    assert.equal(fromSummary.eta, m.run_eta_left({ duration: fmtDuration(5_400_000) }));
  });

  test("a run with no total and a time limit counts to the limit", () => {
    const open: RunMonitor = { ...running, phases: [{ ...running.phases[0], of: null }], estimate: null, limit: { endsAt: now + 3_600_000 }, rules: [{ name: "plateau", text: "", does: "stop" }] };
    const line = model(run({ monitor: summary({ estimate: null }) }), { monitor: open });
    assert.equal(line.eta, m.run_eta_to_limit({ duration: fmtDuration(3_600_000) }));
    assert.equal(line.etaDetail, m.run_eta_ends_by_rules({ clock: fmtClock(now + 3_600_000) }));
  });

  test("an estimate that needs more steps, or a stalled run, says so", () => {
    const pending = model(run(), { monitor: { ...running, estimate: { ...runningEstimate, pending: true } } });
    assert.equal(pending.eta, m.run_eta_estimating());
    const stalled = model(run(), { monitor: { ...running, progress: { ...runningProgress, stallMs: 180_000 } } });
    assert.equal(stalled.etaDetail, m.run_eta_stalled({ duration: fmtDuration(180_000) }));
  });

  test("a run that reports in chunks is almost done past its midpoint, and late only once it stalls or outlasts the high end", () => {
    const estimate = { ...runningEstimate, loMs: 1_000, midMs: 1_700, hiMs: 4_000, pending: false, floor: false, pastLimitMs: null };
    const at = (ago: number, stallMs = 0) => model(run(), { monitor: { ...running, estimate: { ...estimate, at: now - ago }, progress: { ...runningProgress, stallMs } } });
    const between = at(2_000);
    assert.equal(between.eta, m.run_eta_almost_done());
    assert.equal(between.etaDetail, "");
    assert.equal(between.leftMs, null);
    const stalled = at(2_000, 30_000);
    assert.equal(stalled.eta, m.run_eta_silent_for({ duration: fmtDuration(2_000) }));
    const overdue = at(5_000);
    assert.equal(overdue.eta, m.run_eta_silent_for({ duration: fmtDuration(5_000) }));
    assert.equal(overdue.etaDetail, m.run_eta_was_due({ clock: fmtClock(now - 5_000 + 1_700) }));
  });

  test("a flag waiting on the user opens the choice while one the agent handles keeps its state", () => {
    const waiting = model(run({ monitor: summary({ tone: "flag", sentence: flaggedSentence, bindings: { loss: "NaN" }, flag: { id: "f1", state: "waiting" } }) }), { monitor: flagged });
    assert.equal(waiting.tone, "flag");
    assert.equal(waiting.text, "Loss is **NaN**.");
    assert.ok(waiting.needsChoice);
    assert.deepEqual(waiting.ticks.map((tick) => tick.flag), [false, true]);
    const looking = model(run({ monitor: summary({ tone: "flag", flag: { id: "f1", state: "agent_looking" } }) }));
    assert.equal(looking.flag?.state, "agent_looking");
    assert.ok(!looking.needsChoice);
  });

  test("an open flag reads the report that raised it while an ordinary sentence still refills", () => {
    const template = "Train rising to **{loss}**.";
    const saved = { ...firstFlag, template, detail: template, text: "Train rising to **6.04**.", bindings: { loss: 6.04 } };
    const flag = { id: saved.id, state: "waiting" as const, template, text: saved.text, bindings: saved.bindings };
    const sentence = { template: "Train is **{loss}** now.", t: now };
    const read = (loss: number, status: Run["status"], withFlag: boolean, full: boolean) => {
      const data = { ...flagged, latest: { loss }, sentence, flags: withFlag ? [saved] : [], flagId: withFlag ? saved.id : null };
      const runSummary = summary({ rev: flagged.rev, bindings: { loss }, sentence, flag: withFlag ? flag : null });
      return model(run({ status, monitor: runSummary }), { monitor: full ? data : null });
    };
    for (const full of [false, true]) {
      for (const status of ["running", "done"] as const) {
        const first = read(6.04, status, true, full);
        const after = read(5.438, status, true, full);
        assert.equal(after.text, "Train rising to **6.04**.");
        assert.equal(after.text, first.text);
        if (full) assert.equal(bare(after.flagDetail ?? ""), after.text);
      }
      assert.match(read(5.438, "running", false, full).text, /Train is \*\*5\.44\*\* now\./);
    }
  });

  test("an ended run leads with how it ended and offers Dismiss", () => {
    const ended = (extra: Partial<Run>, monitorTone: RunMonitorSummary["tone"]) => model(run({ status: "cancelled", endedAt: now, ...extra, monitor: summary({ tone: monitorTone, sentence: null, estimate: null }) }), { monitor: { ...running, revising: monitorTone === "revising" } });
    const rule = { name: "nan-loss", text: "Loss is NaN.", does: "stop" as const };
    const auto = ended({ outcome: { by: "rule", rule, at: now } }, "stopped");
    assert.equal(auto.lead, m.status_auto_stopped());
    assert.equal(bare(auto.note ?? ""), m.run_rule_detail({ text: rule.text, name: rule.name }));
    assert.equal(auto.eta, m.run_eta_stopped_at({ duration: fmtDuration(1_800_000) }));
    assert.ok(auto.canDismiss && !auto.canStop);

    const byAgent = ended({ outcome: { by: "agent", at: now, reason: "Loss went NaN at step 410." } }, "stopped");
    assert.equal(byAgent.lead, m.status_auto_stopped());
    assert.equal(bare(byAgent.note ?? ""), m.run_stop_reason({ agent: "Claude", reason: "Loss went NaN at step 410." }));
    assert.equal(ended({ outcome: { by: "agent", at: now, reason: null } }, "stopped").note, m.run_rule_reason_in_chat());

    const byYou = ended({ outcome: { by: "user", at: now } }, "stopped");
    assert.equal(byYou.lead, m.run_lead_stopped());
    assert.equal(byYou.text, bare(m.run_auto_by_you({ progress: bare(m.run_progress_steps({ done: "1,240", of: "5,000" })) })));

    const revising = ended({ outcome: { by: "agent", at: now } }, "revising");
    assert.equal(revising.lead, m.status_revising());
    assert.equal(revising.note, m.run_flag_revising({ agent: "⁨Claude⁩" }));
    assert.ok(!revising.canStop && !revising.canDismiss);

    const done = model(run({ status: "done", endedAt: now }));
    assert.equal(done.lead, null);
    assert.equal(done.text, m.run_done_in({ duration: fmtDuration(1_800_000) }));
    assert.equal(done.eta, "");
    assert.deepEqual(done.bar.segments, [{ weight: 1, fill: 1 }]);

    const failed = model(run({ status: "failed", endedAt: now }));
    assert.equal(failed.lead, m.status_failed());
    assert.equal(failed.eta, m.run_failed_after({ duration: fmtDuration(1_800_000) }));
    assert.equal(model(run({ status: "done" }), { shown: false }).canDismiss, false);
  });

  test("a reporting error takes the lost tone, like lost contact", () => {
    const failing = model(run({ backend: { kind: "ssh_job", monitoringError: "The run's log directory cannot be read." } }), { monitor: running });
    assert.equal(failing.tone, "lost");
    assert.equal(failing.eta, "");
  });

  test("lost contact speaks in the contact notice's words and freezes the bar", () => {
    const since = now - 60_000;
    const away = model(run({ host: "lab-a40", contact: { type: "unreachable", since, cause: "timed out" } }), { monitor: { ...running, cost: { soFar: 1.06, projected: 4, spend: null, budget: null } }, retry: now + 180_000 });
    assert.equal(away.tone, "lost");
    assert.ok(away.text.startsWith(bare(m.run_notice_unreachable({ host: "lab-a40", time: `**${fmtClock(since)}**` }))), away.text);
    assert.ok(away.text.includes(bare(m.run_progress_last_seen({ progress: bare(m.run_progress_steps({ done: "1,240", of: "5,000" })) }))));
    assert.ok(away.text.includes(m.run_notice_retry_at({ time: fmtClock(now + 180_000) })));
    assert.equal(away.eta, "");
    assert.ok(away.bar.frozen);
    assert.equal(away.cost, m.run_cost_last_seen({ cost: "$1.06" }));

    const auth = model(run({ host: "lab-a40", backend: { kind: "slurm_job" }, contact: { type: "needs_auth", since, cause: "key" } }));
    assert.ok(auth.text.includes("**"), "the host is the bold figure");

    assert.equal(model(run({ cancelling: true })).text, m.status_cancelling());
    assert.equal(model(run({ status: "cancelled", contact: { type: "stopping", since, count: 2 } })).canDismiss, false);
  });

  test("a chat's sidebar row warns while a flag is unsettled, else shows the flask while a run runs", () => {
    const row = (sessionId: string, value: Run) => ({ sessionId, run: value, experimentName: null });
    const flag = (state: "agent_looking" | "waiting") => run({ monitor: summary({ flag: { id: "f", state } }) });
    assert.equal(sessionRunMark([row("a", run())], "a"), "running");
    assert.equal(sessionRunMark([row("a", run({ status: "done" }))], "a"), null);
    assert.equal(sessionRunMark([row("a", run()), row("a", flag("agent_looking"))], "a"), "flagged");
    assert.equal(sessionRunMark([row("a", flag("waiting"))], "a"), "waiting");
    assert.equal(sessionRunMark([row("b", flag("waiting"))], "a"), null);
  });

  test("a summary newer than the monitor speaks alone, never beside the older revision's numbers", () => {
    const ahead = summary({
      rev: running.rev + 1, whole: 0.3, sentence: { template: "Loss **{loss}**, still falling.", t: now }, bindings: { loss: 1 },
      headline: { name: "loss", label: "Loss", value: 1 }, estimate: { loMs: 60_000, midMs: 120_000, hiMs: 180_000, at: now, pending: false, floor: false },
    });
    const line = model(run({ monitor: ahead }), { monitor: running });
    assert.equal(line.text, "Running. Loss **1.00**, still falling.");
    assert.equal(bare(line.headline?.value ?? ""), "1.00");
    assert.equal(line.eta, m.run_eta_left({ duration: fmtDuration(120_000) }));
    assert.equal(line.progress, "", "progress waits for the monitor of this revision");
    assert.deepEqual([line.bar.whole, line.ticks.length, line.cost], [0.3, 0, ""]);

    const rebuilt = model(run({ monitor: summary({ rev: running.rev + 1, generation: "g2", asOf: running.asOf, bindings: { loss: 1.5 }, headline: { name: "loss", label: "Loss", value: 1.5 } }) }), { monitor: running });
    assert.equal(rebuilt.text, "Running. Loss **1.50**, falling steadily.", "another generation is never mixed in either");
    assert.equal(bare(rebuilt.headline?.value ?? ""), "1.50");
    assert.equal(rebuilt.progress, "");
  });

  test("a monitor newer than the summary states every fact, the flag and the tone included", () => {
    const kept: RunMonitor = { ...flagged, flagId: null, flags: [{ ...firstFlag, state: "kept" }] };
    const older = summary({ rev: kept.rev - 1, tone: "flag", sentence: flaggedSentence, bindings: { loss: "NaN" }, flag: { id: "f1", state: "waiting" } });
    const line = model(run({ monitor: older }), { monitor: kept });
    assert.equal(line.needsChoice, false, "the kept flag needs no choice");
    assert.equal(line.flag, null);
    assert.equal(line.tone, "running");

    const waiting = model(run({ monitor: older }), { monitor: { ...flagged, rev: kept.rev } });
    assert.ok(waiting.needsChoice && waiting.tone === "flag");
    assert.equal(waiting.flag?.record?.evidence?.byteFrom, firstFlag.evidence?.byteFrom);

    const otherFlag = model(run({ monitor: summary({ rev: kept.rev + 1, tone: "flag", flag: { id: "f2", state: "waiting" } }) }), { monitor: flagged });
    assert.equal(otherFlag.flag?.id, "f2");
    assert.equal(otherFlag.flag.record, null, "evidence shows only for the newest source's flag");
  });

  test("a view that is stale, rebuilding or unavailable reads like lost contact, each in its own words", () => {
    const reason = "The cluster hasn't answered.";
    const cost = { soFar: 1.06, projected: 4, spend: null, budget: null };
    const words = new Set<string>();
    for (const state of ["stale", "rebuilding", "unavailable"] as const) {
      const old = { ...running, cost, availability: { state, reason } };
      const first = model(run(), { monitor: old, at: now + 60_000 });
      assert.equal(first.eta, "", `${state} says no time left`);
      assert.equal(first.etaDetail, "", `${state} says no finish time`);
      assert.equal(first.etaStrong, false);
      assert.equal(first.progress, bare(m.run_progress_last_seen({ progress: bare(m.run_progress_steps({ done: "1,240", of: "5,000" })) })));
      assert.equal(first.cost, m.run_cost_last_seen({ cost: "$1.06" }));
      assert.ok(first.bar.frozen, state);
      assert.equal(bare(first.stale?.age ?? ""), m.status_last_seen({ time: fmtClock(running.asOf) }));
      assert.ok(bare(first.stale?.why ?? "").endsWith(reason), state);
      words.add(first.stale?.why ?? "");
    }
    assert.equal(words.size, 3, "each state has its own words");
    assert.equal(model(run(), { monitor: running }).stale, null);
    const failed = runModel({ item: { sessionId: "s", run: run(), experimentName: null }, monitor: running, monitorFailed: true, shown: true, agent: "Claude", now: now + 60_000, nextRetryMs: null });
    assert.ok(failed.bar.frozen && failed.stale && failed.eta === "", "a failed refresh is old data too");
    assert.ok(!words.has(failed.stale.why));
  });

  test("finalizing an ended run is quiet during grace and never says when it was last seen", () => {
    const ended = run({ status: "done", endedAt: now });
    const pending = { state: "stale" as const, reason: null };
    const delayed = { ...pending, reason: "The final log is still being read." };
    const read = (availability: RunMonitorSummary["availability"] & {}, full: boolean) => model({ ...ended, monitor: summary({ availability }) }, {
      monitor: full ? { ...running, availability } : null,
    });
    for (const full of [true, false]) {
      assert.equal(read(pending, full).stale, null);
      const slow = read(delayed, full);
      assert.equal(bare(slow.stale?.why ?? ""), delayed.reason);
      assert.equal(slow.stale?.age, null);
      assert.match(slow.text, /^Done in /);
    }
  });

  test("a run with no total and no limit shows elapsed time, says why there is no estimate and fills nothing", () => {
    const open: RunMonitor = { ...running, phases: [{ ...running.phases[0], of: null }], estimate: null, limit: null, progress: { ...runningProgress, whole: null, segments: [{ weight: 1, fill: null }] } };
    const line = model(run(), { monitor: open, at: now });
    assert.equal(line.eta, bare(m.run_elapsed({ duration: fmtDuration(1_800_000) })));
    assert.equal(line.etaDetail, "");
    assert.deepEqual(line.bar.segments, [{ weight: 1, fill: null }]);
  });

  test("a line without its monitor counts down to the time limit the summary carries", () => {
    const line = model(run({ monitor: summary({ estimate: null, limitEndsAt: now + 3 * 3_600_000 }) }));
    assert.equal(line.eta, m.run_eta_to_limit({ duration: fmtDuration(3 * 3_600_000) }));
  });

  test("a run whose stop couldn't be confirmed can't be dismissed until it is cleaned up", () => {
    const unconfirmed = model(run({ status: "cancelled", endedAt: now, cancelUnconfirmed: [] }));
    assert.equal(unconfirmed.canDismiss, false);
    assert.equal(model(run({ status: "cancelled", endedAt: now })).canDismiss, true);
  });

  test("a run that hasn't started says why it waits, in its backend's words, until contact is lost or a stop is sent", () => {
    const starting: RunMonitor = { ...running, progress: null, estimate: null };
    const cases: [Run["status"], Record<string, unknown>, string, RunMonitor | null][] = [
      ["starting", { kind: "slurm_job" }, "Resources", starting],
      ["starting", { kind: "k8s_job" }, "0/4 nodes are available: 4 Insufficient nvidia.com/gpu.", null],
      ["submitting", { kind: "openresearch_job" }, "Provisioning box", null],
      ["submitting", { kind: "modal_job", flavor: "A10G" }, "Waiting for a GPU", null],
    ];
    for (const [status, backend, reason, monitor] of cases) {
      const value = run({ status, backend, host: "lab-a40", startedAt: null, waitingReason: reason });
      const line = model(value, { monitor });
      assert.ok(line.pre);
      assert.equal(line.text, `${status === "starting" ? m.status_starting() : m.status_submitting()} · ${reason}`);
      assert.ok(line.canStop, "Stop is offered while it waits");

      const lost = model({ ...value, contact: { type: "unreachable", since: now - 60_000, cause: "timed out" } }, { monitor });
      assert.ok(!lost.text.includes(reason), lost.text);
      const stopping = model({ ...value, cancelling: true }, { monitor });
      assert.ok(!stopping.text.includes(reason), stopping.text);
      assert.equal(stopping.canStop, false, "the pending cancel is said in Stop's place");
    }
    assert.equal(model(run({ status: "starting", startedAt: null })).text, m.status_starting());
    const startingRun = run({ status: "starting", startedAt: null, host: "lab-a40" });
    const waiting = model(startingRun, { monitor: starting });
    assert.equal(waiting.text, m.status_starting());
    assert.equal(waiting.eta, m.run_eta_none());
    assert.equal(waiting.progress, m.run_not_started());
  });

  test("a kept flag retains its record and falls through to the pace note", () => {
    const sentence = { template: "Test accuracy **{loss}**, far below the parent.", t: now - 60_000 };
    const kept: RunMonitor = { ...running, sentence, pace: { than: "parent", times: 2.5 }, flags: [{ id: "f1", at: now - 60_000, whole: 0.2, template: sentence.template, detail: sentence.template, evidence: null,
      state: "kept", source: "look", lookId: "4", choice: { by: "user", c: "keep", at: now - 30_000 } }] };
    const line = model(run({ monitor: summary({ sentence }) }), { monitor: kept });
    assert.equal(line.name, "Rank 16");
    assert.equal(line.note, m.run_pace_slower_parent({ times: "⁦2.5⁩" }));
    assert.equal(kept.flags[0].state, "kept");
    const rewritten = { ...kept, sentence: { template: "Loss **{loss}**, falling.", t: now } };
    assert.equal(model(run({ monitor: summary({ sentence: rewritten.sentence }) }), { monitor: rewritten }).note, line.note);
  });

  test("a plan the run reports only as rows says the plan and the run disagree, live and once ended", () => {
    const disagrees = { stage: "bench", of: 16, unit: "cases", table: "cases", rows: 20 };
    const said = m.run_plan_disagrees({ of: "16", unit: "cases", stage: "bench", rows: "20" });
    assert.equal(bare(model(run(), { monitor: { ...running, disagrees } }).note ?? ""), said);
    assert.equal(bare(model(run({ status: "done", endedAt: now }), { monitor: { ...running, disagrees } }).note ?? ""), said);
    assert.equal(model(run(), { monitor: running }).note, null);
  });

  test("watcher words expire after three minutes while completion always names its duration", () => {
    const fresh = { ...running, sentence: { template: "Loss **{loss}**, falling steadily.", t: now } };
    assert.equal(model(run(), { monitor: fresh, at: now + 180_000 }).sentence.at, now);
    const expired = model(run(), { monitor: fresh, at: now + 180_001 });
    assert.equal(expired.sentence.at, null);
    assert.ok(expired.text.includes("1,240"));
    assert.ok(model(run({ status: "done", endedAt: now }), { monitor: fresh }).text.startsWith("Done in"));
  });

  test("an unresolved flag keeps its warning when the run ends, even after ordinary watcher text expires", () => {
    const ended = model(run({ status: "done", endedAt: now }), { monitor: flagged, at: now + 180_001 });
    assert.equal(ended.tone, "flag");
    assert.equal(bare(ended.text), "Loss is **NaN**.");
    assert.equal(bare(ended.sentence.watcher ?? ""), bare(ended.text));
    assert.equal(ended.eta, m.run_done_in({ duration: fmtDuration(1_800_000) }));
  });

  test("a live run's subsecond estimate never reads zero seconds left", () => {
    const estimate = { ...runningEstimate, loMs: 500, midMs: 500, hiMs: 500, at: now, pending: false, floor: false };
    const line = model(run(), { monitor: { ...running, estimate } });
    assert.equal(line.eta, bare(m.run_eta_left({ duration: fmtDuration(1000) })));
    assert.equal(line.leftMs, 500);
  });

  test("a run still exiting after its last reported step reads Finishing", () => {
    const estimate = { ...runningEstimate, loMs: 0, midMs: 0, hiMs: 0, at: now, pending: false, floor: false };
    const stage = { ...running.phases[0], name: "", done: 5000, of: 5000 };
    const stageOrder = { ...running.stageOrder, count: null };
    const monitor: RunMonitor = { ...running, estimate, stageOrder, phases: [stage], progress: { ...runningProgress, done: 5000 } };
    const row = run({ monitor: summary({ estimate, stageOrder, stage }) });
    for (const full of [null, monitor]) {
      const line = model(row, { monitor: full });
      assert.match(line.text, /^Finishing · Step \*\*5,000\*\* of \*\*5,000\*\*/);
      assert.match(line.eta, /elapsed$/);
      assert.ok(line.canStop && !line.canDismiss);
    }
    const moreStages = { ...monitor, stageOrder: { ...stageOrder, count: 2 } };
    assert.equal(model(run(), { monitor: moreStages }).status, m.status_running());
  });

  const namedPhase = (name: string) => ({ name, of: null, unit: null, priorMs: null, startedAt: null, endedAt: null });

  test("setup keeps the declared stage name and reads as starting as the estimate passes", () => {
    const data: RunMonitor = { ...running, setup: { line: null, stage: null, startsAt: now + 500 }, sentence: null, progress: null,
      stageOrder: { index: 0, count: 2, first: 1 }, phases: [namedPhase("preTrain")] };
    const before = model(run(), { monitor: data });
    assert.match(before.text, /preTrain started/);
    assert.equal(before.eta, "Run starts in about 1s");
    assert.equal(model(run(), { monitor: data, at: now + 500 }).eta, "Run is starting");
  });

  test("setup keeps the declared stage ahead of log chatter and rejects structured fallbacks", () => {
    for (const line of ['"window_pattern": "L"', 'batch_size=16', '{"model": "tiny"}', 'Downloading weights']) {
      const setup = { line, stage: null, startsAt: null };
      const data: RunMonitor = { ...running, setup, sentence: null, progress: null, stageOrder: { index: 0, count: 2, first: 1 }, phases: [namedPhase("install")] };
      assert.match(model(run(), { monitor: data }).text, /install started/);
      const counted: RunMonitor = { ...data, progress: { ...runningProgress, phase: 0, done: 1 }, phases: [{ ...data.phases[0], of: 3, unit: "packages" }] };
      const words = model(run(), { monitor: counted }).text;
      assert.match(words, /install .*1.*of.*3.*packages/);
      assert.ok(!words.includes(line));
      const unnamed: RunMonitor = { ...data, phases: [], stageOrder: { index: null, count: null, first: null } };
      assert.equal(model(run(), { monitor: unnamed }).text.includes(line), line === "Downloading weights");
      const short = summary({ setup, sentence: null, stage: { name: "install", of: null, done: null, unit: null }, stageOrder: data.stageOrder });
      assert.match(model(run({ monitor: short })).text, /install started/);
    }
  });

  test("a failed run says why in the words the CLI and the agent's notice use, never a blank", () => {
    const failedSummary = summary({ tone: "failed", sentence: null, stage: { name: "label", done: 2543, of: 5086, unit: "clips" } });
    const ended = { status: "failed" as const, endedAt: now, monitor: failedSummary };
    const logged = model(run({ ...ended, exitCode: 1, monitor: { ...failedSummary, logError: "ImportError: cannot import name 'Parakeet'" } }));
    assert.equal(logged.text, "ImportError: cannot import name 'Parakeet'");
    assert.equal(logged.note, null, "the reason is said once");
    assert.equal(logged.eta, m.run_failed_after({ duration: fmtDuration(1_800_000) }));

    const said = model(run({ ...ended, exitCode: 1, resultMarkdown: "Killed by   signal 9." }));
    assert.equal(said.text, "Killed by signal 9.");

    const quiet = model(run({ ...ended, exitCode: 1 }));
    assert.equal(quiet.text, bare(`${m.run_failed_exit_code({ code: "1" })} ${m.run_auto_at({ progress: "**2,543** of **5,086** clips" })}`));
    assert.equal(model(run({ status: "failed", endedAt: now, startedAt: null })).text, m.run_failed_no_reason());

    for (const failed of [run({ ...ended, exitCode: 1 }), run({ ...ended, exitCode: 1, monitor: { ...failedSummary, logError: "ValueError: bad shape" } })]) {
      assert.equal(bare(historySentence(failed, now)), model(failed).text.replaceAll("**", ""), "history says what the line says");
    }
  });

  test("a run that never started runs no clock: no time since it was created, and no stage it failed in", () => {
    const reason = "There was no L40S free to rent. Try another GPU, or launch again.";
    const empty = summary({ tone: "failed", sentence: null, whole: null, headline: null, bindings: {}, stageOrder: { index: null, count: 4, first: null } });
    const failed = { status: "failed" as const, startedAt: null, createdAt: now - 13_000, endedAt: now, resultMarkdown: reason, monitor: empty };
    const never = model(run(failed));
    assert.ok(never.neverStarted);
    assert.equal(never.text, reason);
    assert.equal(never.eta, m.run_not_started());
    assert.ok(!model(run({ ...failed, resultMarkdown: null })).neverStarted, "no recorded failure reason");
    assert.ok(!model(run({ ...failed, monitor: { ...empty, logError: "Worker exited" } })).neverStarted, "the log recorded an error");
    assert.ok(!model(run({ ...failed, monitor: { ...empty, bindings: { loss: 0 } } })).neverStarted, "the run reported a metric");
    assert.ok(!model(run({ status: "failed", startedAt: null, endedAt: now, exitCode: 1 })).neverStarted, "a run that exited ran, whether or not it reported a start");
    assert.ok(!model(run({ status: "starting", startedAt: null })).neverStarted);
  });
});

describe("run summary", () => {
  const sweep = ["Depth 4 at 2e15 FLOPs", "Depth 6 at 2e15 FLOPs", "Depth 8 at 2e15 FLOPs"];

  const labelCases: [string[], string[], string | null][] = [
    [sweep, ["4", "6", "8"], "Depth … at 2e15 FLOPs"],
    [[...sweep, "Tokenizer check"], ["4", "6", "8", "Tokenizer check"], null],
    [["LR 3e-4, warmup 200 steps", "LR 1e-3, warmup 200 steps"], ["3e-4", "1e-3"], "LR … warmup 200 steps"],
    [["nanochat d20 lr 3e-4", "nanochat d20 lr 1e-3"], ["3e-4", "1e-3"], "nanochat d20 lr …"],
    [["Ablation: no dropout", "Ablation: no weight decay"], ["dropout", "weight decay"], "Ablation: no …"],
    [["Baseline (depth 4)", "Baseline (depth 12)"], ["4)", "12)"], "Baseline (depth …"],
    [["Dropout 10% at 2e15 FLOPs", "Dropout 20% at 2e15 FLOPs"], ["10%", "20%"], "Dropout … at 2e15 FLOPs"],
    [["Глубина 4 при 2e15 FLOPs", "Глубина 6 при 2e15 FLOPs"], ["4", "6"], "Глубина … при 2e15 FLOPs"],
    [["العمق 4 عند 2e15", "العمق 6 عند 2e15"], ["4", "6"], "العمق … عند 2e15"],
    [["深さ4で学習", "深さ6で学習"], ["深さ4で学習", "深さ6で学習"], null],
    [["深さ 4 で学習", "深さ 6 で学習"], ["4", "6"], "深さ … で学習"],
    [["Depth 4", "Depth 6"], ["4", "6"], "Depth …"],
    [["Baseline", "Baseline with dropout"], ["Baseline", "with dropout"], "Baseline …"],
    [["Depth 4 at 2e15 FLOPs", "Depth 4 at 2e15 FLOPs"], ["Depth 4 at 2e15 FLOPs", "Depth 4 at 2e15 FLOPs"], null],
    [[...sweep, sweep[0]], ["4", "6", "8", "4"], "Depth … at 2e15 FLOPs"],
    [["Depth 4 at 2e15 FLOPs", "Depth 6 at 2e15 FLOPs", "LR 3e-4 on SQuAD", "LR 1e-3 on SQuAD"], ["4", "6", "3e-4", "1e-3"], null],
    [["depth-4", "depth-6"], ["4", "6"], "depth …"],
    [["short-pipeline-sft-lr-x1", "short-pipeline-sft-lr-x2"], ["x1", "x2"], "short-pipeline-sft-lr …"],
    [["lr-3e-4", "lr-1e-3"], ["3e-4", "1e-3"], "lr …"],
    [["lr_3e-4", "lr_1e-3"], ["3e-4", "1e-3"], "lr …"],
    [["scale_-0.5", "scale_+0.5"], ["-0.5", "+0.5"], "scale …"],
    [["scale--0.5", "scale--1.5"], ["-0.5", "-1.5"], "scale …"],
    [["Scale -0.5", "Scale -1.5"], ["-0.5", "-1.5"], "Scale …"],
    [["scale-x0.5", "scale-x1.5"], ["x0.5", "x1.5"], "scale …"],
    [["compute-2e15", "compute-3e15"], ["2e15", "3e15"], "compute …"],
    [["run-small_lr-3e-4-eval", "run-large_lr-1e-3-eval"], ["small_lr-3e-4", "large_lr-1e-3"], "run … eval"],
    [["lr-3e-4-eval", "lr-1e-4-eval"], ["3e-4", "1e-4"], "lr … eval"],
    [["run--0.5-eval", "run--1.5-eval"], ["-0.5", "-1.5"], "run … eval"],
  ];
  for (const [titles, labels, context] of labelCases) {
    test(`labels for ${JSON.stringify(titles)}`, () => {
      const named = shortLabels(titles);
      assert.deepEqual({ labels: named.labels, context: named.context?.short ?? null }, { labels, context });
    });
  }

  const contextCases: [string[], string, string][] = [
    [["Voted LoRA, no augmentation", "Voted LoRA, 30% augmented", "Voted LoRA, 60% augmented"], "Voted LoRA, no augmentation, 30% augmented, 60% augmented", "Voted LoRA"],
    [sweep, "Depth 4, 6, 8 at 2e15 FLOPs", "Depth … at 2e15 FLOPs"],
    [["LR 3e-4", "LR 1e-3", "LR 3e-3"], "LR 3e-4, 1e-3, 3e-3", "LR …"],
    [["nanochat d12 baseline", "nanochat d20 baseline", "nanochat d26 baseline"], "nanochat d12, d20, d26 baseline", "nanochat … baseline"],
    [["LoRA on Wispr text", "LoRA on voted labels"], "LoRA on Wispr text, voted labels", "LoRA on …"],
    [[...sweep, sweep[0]], "Depth 4, 6, 8 at 2e15 FLOPs", "Depth … at 2e15 FLOPs"],
  ];
  for (const [titles, whole, short] of contextCases) {
    test(`what ${JSON.stringify(titles)} share, whole and short`, () => {
      assert.deepEqual(shortLabels(titles).context, { whole, short });
    });
  }

  const now = fixture("running").asOf;
  const signals = { val_bpb: { label: "val bpb", digits: 2, better: "lower" as const } };
  const summary = (extra: Partial<RunMonitorSummary> = {}): RunMonitorSummary => ({
    tone: "running", whole: 0.4, headline: null, sentence: null, bindings: {}, signals: {}, estimate: null, flag: null,
    rev: 1, generation: "g1", asOf: now, limitEndsAt: null, ...extra,
  }) as RunMonitorSummary;
  const scored = (value: SignalValue, extra: Partial<RunMonitorSummary> = {}) => summary({ headline: { name: "val_bpb", label: "val bpb", value }, signals, ...extra });
  const model = (id: string, monitor: RunMonitorSummary, extra: Partial<Run> = {}) => runModel({
    item: { sessionId: "s", experimentName: id, run: { id, experimentId: id, projectId: "p", status: "running", createdAt: now - 600_000, startedAt: now - 600_000, updatedAt: now, contact: null, cancelling: false, lostReason: null, host: null, backend: { kind: "local_job" }, monitor, ...extra } },
    monitor: null, shown: true, agent: "Claude", now, nextRetryMs: null,
  });
  /** Titles that differ by one setting: a label group. */
  const depths = (...depths: number[]) => depths.map((depth) => `Depth ${depth} at 2e15 FLOPs`);
  const said = (models: RunModel[], titles = models.map((item) => item.run.id)) => {
    const { parts, firstDone } = summarize(models, shortLabels(titles), null, now);
    return { text: bare(parts.map((part) => [part.who, part.text].filter(Boolean).join(" ")).join(" · ")), firstDone: firstDone && bare(firstDone) };
  };
  const joined = (parts: { text: string }[]) => bare(parts.map((part) => part.text).join(""));

  test("runs that differ by one setting and share a headline that says which way is better name the leader, its number bound to its value", () => {
    const models = [model("a", scored(1.31)), model("b", scored(1.21)), model("c", scored(1.27))];
    assert.equal(said(models, depths(4, 6, 8)).text, "6 leads at val bpb **1.21**");
    const higher = { acc: { label: "accuracy", digits: 2, better: "higher" as const } };
    const accurate = (value: number) => summary({ headline: { name: "acc", label: "accuracy", value }, signals: higher });
    assert.equal(said([model("a", accurate(0.5)), model("b", accurate(0.75))], ["LR 3e-4 on SQuAD", "LR 1e-3 on SQuAD"]).text, "1e-3 leads at accuracy **0.75**");
  });

  test("runs lead only within one label group; unrelated runs are counted", () => {
    const count = (n: number) => bare(m.run_summary_running({ count: `**${n}**` }));
    // Unrelated titles share no setting to rank.
    assert.equal(said([model("a", scored(1.3)), model("b", scored(1.2))]).text, count(2));
    // An unrelated run with the same headline neither leads nor stops the sweep from leading.
    assert.equal(said([model("a", scored(1.3)), model("b", scored(1.2)), model("c", scored(0.9))], [...depths(4, 6), "Tokenizer check"]).text, "6 leads at val bpb **1.20**");
    // Two sweeps that could each lead: the line can't say both, so it counts.
    const two = [model("a", scored(1.3)), model("b", scored(1.2)), model("c", scored(1.1)), model("d", scored(1.0))];
    assert.equal(said(two, [...depths(4, 6), "LR 3e-4 on SQuAD", "LR 1e-3 on SQuAD"]).text, count(4));
    // Two runs of one experiment are one title, not a group.
    assert.equal(said([model("a", scored(1.3)), model("b", scored(1.2))], depths(4, 4)).text, count(2));
  });

  test("a tie for best reports the sweep's progress in either order", () => {
    const models = [model("a", scored(1.2)), model("b", scored(1.2)), model("c", scored(1.3))];
    const count = bare(m.run_summary_running({ count: "**3**" }));
    assert.equal(said(models, depths(4, 6, 8)).text, count);
    assert.equal(said([...models].reverse(), depths(8, 6, 4)).text, count);
    const unique = [model("a", scored(1.2)), model("b", scored(1.3)), model("c", scored(1.3))];
    assert.equal(said(unique, depths(4, 6, 8)).text, "4 leads at val bpb **1.20**");
  });

  test("once every run has finished the leader is said with that", () => {
    const done = { status: "done" as const, endedAt: now };
    const models = [model("a", scored(1.3, { tone: "done" }), done), model("b", scored(1.2, { tone: "done" }), done)];
    assert.equal(said(models, depths(4, 6)).text, "6 leads at val bpb **1.20**; all finished");
  });

  test("no leader without a declared direction, a shared headline, or two numbers", () => {
    const undeclared = { val_bpb: { label: "val bpb", digits: 2 } };
    const progress = bare(m.run_summary_running({ count: "**2**" }));
    assert.equal(said([model("a", scored(1.3, { signals: undeclared })), model("b", scored(1.2, { signals: undeclared }))], depths(4, 6)).text, progress);
    const other = summary({ headline: { name: "loss", label: "loss", value: 2 }, signals: { loss: { label: "loss", better: "lower" } } });
    assert.equal(said([model("a", scored(1.3)), model("b", other)], depths(4, 6)).text, progress);
    assert.equal(said([model("a", scored(1.3)), model("b", scored("NaN"))], depths(4, 6)).text, progress);
    // A run with no headline yet neither leads nor stops the others from leading.
    assert.equal(said([model("a", scored(1.3)), model("b", scored(1.2)), model("c", summary())], depths(4, 6, 8)).text, "6 leads at val bpb **1.20**");
  });

  test("who needs attention comes first, before any leader", () => {
    const failed = model("c", scored(1.0, { tone: "failed", logError: "ImportError: cannot import name 'Parakeet'" }), { status: "failed", endedAt: now, exitCode: 1 });
    const models = [model("a", scored(1.3)), model("b", scored(1.2)), failed];
    assert.equal(said(models).text, `${bare(m.run_summary_attention({ name: "c", state: m.status_failed() }))} ImportError: cannot import name 'Parakeet'`);
    // A run that ended with nothing more to say says how long it took.
    const stopped = model("e", scored(1.0, { tone: "stopped" }), { status: "cancelled", endedAt: now, exitCode: 143, outcome: { by: "rule", at: now } });
    assert.equal(said([models[0], stopped]).text, bare(m.run_summary_attention_ended({ name: "e", ended: m.run_eta_stopped_at({ duration: "10m" }) })));
    const choice = model("d", summary({ tone: "flag", flag: { id: "f", state: "waiting", text: "Loss went to **NaN**." } }));
    assert.match(said([...models, choice]).text, /^d · Flagged: Loss went to \*\*NaN\*\*\.$/);
    const lost = model("e", summary(), { contact: { type: "unreachable", since: now - 60_000, cause: "timed out" }, host: "lab-a40", backend: { kind: "ssh_job" } });
    const withLost = [model("a", scored(1.3)), lost];
    assert.match(said(withLost).text, /Can't reach lab-a40/);
    const opened = summarize(withLost, shortLabels(["a", "e"]), null, now, true);
    assert.equal(opened.parts[0].text, "", "the run row already has the contact message");
    const byUser = model("f", summary({ tone: "stopped" }), { status: "cancelled", endedAt: now, outcome: { by: "user", at: now } });
    const byRule = model("g", summary({ tone: "stopped" }), { status: "cancelled", endedAt: now, outcome: { by: "rule", at: now, rule: { name: "nan", text: "Loss went to NaN.", does: "stop" } } });
    assert.doesNotMatch(said([model("a", summary()), byUser]).text, /^f · /);
    assert.match(said([model("a", summary()), byRule]).text, /^g · Auto-stopped:/);
  });

  test("otherwise the summary counts each state and provides a separate estimate for the next finish", () => {
    const eta = (mid: number, floor = false) => summary({ estimate: { loMs: mid - 60_000, midMs: mid, hiMs: mid + 60_000, at: now, pending: false, floor } });
    const models = [model("a", eta(29 * 60_000)), model("b", eta(40 * 60_000)), model("c", summary({ tone: "starting" }), { status: "starting" }), model("d", summary({ tone: "done" }), { status: "done", endedAt: now })];
    const { text, firstDone } = said(models);
    assert.equal(text, [
      m.run_summary_starting({ count: "**1**" }), m.run_summary_running({ count: "**2**" }), m.run_summary_done({ count: "**1**" }),
    ].map(bare).join(" · "));
    assert.equal(firstDone, bare(m.run_summary_next_done({ duration: "**29m**" })), "once one is done, the soonest of the rest is the next");
    assert.equal(said([model("a", eta(29 * 60_000, true)), model("b", eta(40 * 60_000))]).firstDone, bare(m.run_summary_first_floor({ duration: "**29m**" })));
  });

  test("the watcher's summary stands for the runs its look covered, with names and numbers bound to each run", () => {
    const models = [model("a", scored(1.31, { bindings: { val_bpb: 1.31 } })), model("b", scored(1.207, { bindings: { val_bpb: 1.207 } }))];
    const watch: ChatWatch = { lookId: "7", at: now, runIds: ["b", "a"], keys: { r1: "a", r2: "b" }, summary: { template: "{r2} leads at val bpb **{r2:val_bpb}**; {r1} is close behind." } };
    const { parts } = summarize(models, shortLabels(depths(4, 6)), watch, now);
    assert.equal(joined(parts), "6 leads at val bpb **1.21**; 4 is close behind.");
    // A look that missed a run now live, or a run that needs attention, gives the words back to orx.
    const third = [...models, model("c", summary())];
    assert.doesNotMatch(joined(summarize(third, shortLabels(depths(4, 6, 8)), watch, now).parts), /close behind/);
    const failed = [models[0], model("b", scored(1.2, { tone: "failed" }), { status: "failed", endedAt: now })];
    assert.match(bare(summarize(failed, shortLabels(depths(4, 6)), watch, now).parts[0].who ?? ""), /6/);
  });

  test("a summary's subsecond time left stays positive", () => {
    const line = model("one", summary({ estimate: { loMs: 500, midMs: 500, hiMs: 500, at: now, pending: false, floor: false } }));
    const { firstDone } = said([line]);
    const expected = m.run_summary_first_done({ duration: `**${m.duration_seconds({ value: "1" })}**` });
    assert.equal(firstDone, bare(expected));
  });

  test("a stage counting work during setup takes precedence over the watcher's starting summary", () => {
    const models = [
      model("baseline", scored(1.3)),
      model("new labels", summary({
        setup: { line: null, stage: null, startsAt: null },
        stage: { name: "label", done: 1664, of: 5086, unit: "clips" },
      })),
    ];
    const watch: ChatWatch = {
      lookId: "8", at: now, runIds: ["baseline", "new labels"], keys: { r1: "baseline", r2: "new labels" },
      summary: { template: "{r1} is training. {r2} is still starting." },
    };
    const { parts } = summarize(models, shortLabels(models.map((item) => item.name)), watch, now);
    assert.equal(bare(parts[0].who ?? ""), "new labels");
    assert.match(bare(parts[0].text), /label \*\*1,664\*\* of \*\*5,086\*\* clips/);
  });
});

describe("engine hosts", () => {
  const host = (alias: string, root: string, status: EngineHost["status"]): EngineHost =>
    ({ alias, root, status, class: "key", connectRequired: false, sinceMs: 1, nextRetryMs: null, cause: null });

  test("updates replace only the connection with the same alias and root", () => {
    const hosts = [host("gpu-box", "/a", "live"), host("gpu-box", "/b", "needs_auth")];
    const updated = upsertEngineHost(hosts, host("gpu-box", "/a", "backoff"));
    assert.deepEqual(updated.map((item) => `${item.root}:${item.status}`).sort(), ["/a:backoff", "/b:needs_auth"]);
  });

  test("one row per alias shows its worst connection", () => {
    const worst = worstPerAlias([host("gpu-box", "/a", "live"), host("gpu-box", "/b", "needs_auth"), host("lab", "/c", "connecting"), host("lab", "/d", "idle")]);
    assert.equal(worst.get("gpu-box")?.status, "needs_auth");
    assert.equal(worst.get("lab")?.status, "connecting");
  });

  test("a run uses its own root's connection when its handle names one", () => {
    const hosts = [host("gpu-box", "/a", "live"), host("gpu-box", "/b", "needs_auth")];
    const run = (root: string | null) => ({ host: "gpu-box", backend: root ? { kind: "engine", handle: { type: "Ssh", host: "gpu-box", root } } : null });
    assert.equal(hostForRun(hosts, run("/a"))?.status, "live");
    assert.equal(hostForRun(hosts, run("/b"))?.status, "needs_auth");
    assert.equal(hostForRun(hosts, run(null))?.status, "needs_auth");
    assert.equal(hostForRun(hosts, { host: null, backend: null }), undefined);
  });
});
