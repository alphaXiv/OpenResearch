import type { EngineHost, HostStatus, Run } from "./api";

export function upsertEngineHost(hosts: EngineHost[], host: EngineHost): EngineHost[] {
  return [...hosts.filter((item) => item.alias !== host.alias || item.root !== host.root), host];
}

const SEVERITY: Record<HostStatus, number> = { needs_auth: 4, backoff: 3, connecting: 2, live: 1, idle: 0 };

export function worstPerAlias(hosts: readonly EngineHost[]): Map<string, EngineHost> {
  const byAlias = new Map<string, EngineHost>();
  for (const host of hosts) {
    const current = byAlias.get(host.alias);
    if (!current || SEVERITY[host.status] > SEVERITY[current.status]) byAlias.set(host.alias, host);
  }
  return byAlias;
}

function runRoot(run: Pick<Run, "backend">): string | null {
  const handle = run.backend?.handle;
  return typeof handle === "object" && handle !== null && "root" in handle && typeof handle.root === "string" ? handle.root : null;
}

export function hostForRun(hosts: readonly EngineHost[] | undefined, run: Pick<Run, "host" | "backend">): EngineHost | undefined {
  if (!hosts || !run.host) return undefined;
  const root = runRoot(run);
  return hosts.find((host) => host.alias === run.host && host.root === root)
    ?? worstPerAlias(hosts.filter((host) => host.alias === run.host)).get(run.host);
}
