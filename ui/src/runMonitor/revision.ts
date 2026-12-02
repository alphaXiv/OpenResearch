import type { RunMonitor } from "./types";

type Revision = Pick<RunMonitor, "rev">;

export function monitorBehind(incoming: Revision | null | undefined, current: Revision): boolean {
  return incoming != null && incoming.rev > current.rev;
}
