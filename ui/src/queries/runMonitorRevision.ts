import type { RunMonitor, RunMonitorEvent } from "@/api/runMonitorTypes";

type Revision = Pick<RunMonitor, "rev">;

export function monitorBehind(incoming: Revision | null | undefined, current: Revision): boolean {
  return incoming != null && incoming.rev > current.rev;
}

export function applyMonitorEvent(cached: RunMonitor, event: RunMonitorEvent): RunMonitor | null {
  if (event.reset || event.generation !== cached.generation) return null;
  if (event.rev <= cached.rev) return cached;
  const { appendFrom, append, appendRows, dropRows, ...body } = event;
  const appends = Object.entries(append);
  const rowAppends = Object.entries(appendRows);
  const rowDrops = Object.entries(dropRows);
  const grew = appends.length > 0 || rowAppends.length > 0 || rowDrops.length > 0;
  if ((grew ? appendFrom : body.seriesRev) !== cached.seriesRev) return null;
  const series = { ...cached.series };
  for (const [name, points] of appends) series[name] = [...(series[name] ?? []), ...points];
  const rows = { ...cached.rows };
  for (const [name, left] of rowDrops) {
    const table = rows[name] as RunMonitor["rows"][string] | undefined;
    if (table) rows[name] = table.slice(left);
  }
  for (const [name, added] of rowAppends) rows[name] = [...(rows[name] ?? []), ...added];
  return { ...body, view: cached.view, parent: cached.parent, series, rows };
}
