import type { Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { runActive } from "./runDisplay";

export interface ClimbReading {
  ordinal: number;
  experiment: LocalExperiment;
  run: Run;
  value: number;
  live: boolean;
  rerun: boolean;
  tentative: boolean;
  at: number;
}

export interface ClimbMissing {
  ordinal: number;
  experiment: LocalExperiment;
  run: Run | undefined;
  unavailable: boolean;
}

const headlineOf = (run: Run) => {
  const headline = run.monitor?.headline;
  const value = headline?.value;
  return headline && typeof value === "number" && Number.isFinite(value)
    ? { name: headline.name, label: headline.label, value }
    : null;
};

export function measureClimb(experiments: LocalExperiment[], runs: Run[]) {
  const runsByExperiment = new Map<string, Run[]>();
  for (const run of runs) {
    const list = runsByExperiment.get(run.experimentId);
    if (list) list.push(run);
    else runsByExperiment.set(run.experimentId, [run]);
  }
  const ordered = [...experiments]
    .sort((a, b) => a.createdAt - b.createdAt)
    .map((experiment) => ({
      experiment,
      runs: [...(runsByExperiment.get(experiment.id) ?? [])].sort((a, b) => b.createdAt - a.createdAt),
    }));
  const candidates = ordered.map(({ experiment, runs: own }) => {
    const settled = own.find((run) => !runActive(run.status) && headlineOf(run));
    const newest = own.at(0);
    const reading = [settled, newest].find((run) => run && headlineOf(run));
    return { experiment, own, newest, reading };
  });
  const counts = new Map<string, number>();
  for (const { reading } of candidates) {
    const headline = reading && headlineOf(reading);
    if (headline) counts.set(headline.name, (counts.get(headline.name) ?? 0) + 1);
  }
  const name = [...counts].sort((a, b) => b[1] - a[1])[0]?.[0];
  if (!name) return null;
  const spec = ordered.flatMap(({ runs: own }) => own).map((run) => run.monitor?.signals[name]).find((signal) => signal?.better);
  const better = spec?.better;
  if (!spec || !better || spec.labels) return null;

  let label = name;
  const readings: ClimbReading[] = [];
  const missing: ClimbMissing[] = [];
  candidates.forEach(({ experiment, own, newest }, index) => {
    const run = own.find((candidate) => !runActive(candidate.status) && headlineOf(candidate)?.name === name)
      ?? (newest && headlineOf(newest)?.name === name ? newest : undefined);
    const headline = run && headlineOf(run);
    if (!run || !headline) {
      const monitor = newest?.monitor;
      const unavailable = !!newest && !runActive(newest.status) && (!monitor || !!monitor.unavailable);
      missing.push({ ordinal: index + 1, experiment, run: newest, unavailable });
      return;
    }
    label = headline.label || label;
    const live = runActive(run.status);
    readings.push({
      ordinal: index + 1,
      experiment,
      run,
      value: headline.value,
      live,
      rerun: !live && !!newest && runActive(newest.status),
      tentative: !live && run.monitor?.availability?.state === "rebuilding",
      at: run.endedAt ?? run.updatedAt,
    });
  });
  if (readings.length === 0) return null;
  return { label, spec, better, readings, missing, total: ordered.length };
}
